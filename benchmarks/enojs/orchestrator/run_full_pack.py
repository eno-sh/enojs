#!/usr/bin/env python3
import argparse
import concurrent.futures
import json
import os
import pathlib
import random
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    RUNTIMES,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
FIXTURES = SCRATCH / "fixtures"
PACK2 = SCRATCH / "pack2"
DEPS = BASE / "deps"
RUN_DEFAULT = BASE / "runs/full-core-20261229"
SEED = 20261229


def runtime_bin(rt: str) -> pathlib.Path:
    r = SCRATCH / "runtimes"
    if rt == "enojs":
        return SCRATCH / "eno-source/target/release/eno"
    if rt == "node":
        return r / "node/bin/node"
    if rt == "bun":
        return r / "bun/bun"
    return r / "deno/deno"


def base_env() -> dict[str, str]:
    env = os.environ.copy()
    eno = SCRATCH / "eno-source"
    env["LD_LIBRARY_PATH"] = (
        f"{eno / 'target/release'}:{eno / 'target/libjs-build/lib'}:"
        + env.get("LD_LIBRARY_PATH", "")
    )
    env["NO_COLOR"] = "1"
    env["TZ"] = "UTC"
    return env


def run_js_argv(rt: str, script: pathlib.Path, allow_env: str = "") -> list[str]:
    exe = str(runtime_bin(rt))
    if rt == "deno":
        argv = [
            exe,
            "run",
            "--no-prompt",
            f"--allow-read={BASE},/tmp",
            f"--allow-write={BASE},/tmp",
            "--allow-net=127.0.0.1",
            "--no-check",
        ]
        if allow_env:
            argv.append(f"--allow-env={allow_env}")
        else:
            argv.append("--allow-env")
        argv.append(str(script))
        return argv
    return [exe, str(script)]


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def proc_rss_mib(pid: int) -> float | None:
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024 * 1024)
    except Exception:
        return None


def save_json(path: pathlib.Path, obj: object) -> None:
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def run_subproc_with_rss(
    argv: list[str],
    cwd: pathlib.Path,
    env: dict[str, str],
    timeout: float,
    poll_s: float = 0.01,
) -> tuple[int, str, str, float, float | None]:
    t0 = time.perf_counter()
    p = subprocess.Popen(argv, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    rss: list[float] = []
    stop = threading.Event()

    def watch(pid: int = p.pid, ev: threading.Event = stop) -> None:
        while not ev.wait(poll_s):
            v = proc_rss_mib(pid)
            if v is not None:
                rss.append(v)

    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        out, err = p.communicate(timeout=timeout)
        rc = p.returncode
    except subprocess.TimeoutExpired:
        p.kill()
        out, err = p.communicate()
        rc = 124
    finally:
        stop.set()
        mon.join(timeout=1.0)
    wall = time.perf_counter() - t0
    return rc, out, err, wall, (max(rss) if rss else None)


def extract_result(stdout: str) -> dict | None:
    for line in stdout.splitlines():
        if line.startswith("RESULT "):
            try:
                return json.loads(line[7:])
            except Exception:
                return None
    return None


def exec_full_core(
    cid: str,
    rt: str,
    variant: str,
    warmups: int,
    fixture_url: str,
    outdir: pathlib.Path,
) -> dict:
    argv = run_js_argv(
        rt,
        DEPS / "full_core_workload.mjs",
        "CASE,FIXTURES,PACK2_FIXTURES,WORK_DIR,VARIANT,WARMUP_ITERATIONS,TARGET_URL,NODE_ENV",
    )
    env = base_env()
    env.update({
        "CASE": cid,
        "FIXTURES": str(FIXTURES),
        "PACK2_FIXTURES": str(PACK2),
        "WORK_DIR": os.environ.get("TMPDIR", "/tmp"),
        "VARIANT": variant,
        "WARMUP_ITERATIONS": str(warmups),
        "TARGET_URL": fixture_url or "http://127.0.0.1:32100",
    })
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, env, 180.0, poll_s=0.01)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    res = extract_result(out)
    if res and res.get("status") in ("UNSUPPORTED", "SKIPPED_ENVIRONMENT", "NOT_APPLICABLE"):
        return {
            "status": res["status"],
            "primary_value": None,
            "elapsed_seconds": wall,
            "valid_operations": 0,
            "failed_operations": 0,
            "argv": argv,
            "reason": res.get("reason", ""),
            "metrics": {},
        }
    valid = bool(rc == 0 and res and res.get("valid") is True)
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    pval = res.get("primary_value") if valid else None
    if cid == "M02" and valid:
        # Primary metric for M02 is peak RSS MiB (lower); use sampled OS peak RSS or reported RSS.
        js_rss = (res.get("metrics") or {}).get("process_rss_mib")
        candidates = [x for x in (peak, js_rss) if isinstance(x, (int, float))]
        pval = max(candidates) if candidates else None
    metrics = {"process_wall_seconds": {"value": wall, "unit": "seconds"}}
    if peak is not None:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    for mk, mv in ((res or {}).get("metrics") or {}).items():
        if isinstance(mv, (int, float)):
            metrics[mk] = {"value": float(mv), "unit": "unit"}
    return {
        "status": status,
        "primary_value": pval,
        "elapsed_seconds": res.get("elapsed_seconds", wall) if res else wall,
        "valid_operations": res.get("operations") if valid else 0,
        "failed_operations": res.get("failed_operations", 0) if res else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} err={err.strip()[:200]}",
        "metrics": metrics,
    }


def exec_d04(rt: str, track: str, outdir: pathlib.Path) -> dict:
    argv = run_js_argv(rt, DEPS / "d04_workload.mjs", "WORK_DIR,TRACK")
    env = base_env()
    env.update({"WORK_DIR": os.environ.get("TMPDIR", "/tmp"), "TRACK": track})
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, env, 120.0, poll_s=0.02)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    res = extract_result(out)
    if res and res.get("status") == "UNSUPPORTED":
        return {
            "status": "UNSUPPORTED",
            "primary_value": None,
            "elapsed_seconds": wall,
            "valid_operations": 0,
            "failed_operations": 0,
            "argv": argv,
            "reason": res.get("reason", "sqlite module unsupported"),
            "metrics": {},
        }
    valid = bool(rc == 0 and res and res.get("valid") is True)
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"process_wall_seconds": {"value": wall, "unit": "seconds"}}
    if peak is not None:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": res.get("primary_value") if valid else None,
        "elapsed_seconds": res.get("elapsed_seconds", wall) if res else wall,
        "valid_operations": res.get("operations") if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} err={err.strip()[:200]}",
        "metrics": metrics,
    }


def exec_p03(rt: str, outdir: pathlib.Path) -> dict:
    argv = run_js_argv(rt, PACK2 / "p03/entry.mjs")
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 120.0, poll_s=0.01)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    valid = rc == 0 and out.strip() == "P03_OK 232557"
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"sampled_peak_rss_mib": {"value": peak, "unit": "MiB"}} if peak else {}
    return {
        "status": status,
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": 500 if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} out={out.strip()[:120]}",
        "metrics": metrics,
    }


def exec_p04(rt: str, variant: str, outdir: pathlib.Path) -> dict:
    conc = int(variant[1:])
    argv = run_js_argv(rt, SCRATCH / "quick-startup/p01.mjs")
    env = base_env()

    def one(_i: int) -> tuple[int, str]:
        r = subprocess.run(argv, cwd=DEPS, env=env, capture_output=True, text=True, timeout=60)
        return r.returncode, r.stdout.strip()

    t0 = time.perf_counter()
    with concurrent.futures.ThreadPoolExecutor(max_workers=conc) as ex:
        results = list(ex.map(one, range(20)))
    wall = time.perf_counter() - t0
    ok_count = sum(1 for rc, out in results if rc == 0 and out == "P01_OK")
    valid = ok_count == 20
    status = "PASS" if valid else "FAILED_RUNTIME"
    (outdir / "stdout.txt").write_text(json.dumps({"ok_count": ok_count, "results": results[:5]}) + "\n")
    return {
        "status": status,
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": ok_count,
        "failed_operations": 20 - ok_count,
        "argv": argv,
        "reason": "" if valid else f"only {ok_count}/20 exited P01_OK",
        "metrics": {},
    }


def exec_p05(rt: str, outdir: pathlib.Path) -> dict:
    exe = str(runtime_bin(rt))
    src = SCRATCH / "quick-startup/p01.mjs"
    if rt == "node":
        return {
            "status": "UNSUPPORTED",
            "primary_value": None,
            "elapsed_seconds": 0.0,
            "valid_operations": 0,
            "failed_operations": 0,
            "argv": [exe, "--help"],
            "reason": "Node single-executable application requires manual postject/blob workflow rather than a built-in compile command.",
            "metrics": {},
        }
    with tempfile.TemporaryDirectory(prefix=f"p05_{rt}_") as td:
        bin_path = pathlib.Path(td) / f"app_{rt}"
        if rt == "enojs":
            c_argv = [exe, "compile", str(src), "-o", str(bin_path)]
        elif rt == "bun":
            c_argv = [exe, "build", "--compile", str(src), "--outfile", str(bin_path)]
        else:
            c_argv = [exe, "compile", "--no-prompt", "-o", str(bin_path), str(src)]
        t_build0 = time.perf_counter()
        comp = subprocess.run(c_argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=180)
        build_s = time.perf_counter() - t_build0
        (outdir / "compile-stdout.txt").write_text(comp.stdout)
        (outdir / "compile-stderr.txt").write_text(comp.stderr)
        if comp.returncode != 0 or not bin_path.exists():
            return {
                "status": "FAILED_RUNTIME",
                "primary_value": None,
                "elapsed_seconds": build_s,
                "valid_operations": 0,
                "failed_operations": 1,
                "argv": c_argv,
                "reason": f"compile failed rc={comp.returncode}: {comp.stderr.strip()[:220]}",
                "metrics": {},
            }
        bin_bytes = bin_path.stat().st_size
        # Check whether compiled binary launches with minimal clean environment (LD_LIBRARY_PATH kept only if needed; record if failed without it!)
        clean_env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "TZ": "UTC"}
        rc, out, err, wall, peak = run_subproc_with_rss([str(bin_path)], pathlib.Path(td), clean_env, 60.0, poll_s=0.005)
        if rc != 0 and rt == "enojs":
            # Probe with LD_LIBRARY_PATH to distinguish shared-lib dependence vs broken standalone binary!
            rc2, out2, err2, wall2, _ = run_subproc_with_rss([str(bin_path)], pathlib.Path(td), base_env(), 60.0, poll_s=0.005)
            (outdir / "stdout.txt").write_text(out + "\n[with LD_LIBRARY_PATH]\n" + out2)
            (outdir / "stderr.txt").write_text(err + "\n[with LD_LIBRARY_PATH]\n" + err2)
            return {
                "status": "FAILED_RUNTIME",
                "primary_value": None,
                "elapsed_seconds": wall2,
                "valid_operations": 0,
                "failed_operations": 1,
                "argv": [str(bin_path)],
                "reason": f"eno compile output is not self-contained without LD_LIBRARY_PATH (clean_rc={rc}, ld_rc={rc2}): {err.strip()[:200]}",
                "metrics": {
                    "compile_seconds": {"value": build_s, "unit": "seconds"},
                    "binary_bytes": {"value": bin_bytes, "unit": "bytes"},
                },
            }
        (outdir / "stdout.txt").write_text(out)
        (outdir / "stderr.txt").write_text(err)
        valid = rc == 0 and out.strip() == "P01_OK"
        status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
        metrics = {
            "compile_seconds": {"value": build_s, "unit": "seconds"},
            "binary_bytes": {"value": bin_bytes, "unit": "bytes"},
        }
        if peak is not None:
            metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
        return {
            "status": status,
            "primary_value": wall * 1000.0 if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 1 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": [str(bin_path)],
            "reason": "" if valid else f"rc={rc} out={out.strip()[:120]} err={err.strip()[:120]}",
            "metrics": metrics,
        }


def exec_t02(rt: str, variant: str, outdir: pathlib.Path) -> dict:
    file_map = {
        "enum": ("enum.ts", "ENUM_OK 5 Green"),
        "param_prop": ("param_prop.ts", "PARAM_OK ok:7"),
        "tsx": ("sample.tsx", 'TSX_OK {"tag":"div","props":{"id":"x"},"children":["hello ",42]}'),
    }
    fname, expected = file_map[variant]
    argv = run_js_argv(rt, PACK2 / "t02" / fname)
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 60.0, poll_s=0.01)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    valid = rc == 0 and out.strip() == expected
    if not valid and rc != 0:
        low = (out + "\n" + err).lower()
        if any(tok in low for tok in ("unsupported", "not supported", "syntaxerror", "unknown file extension", "unexpected token", "expected")):
            return {
                "status": "UNSUPPORTED",
                "primary_value": None,
                "elapsed_seconds": wall,
                "valid_operations": 0,
                "failed_operations": 0,
                "argv": argv,
                "reason": (err or out).strip()[:280],
                "metrics": {},
            }
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"sampled_peak_rss_mib": {"value": peak, "unit": "MiB"}} if peak else {}
    return {
        "status": status,
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": 1 if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} out={out.strip()[:120]}",
        "metrics": metrics,
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument(
        "--cases",
        default="C03,C04,C05,C06,C07,C08,C09,M02,M03,I02,I03,I04,A02,A03,D04,P03,P04,P05,R02,R04,T02,N06,APP07",
    )
    ap.add_argument("--trials", type=int, default=7)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    specs = {
        "C03": ("CPU", "full", ["portable"], ["default"], "iterations/s", "iterations/s", "higher", 5),
        "C04": ("CPU", "full", ["portable"], ["default"], "operations/s", "operations/s", "higher", 5),
        "C05": ("CPU", "full", ["portable"], ["default"], "MiB/s", "MiB/s", "higher", 5),
        "C06": ("CPU", "full", ["portable"], ["default"], "MiB/s", "MiB/s", "higher", 5),
        "C07": ("CPU", "full", ["portable"], ["oneshot", "streaming", "webcrypto"], "MiB/s", "MiB/s", "higher", 2),
        "C08": ("CPU", "full", ["portable"], ["default"], "MiB/s", "MiB/s", "higher", 2),
        "C09": ("CPU", "full", ["portable"], ["default"], "operations/s", "operations/s", "higher", 5),
        "M02": ("Memory", "full", ["portable"], ["default"], "peak RSS MiB", "MiB", "lower", 0),
        "M03": ("Memory", "full", ["portable"], ["default"], "p99 batch time ms", "ms", "lower", 0),
        "I02": ("Filesystem", "full", ["portable"], ["c1", "c16", "c64"], "valid files/s", "files/s", "higher", 1),
        "I03": ("Filesystem", "full", ["portable"], ["default"], "MiB/s", "MiB/s", "higher", 0),
        "I04": ("Filesystem", "full", ["portable"], ["default"], "valid entries/s", "entries/s", "higher", 1),
        "A02": ("Async", "full", ["portable"], ["default"], "p99 scheduling delay ms", "ms", "lower", 2),
        "A03": ("Async", "full", ["portable"], ["idle"], "p99 lateness ms", "ms", "lower", 0),
        "D04": ("Database", "full", ["native", "portable"], ["default"], "valid operations/s", "operations/s", "higher", 0),
        "P03": ("Startup", "full", ["portable"], ["default"], "milliseconds", "milliseconds", "lower", 5),
        "P04": ("Startup", "full", ["portable"], ["c1", "c4"], "milliseconds", "milliseconds", "lower", 2),
        "P05": ("Startup", "full", ["native"], ["default"], "milliseconds", "milliseconds", "lower", 2),
        "R02": ("Modules", "full", ["portable"], ["default"], "milliseconds", "milliseconds", "lower", 2),
        "R04": ("Modules", "full", ["portable"], ["default"], "operations/s", "operations/s", "higher", 2),
        "T02": ("TypeScript", "full", ["native"], ["enum", "param_prop", "tsx"], "milliseconds", "milliseconds", "lower", 2),
        "N06": ("Networking", "full", ["portable"], ["default"], "valid operations/s", "operations/s", "higher", 0),
        "APP07": ("Applications", "full", ["portable"], ["default"], "valid responses/s", "responses/s", "higher", 2),
    }

    fixture_srv = None
    fixture_url = ""
    if "N06" in wanted:
        port = free_port()
        fixture_srv = subprocess.Popen(
            [str(SCRATCH / "bin/go_net_bench"), "--mode", "fixture-server", "--addr", f"127.0.0.1:{port}"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        line = fixture_srv.stdout.readline().strip()
        if not line.startswith("READY "):
            raise RuntimeError(f"fixture server failed: {line}")
        fixture_url = f"http://127.0.0.1:{port}"

    records = []
    try:
        for cid in wanted:
            cat, tier, tracks, variants, pmetric, unit, direction, warmups = specs[cid]
            for tr in tracks:
                for var in variants:
                    rng = random.Random(SEED + sum(map(ord, f"{cid}:{tr}:{var}")))
                    # Process-oriented warmups for P03/P04/P05/T02
                    if cid in ("P03", "P04", "P05", "T02"):
                        for w in range(1, warmups + 1):
                            order = list(RUNTIMES)
                            rng.shuffle(order)
                            for rt in order:
                                wdir = run_dir / "raw" / cid / tr / var / rt / f"warmup-{w:02d}"
                                if args.resume and (wdir / "metadata.json").exists():
                                    continue
                                wdir.mkdir(parents=True, exist_ok=True)
                                if cid == "P03":
                                    res = exec_p03(rt, wdir)
                                elif cid == "P04":
                                    res = exec_p04(rt, var, wdir)
                                elif cid == "P05":
                                    res = exec_p05(rt, wdir)
                                else:
                                    res = exec_t02(rt, var, wdir)
                                save_json(wdir / "metadata.json", res)

                    by_rt: dict[str, list[dict]] = {rt: [] for rt in RUNTIMES}
                    for trial in range(1, args.trials + 1):
                        order = list(RUNTIMES)
                        rng.shuffle(order)
                        for rt in order:
                            outdir = run_dir / "raw" / cid / tr / var / rt / f"trial-{trial:02d}"
                            meta_path = outdir / "metadata.json"
                            if args.resume and meta_path.exists():
                                sample = json.loads(meta_path.read_text())
                                by_rt[rt].append(sample)
                                continue
                            outdir.mkdir(parents=True, exist_ok=True)
                            if cid == "D04":
                                res = exec_d04(rt, tr, outdir)
                            elif cid == "P03":
                                res = exec_p03(rt, outdir)
                            elif cid == "P04":
                                res = exec_p04(rt, var, outdir)
                            elif cid == "P05":
                                res = exec_p05(rt, outdir)
                            elif cid == "T02":
                                res = exec_t02(rt, var, outdir)
                            else:
                                res = exec_full_core(cid, rt, var, warmups, fixture_url, outdir)
                            sample = {
                                "trial": trial,
                                "status": res["status"],
                                "primary_value": res["primary_value"] if res["status"] == "PASS" else None,
                                "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                                "valid_operations": res.get("valid_operations"),
                                "failed_operations": res.get("failed_operations"),
                                "elapsed_seconds": res.get("elapsed_seconds"),
                                "metrics": res.get("metrics", {}),
                                "reason": res.get("reason", ""),
                                "argv": res.get("argv", []),
                            }
                            save_json(meta_path, sample)
                            with (run_dir / "commands.jsonl").open("a") as cf:
                                cf.write(json.dumps({"case_id": cid, "track": tr, "variant": var, "runtime": rt, **sample}, sort_keys=True) + "\n")
                            by_rt[rt].append(sample)
                            print(f"[{cid}/{tr}/{var}] {rt} trial {trial}/{args.trials}: {sample['status']}", flush=True)

                    group_recs = []
                    for rt in RUNTIMES:
                        samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                        if len(samples) < args.trials:
                            st = "INCOMPLETE"
                        elif all(s["status"] == "PASS" for s in samples):
                            st = "PASS"
                        else:
                            st = next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                        group_recs.append({
                            "case_id": cid, "category": cat, "tier": tier, "track": tr,
                            "variant": var, "runtime": rt, "status": st,
                            "primary_metric": pmetric, "unit": unit, "direction": direction,
                            "samples": samples,
                            "evidence_path": str(pathlib.Path("raw") / cid / tr / var / rt),
                            "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                            "summary": {},
                        })
                    summarize_group_records(group_recs, seed=SEED, expected_trials=args.trials)
                    records.extend(group_recs)
                    save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [cid, tr, var]})
    finally:
        if fixture_srv is not None and fixture_srv.poll() is None:
            fixture_srv.terminate()
            fixture_srv.wait(timeout=3)

    results = {
        "schema_version": "1.0",
        "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "trials": args.trials, "runner": "run_full_pack.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
