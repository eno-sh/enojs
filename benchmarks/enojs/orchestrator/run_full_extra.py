#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
import pathlib
import random
import select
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
RUN_DEFAULT = BASE / "runs/full-extra-20261229"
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
    env["LD_LIBRARY_PATH"] = f"{eno / 'target/release'}:{eno / 'target/libjs-build/lib'}:" + env.get("LD_LIBRARY_PATH", "")
    env["NO_COLOR"] = "1"
    env["TZ"] = "UTC"
    return env


def run_js_argv(rt: str, script: pathlib.Path, allow_env: str = "") -> list[str]:
    exe = str(runtime_bin(rt))
    if rt == "deno":
        argv = [
            exe, "run", "--no-prompt",
            f"--allow-read={BASE},/tmp", f"--allow-write={BASE},/tmp",
            "--allow-net=127.0.0.1", "--no-check",
        ]
        argv.append(f"--allow-env={allow_env}" if allow_env else "--allow-env")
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


def run_http_trial(
    rt: str,
    server_case: str,
    load_case: str,
    track: str,
    conc: int,
    warmup_s: int,
    measure_s: int,
    outdir: pathlib.Path,
) -> dict:
    port = free_port()
    srv_argv = run_js_argv(rt, DEPS / "server_v2.mjs", "CASE,TRACK,PORT,PRODUCTS_FILE,DOWNSTREAM_URL")
    env = base_env()
    env.update({
        "CASE": server_case,
        "TRACK": track,
        "PORT": str(port),
        "PRODUCTS_FILE": str(FIXTURES / "products.json"),
    })
    srv = subprocess.Popen(srv_argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    t_dl = time.monotonic() + 25.0
    while time.monotonic() < t_dl and srv.poll() is None:
        if select.select([srv.stdout], [], [], 0.2)[0]:
            marker = srv.stdout.readline().strip()
            if marker:
                break
    if not marker.startswith("READY "):
        if srv.poll() is None:
            srv.terminate()
            srv.wait(timeout=3)
        so, se = srv.communicate()
        (outdir / "server-stderr.txt").write_text(se)
        return {
            "status": "FAILED_RUNTIME",
            "primary_value": None,
            "elapsed_seconds": 0.0,
            "valid_operations": 0,
            "failed_operations": 1,
            "argv": srv_argv,
            "reason": f"server readiness failed: {marker} {se[:200]}",
            "metrics": {},
        }

    rss: list[float] = []
    stop = threading.Event()

    def watch(pid: int = srv.pid, ev: threading.Event = stop) -> None:
        while not ev.wait(0.1):
            v = proc_rss_mib(pid)
            if v is not None:
                rss.append(v)

    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_http_full")
        w_res = subprocess.run(
            [driver, "--case", load_case, "--concurrency", str(conc), "--duration", str(warmup_s), "--url", f"http://127.0.0.1:{port}"],
            capture_output=True, text=True, timeout=warmup_s + 45,
        )
        m_res = subprocess.run(
            [driver, "--case", load_case, "--concurrency", str(conc), "--duration", str(measure_s), "--url", f"http://127.0.0.1:{port}"],
            capture_output=True, text=True, timeout=measure_s + 45,
        )
        (outdir / "measure-driver.json").write_text(m_res.stdout)
        (outdir / "measure-stderr.txt").write_text(m_res.stderr)
        w_data = json.loads(w_res.stdout) if w_res.stdout.strip() else {}
        data = json.loads(m_res.stdout) if m_res.stdout.strip() else {}
        valid = bool(
            w_res.returncode == 0 and w_data.get("valid") is True
            and m_res.returncode == 0 and data.get("valid") is True
        )
        status = "PASS" if valid else ("FAILED_CORRECTNESS" if m_res.returncode == 0 else "FAILED_RUNTIME")
        return {
            "status": status,
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": srv_argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:220] or m_res.stderr[:220],
            "metrics": {
                "p50_ms": {"value": data.get("p50_ms"), "unit": "ms"},
                "p95_ms": {"value": data.get("p95_ms"), "unit": "ms"},
                "p99_ms": {"value": data.get("p99_ms"), "unit": "ms"},
                "client_cpu_percent_of_4_cores": {"value": data.get("client_cpu_percent_of_4_cores"), "unit": "percent"},
                "server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"},
            },
        }
    except subprocess.TimeoutExpired as exc:
        return {
            "status": "FAILED_RUNTIME",
            "primary_value": None,
            "elapsed_seconds": 0.0,
            "valid_operations": 0,
            "failed_operations": 1,
            "argv": srv_argv,
            "reason": f"http driver timed out after {exc.timeout}s",
            "metrics": {"server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"}},
        }
    finally:
        stop.set()
        mon.join(timeout=1.0)
        if srv.poll() is None:
            srv.terminate()
            try:
                srv.wait(timeout=3)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()
        so, se = srv.communicate()
        (outdir / "server-stdout.txt").write_text(marker + "\n" + so)
        (outdir / "server-stderr.txt").write_text(se)


def run_net_echo_trial(rt: str, mode: str, track: str, duration_s: int, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv_argv = run_js_argv(rt, BASE / "net_echo_servers.mjs", "MODE,TRACK,PORT")
    env = base_env()
    env.update({"MODE": mode, "TRACK": track, "PORT": str(port)})
    srv = subprocess.Popen(srv_argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    t_dl = time.monotonic() + 20.0
    while time.monotonic() < t_dl and srv.poll() is None:
        if select.select([srv.stdout], [], [], 0.2)[0]:
            marker = srv.stdout.readline().strip()
            if marker:
                break
    if not marker.startswith("READY "):
        if srv.poll() is None:
            srv.terminate()
            srv.wait(timeout=3)
        so, se = srv.communicate()
        (outdir / "server-stderr.txt").write_text(se)
        if srv.returncode == 42 or "UNSUPPORTED" in se:
            return {
                "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
                "valid_operations": 0, "failed_operations": 0, "argv": srv_argv,
                "reason": se.strip()[:240], "metrics": {},
            }
        return {
            "status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 1, "argv": srv_argv,
            "reason": f"net echo failed readiness: {se[:200]}", "metrics": {},
        }

    rss: list[float] = []
    stop = threading.Event()

    def watch(pid: int = srv.pid, ev: threading.Event = stop) -> None:
        while not ev.wait(0.1):
            v = proc_rss_mib(pid)
            if v is not None:
                rss.append(v)

    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_net_bench")
        if mode == "tcp":
            w_argv = [driver, "--mode", "tcp-echo", "--addr", f"127.0.0.1:{port}", "--clients", "64", "--duration", "3"]
            m_argv = [driver, "--mode", "tcp-echo", "--addr", f"127.0.0.1:{port}", "--clients", "64", "--duration", str(duration_s)]
        else:
            w_argv = [driver, "--mode", "udp-load", "--addr", f"127.0.0.1:{port}", "--pps", "5000", "--duration", "2"]
            m_argv = [driver, "--mode", "udp-load", "--addr", f"127.0.0.1:{port}", "--pps", "5000", "--duration", str(duration_s)]
        try:
            subprocess.run(w_argv, capture_output=True, text=True, timeout=30)
            m_res = subprocess.run(m_argv, capture_output=True, text=True, timeout=duration_s + 45)
        except subprocess.TimeoutExpired as exc:
            return {
                "status": "FAILED_RUNTIME",
                "primary_value": None,
                "elapsed_seconds": 0.0,
                "valid_operations": 0,
                "failed_operations": 1,
                "argv": srv_argv,
                "reason": f"net echo driver timed out after {exc.timeout}s",
                "metrics": {"server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"}},
            }
        (outdir / "driver.json").write_text(m_res.stdout)
        (outdir / "driver-stderr.txt").write_text(m_res.stderr)
        data = json.loads(m_res.stdout) if m_res.stdout.strip() else {}
        valid = bool(m_res.returncode == 0 and data.get("valid") is True)
        status = "PASS" if valid else ("FAILED_CORRECTNESS" if m_res.returncode == 0 else "FAILED_RUNTIME")
        return {
            "status": status,
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": srv_argv,
            "reason": "" if valid else f"loss={data.get('loss_percent')} err={m_res.stderr[:200]}",
            "metrics": {
                "server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"},
                **({"loss_percent": {"value": data["loss_percent"], "unit": "percent"}} if "loss_percent" in data else {}),
            },
        }
    finally:
        stop.set()
        mon.join(timeout=1.0)
        if srv.poll() is None:
            srv.terminate()
            try:
                srv.wait(timeout=3)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()


def run_t04_trial(rt: str, outdir: pathlib.Path) -> dict:
    # Transpile 500 TS files -> JS without typecheck
    with tempfile.TemporaryDirectory(prefix=f"t04_{rt}_") as td:
        out_js = pathlib.Path(td) / "dist"
        out_js.mkdir(parents=True)
        src_dir = PACK2 / "t04"
        if rt == "node":
            # Node workflow uses pinned tsc (`--noCheck`) or esbuild? Spec mentions tsc/transpiler matching options.
            tsc_bin = DEPS / "node_modules/.bin/tsc"
            argv = [
                str(tsc_bin), "--noCheck", "--target", "es2024", "--module", "nodenext",
                "--moduleResolution", "nodenext", "--outDir", str(out_js),
                str(src_dir / "entry.ts"),
            ]
        elif rt == "bun":
            # Bun.Transpiler script across all 500 TS files
            script = pathlib.Path(td) / "bun_transpile.mjs"
            script.write_text(
                f'import fs from "node:fs"; import path from "node:path";\n'
                f'const tr = new Bun.Transpiler({{ loader: "ts" }});\n'
                f'const src = {json.dumps(str(src_dir))}, dst = {json.dumps(str(out_js))};\n'
                f'for (const f of fs.readdirSync(src)) {{ if (f.endsWith(".ts")) {{ const code = fs.readFileSync(path.join(src, f), "utf8"); fs.writeFileSync(path.join(dst, f.replace(/\\.ts$/, ".js")), tr.transformSync(code)); }} }}\n'
            )
            argv = [str(runtime_bin("bun")), str(script)]
        elif rt == "enojs":
            script = pathlib.Path(td) / "eno_transpile.mjs"
            script.write_text(
                f'import fs from "node:fs"; import path from "node:path";\n'
                f'const tr = new Bun.Transpiler({{ loader: "ts" }});\n'
                f'const src = {json.dumps(str(src_dir))}, dst = {json.dumps(str(out_js))};\n'
                f'for (const f of fs.readdirSync(src)) {{ if (f.endsWith(".ts")) {{ const code = fs.readFileSync(path.join(src, f), "utf8"); fs.writeFileSync(path.join(dst, f.replace(/\\.ts$/, ".js")), tr.transformSync(code)); }} }}\n'
            )
            argv = [str(runtime_bin("enojs")), str(script)]
        else:
            return {
                "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
                "valid_operations": 0, "failed_operations": 0,
                "argv": [str(runtime_bin("deno")), "--help"],
                "reason": "Deno 2.9.10 does not expose a built-in batch TS->JS emit CLI subcommand (deno bundle produces a bundle rather than 1:1 transpiled files).",
                "metrics": {},
            }
        t0 = time.perf_counter()
        res = subprocess.run(argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=180)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(res.stdout)
        (outdir / "stderr.txt").write_text(res.stderr)
        entry_js = out_js / "entry.js"
        if res.returncode != 0 or not entry_js.exists():
            return {
                "status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": wall,
                "valid_operations": 0, "failed_operations": 1, "argv": argv,
                "reason": f"transpile failed rc={res.returncode}: {res.stderr[:220]}", "metrics": {},
            }
        run_out = subprocess.run([str(runtime_bin("node")), str(entry_js)], capture_output=True, text=True, timeout=30)
        valid = run_out.returncode == 0 and run_out.stdout.strip().startswith("T04_OK ")
        return {
            "status": "PASS" if valid else "FAILED_CORRECTNESS",
            "primary_value": wall * 1000.0 if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 500 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else f"run generated JS failed: {run_out.stderr[:200]}",
            "metrics": {},
        }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="S01_ENOH,S02_ENOH,S03,S04_1K,S04_64K,S05,S08_4K,S08_1M,S08_RANGE,N03,N04,T04")
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--warmup", type=int, default=5)
    ap.add_argument("--measure", type=int, default=10)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    table = {
        "S01_ENOH": ("S01", "HTTP", "full", ["native", "portable"], "c16_enoh", "S01", "S01", 16, "valid requests/s", "requests/s", "higher"),
        "S02_ENOH": ("S02", "HTTP", "full", ["native", "portable"], "c16_enoh", "S02", "S02", 16, "valid requests/s", "requests/s", "higher"),
        "S03": ("S03", "HTTP", "full", ["native", "portable"], "c16", "S03", "S03", 16, "valid requests/s", "requests/s", "higher"),
        "S04_1K": ("S04", "HTTP", "full", ["native", "portable"], "1k_c16", "S04", "S04_1K", 16, "valid requests/s", "requests/s", "higher"),
        "S04_64K": ("S04", "HTTP", "full", ["native", "portable"], "64k_c16", "S04", "S04_64K", 16, "valid requests/s", "requests/s", "higher"),
        "S05": ("S05", "HTTP", "full", ["portable"], "c16", "S05", "S05", 16, "valid requests/s", "requests/s", "higher"),
        "S08_4K": ("S08", "HTTP", "full", ["native", "portable"], "4k_c16", "S08", "S08_4K", 16, "valid requests/s", "requests/s", "higher"),
        "S08_1M": ("S08", "HTTP", "full", ["native", "portable"], "1m_c16", "S08", "S08_1M", 16, "valid requests/s", "requests/s", "higher"),
        "S08_RANGE": ("S08", "HTTP", "full", ["native", "portable"], "range_c16", "S08", "S08_RANGE", 16, "valid requests/s", "requests/s", "higher"),
        "N03": ("N03", "Networking", "full", ["native", "portable"], "c64", "", "", 64, "valid messages/s", "messages/s", "higher"),
        "N04": ("N04", "Networking", "full", ["native", "portable"], "pps5000", "", "", 5000, "p99 RTT ms", "ms", "lower"),
        "T04": ("T04", "TypeScript", "full", ["native"], "default", "", "", 0, "milliseconds", "milliseconds", "lower"),
    }

    records = []
    for key in wanted:
        manifest_cid, cat, tier, tracks, var, srv_case, load_case, conc, pmetric, unit, direction = table[key]
        for tr in tracks:
            rng = random.Random(SEED + sum(map(ord, f"{key}:{tr}:{var}")))
            by_rt: dict[str, list[dict]] = {rt: [] for rt in RUNTIMES}
            for trial in range(1, args.trials + 1):
                order = list(RUNTIMES)
                rng.shuffle(order)
                for rt in order:
                    outdir = run_dir / "raw" / key / tr / var / rt / f"trial-{trial:02d}"
                    meta_path = outdir / "metadata.json"
                    if args.resume and meta_path.exists():
                        sample = json.loads(meta_path.read_text())
                        by_rt[rt].append(sample)
                        continue
                    outdir.mkdir(parents=True, exist_ok=True)
                    if key in ("N03", "N04"):
                        res = run_net_echo_trial(rt, "tcp" if key == "N03" else "udp", tr, args.measure, outdir)
                    elif key == "T04":
                        res = run_t04_trial(rt, outdir)
                    else:
                        res = run_http_trial(rt, srv_case, load_case, tr, conc, args.warmup, args.measure, outdir)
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
                        cf.write(json.dumps({"case_id": manifest_cid, "track": tr, "variant": var, "runtime": rt, **sample}, sort_keys=True) + "\n")
                    by_rt[rt].append(sample)
                    print(f"[{key}/{tr}/{var}] {rt} trial {trial}/{args.trials}: {sample['status']}", flush=True)

            group_recs = []
            for rt in RUNTIMES:
                samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                st = "PASS" if len(samples) == args.trials and all(s["status"] == "PASS" for s in samples) else next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                group_recs.append({
                    "case_id": manifest_cid, "category": cat, "tier": tier, "track": tr,
                    "variant": var, "runtime": rt, "status": st,
                    "primary_metric": pmetric, "unit": unit, "direction": direction,
                    "samples": samples,
                    "evidence_path": str(pathlib.Path("raw") / key / tr / var / rt),
                    "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                    "summary": {},
                })
            summarize_group_records(group_recs, seed=SEED, expected_trials=args.trials)
            records.extend(group_recs)
            save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [key, tr, var]})

    results = {
        "schema_version": "1.0",
        "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "trials": args.trials, "runner": "run_full_extra.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
