#!/usr/bin/env python3
import argparse
import glob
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
import urllib.request

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    RUNTIMES,
    deterministic_trial_schedule,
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
RUN_DEFAULT = BASE / "runs/quick-pack2-20261229"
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


def run_js_argv(rt: str, script: pathlib.Path, extra_env_allow: str = "") -> list[str]:
    exe = str(runtime_bin(rt))
    if rt == "deno":
        tmp_root = os.environ.get("TMPDIR", "/tmp")
        argv = [
            exe,
            "run",
            "--no-prompt",
            f"--allow-read={BASE},{tmp_root},/tmp",
            f"--allow-write={BASE},{tmp_root},/tmp",
            "--allow-net=127.0.0.1",
        ]
        if extra_env_allow:
            argv.append(f"--allow-env={extra_env_allow}")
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


def fadvise_dontneed(path: pathlib.Path) -> bool:
    try:
        fd = os.open(path, os.O_RDONLY)
        try:
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        finally:
            os.close(fd)
        return True
    except Exception:
        return False


def save_json(path: pathlib.Path, obj: object) -> None:
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def run_subproc_with_rss(
    argv: list[str],
    cwd: pathlib.Path,
    env: dict[str, str],
    timeout: float,
) -> tuple[int, str, str, float, float | None]:
    t0 = time.perf_counter()
    p = subprocess.Popen(
        argv,
        cwd=cwd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    rss: list[float] = []
    stop = threading.Event()

    def watch(pid: int = p.pid, ev: threading.Event = stop) -> None:
        while not ev.wait(0.02):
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


def extract_result_json(stdout: str) -> dict | None:
    for line in stdout.splitlines():
        if line.startswith("RESULT "):
            try:
                return json.loads(line[7:])
            except Exception:
                return None
    return None


def exec_p02(rt: str, outdir: pathlib.Path) -> dict:
    port = free_port()
    argv = run_js_argv(rt, DEPS / "server_v2.mjs", "CASE,TRACK,PORT,PRODUCTS_FILE,DOWNSTREAM_URL")
    env = base_env()
    env.update({
        "CASE": "S01",
        "TRACK": "portable",
        "PORT": str(port),
        "PRODUCTS_FILE": str(FIXTURES / "products.json"),
    })
    t0 = time.perf_counter()
    srv = subprocess.Popen(
        argv,
        cwd=DEPS,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    status = "FAILED_RUNTIME"
    primary = None
    reason = ""
    body_text = ""
    try:
        deadline = t0 + 30.0
        while time.perf_counter() < deadline:
            if srv.poll() is not None:
                reason = f"server exited early with {srv.returncode}"
                break
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/plain", timeout=1.0) as resp:
                    body_text = resp.read().decode("utf-8", errors="replace")
                    if resp.status == 200 and body_text == "Hello, world!":
                        primary = (time.perf_counter() - t0) * 1000.0
                        status = "PASS"
                        break
                    else:
                        status = "FAILED_CORRECTNESS"
                        reason = f"unexpected status={resp.status} body={body_text!r}"
                        break
            except Exception:
                time.sleep(0.002)
        if status == "FAILED_RUNTIME" and not reason:
            reason = "timed out waiting for HTTP 200 /plain"
    finally:
        if srv.poll() is None:
            srv.terminate()
            try:
                srv.wait(timeout=3)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()
        out, err = srv.communicate()
        (outdir / "stdout.txt").write_text(out)
        (outdir / "stderr.txt").write_text(err)
    return {
        "status": status,
        "primary_value": primary,
        "elapsed_seconds": (primary / 1000.0) if primary else (time.perf_counter() - t0),
        "valid_operations": 1 if status == "PASS" else 0,
        "failed_operations": 0 if status == "PASS" else 1,
        "argv": argv,
        "reason": reason,
        "metrics": {},
    }


def exec_t01_js(rt: str, outdir: pathlib.Path) -> dict:
    argv = run_js_argv(rt, PACK2 / "t01_js/main.mjs")
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    valid = rc == 0 and out.strip() == "T01_OK 4851"
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    return {
        "status": status,
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": 1 if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} out={out.strip()[:120]}",
        "metrics": {"sampled_peak_rss_mib": {"value": peak, "unit": "MiB"}} if peak else {},
    }


def exec_i01_cold(rt: str, outdir: pathlib.Path) -> dict:
    fadvise_ok = fadvise_dontneed(FIXTURES / "i01.bin")
    argv = run_js_argv(rt, DEPS / "full_core_workload.mjs", "CASE,FIXTURES,PACK2_FIXTURES,WORK_DIR,VARIANT,WARMUP_ITERATIONS,TARGET_URL")
    env = base_env()
    env.update({
        "CASE": "I01_COLD",
        "FIXTURES": str(FIXTURES),
        "PACK2_FIXTURES": str(PACK2),
        "WORK_DIR": os.environ.get("TMPDIR", "/tmp"),
        "VARIANT": "process_cold",
        "WARMUP_ITERATIONS": "0",
    })
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, env, 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    res = extract_result_json(out)
    valid = bool(rc == 0 and res and res.get("valid") is True)
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"process_wall_seconds": {"value": wall, "unit": "seconds"}}
    if peak:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": res.get("primary_value") if valid else None,
        "elapsed_seconds": res.get("elapsed_seconds", wall) if res else wall,
        "valid_operations": res.get("operations") if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"fadvise={fadvise_ok} rc={rc}",
        "metrics": metrics,
    }


def exec_n01(rt: str, variant: str, fixture_url: str, outdir: pathlib.Path) -> dict:
    conc = int(variant[1:])
    argv = run_js_argv(rt, BASE / "n01_client.mjs", "TARGET_URL,CONCURRENCY,TOTAL_OPS,WARMUP_OPS")
    env = base_env()
    env.update({
        "TARGET_URL": fixture_url,
        "CONCURRENCY": str(conc),
        "TOTAL_OPS": "2000",
        "WARMUP_OPS": "200",
    })
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, env, 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    res = extract_result_json(out)
    valid = bool(rc == 0 and res and res.get("valid") is True)
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"process_wall_seconds": {"value": wall, "unit": "seconds"}}
    if peak:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": res.get("primary_value") if valid else None,
        "elapsed_seconds": res.get("elapsed_seconds", wall) if res else wall,
        "valid_operations": res.get("operations") if valid else 0,
        "failed_operations": res.get("failed_operations", 0) if res else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} err={err.strip()[:200]}",
        "metrics": metrics,
    }


def exec_r01(rt: str, outdir: pathlib.Path) -> dict:
    argv = run_js_argv(rt, DEPS / "r01_workload.mjs")
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    res = extract_result_json(out)
    valid = bool(rc == 0 and res and res.get("valid") is True)
    status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"process_wall_seconds": {"value": wall, "unit": "seconds"}}
    if res and res.get("elapsed_seconds") is not None:
        metrics["post_import_ms"] = {"value": float(res["elapsed_seconds"]) * 1000.0, "unit": "ms"}
    if peak:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": 20 if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={rc} err={err.strip()[:200]}",
        "metrics": metrics,
    }


def exec_q01(rt: str, outdir: pathlib.Path) -> dict:
    exe = str(runtime_bin(rt))
    if rt == "node":
        files = sorted(glob.glob(str(PACK2 / "q01_node/suite_*.test.mjs")))
        argv = [exe, "--test", *files]
        fail_argv = [exe, "--test", str(PACK2 / "q01_node/control_fail.test.mjs")]
    elif rt == "bun":
        files = sorted(glob.glob(str(PACK2 / "q01_bun/suite_*.test.mjs")))
        argv = [exe, "test", *files]
        fail_argv = [exe, "test", str(PACK2 / "q01_bun/control_fail.test.mjs")]
    elif rt == "deno":
        files = sorted(glob.glob(str(PACK2 / "q01_deno/suite_*.test.mjs")))
        argv = [exe, "test", "--no-prompt", *files]
        fail_argv = [exe, "test", "--no-prompt", str(PACK2 / "q01_deno/control_fail.test.mjs")]
    else:
        # `eno test` runs a single entrypoint file or package.json script; test all.test.mjs
        argv = [exe, "test", str(PACK2 / "q01_node/all.test.mjs")]
        fail_argv = [exe, "test", str(PACK2 / "q01_node/control_fail.test.mjs")]
    fail_res = subprocess.run(fail_argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=30)
    (outdir / "control-fail.txt").write_text(f"rc={fail_res.returncode}\n{fail_res.stdout}\n{fail_res.stderr}")
    control_ok = fail_res.returncode != 0
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    combined = out + "\n" + err
    if rc == 0 and control_ok:
        if rt == "node":
            ok = "pass 1000" in combined and "fail 0" in combined
        elif rt == "bun":
            ok = "1000 pass" in combined and "0 fail" in combined
        elif rt == "deno":
            ok = "1000 passed" in combined and "0 failed" in combined
        else:
            ok = "# tests 1000" in combined and "# pass 1000" in combined and "# fail 0" in combined
    else:
        ok = False
    status = "PASS" if ok else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
    metrics = {"control_failure_detected": {"value": 1.0 if control_ok else 0.0, "unit": "bool"}}
    if peak:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": wall if ok else None,
        "elapsed_seconds": wall,
        "valid_operations": 1000 if ok else 0,
        "failed_operations": 0 if ok else 1,
        "argv": argv,
        "reason": "" if ok else f"rc={rc} tail={combined[-240:]!r}",
        "metrics": metrics,
    }


def exec_b01(rt: str, outdir: pathlib.Path) -> dict:
    entry = PACK2 / "b01/entry.ts"
    outfile = outdir / "bundle.mjs"
    exe = str(runtime_bin(rt))
    if rt == "node":
        argv = [str(DEPS / "node_modules/.bin/esbuild"), str(entry), "--bundle", "--format=esm", f"--outfile={outfile}"]
    elif rt == "bun":
        argv = [exe, "build", str(entry), "--format=esm", f"--outfile={outfile}"]
    elif rt == "deno":
        argv = [exe, "bundle", "--platform", "browser", "--format", "esm", "--no-check", "--output", str(outfile), str(entry)]
    else:
        return {
            "status": "UNSUPPORTED",
            "primary_value": None,
            "elapsed_seconds": 0.0,
            "valid_operations": 0,
            "failed_operations": 0,
            "argv": [exe, "compile", "--help"],
            "reason": "EnoJS provides `eno compile` standalone executable builder, not a browser ESM bundler.",
            "metrics": {},
        }
    rc, out, err, wall, peak = run_subproc_with_rss(argv, DEPS, base_env(), 120.0)
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    if rc != 0:
        low = (out + "\n" + err).lower()
        status = "UNSUPPORTED" if ("unrecognized subcommand" in low or "unknown subcommand" in low or "not supported" in low) else "FAILED_RUNTIME"
        return {
            "status": status,
            "primary_value": None,
            "elapsed_seconds": wall,
            "valid_operations": 0,
            "failed_operations": 1,
            "argv": argv,
            "reason": err.strip()[:300] or out.strip()[:300],
            "metrics": {},
        }
    verify_run = subprocess.run([str(runtime_bin("node")), str(outfile)], capture_output=True, text=True, timeout=30)
    bundle_bytes = outfile.stat().st_size if outfile.exists() else 0
    if outfile.exists():
        outfile.unlink()
    valid = verify_run.returncode == 0 and verify_run.stdout.strip() == "B01_OK 90010"
    status = "PASS" if valid else "FAILED_CORRECTNESS"
    metrics = {"bundle_bytes": {"value": bundle_bytes, "unit": "bytes"}}
    if peak:
        metrics["sampled_peak_rss_mib"] = {"value": peak, "unit": "MiB"}
    return {
        "status": status,
        "primary_value": wall if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": 200 if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"bundle verify failed: {verify_run.stderr[:200]}",
        "metrics": metrics,
    }


def exec_w01(rt: str, track: str, outdir: pathlib.Path) -> dict:
    port = free_port()
    argv = run_js_argv(rt, DEPS / "server_ws.mjs", "")
    env = base_env()
    env.update({"PORT": str(port), "TRACK": track})
    srv = subprocess.Popen(argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    deadline = time.monotonic() + 20.0
    while time.monotonic() < deadline and srv.poll() is None:
        if select.select([srv.stdout], [], [], 0.2)[0]:
            marker = srv.stdout.readline().strip()
            if marker:
                break
    if not marker.startswith("READY "):
        if srv.poll() is None:
            srv.terminate()
            srv.wait(timeout=3)
        out, err = srv.communicate()
        (outdir / "server-stdout.txt").write_text(marker + "\n" + out)
        (outdir / "server-stderr.txt").write_text(err)
        if srv.returncode == 42 or "UNSUPPORTED_NATIVE_WS_SERVER" in err:
            return {
                "status": "UNSUPPORTED",
                "primary_value": None,
                "elapsed_seconds": 0.0,
                "valid_operations": 0,
                "failed_operations": 0,
                "argv": argv,
                "reason": "Runtime does not expose a native WebSocket server API.",
                "metrics": {},
            }
        return {
            "status": "FAILED_RUNTIME",
            "primary_value": None,
            "elapsed_seconds": 0.0,
            "valid_operations": 0,
            "failed_operations": 1,
            "argv": argv,
            "reason": f"WS server failed readiness rc={srv.returncode} err={err.strip()[:240]}",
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
        # 3s warmup then 10s measurement at 100 clients x 10 msg/s = 10,000 messages
        w_argv = [str(SCRATCH / "bin/go_net_bench"), "--mode", "ws-load", "--addr", f"127.0.0.1:{port}", "--clients", "100", "--rate", "10", "--duration", "3"]
        subprocess.run(w_argv, capture_output=True, text=True, timeout=30)
        m_argv = [str(SCRATCH / "bin/go_net_bench"), "--mode", "ws-load", "--addr", f"127.0.0.1:{port}", "--clients", "100", "--rate", "10", "--duration", "10"]
        m_res = subprocess.run(m_argv, capture_output=True, text=True, timeout=45)
        (outdir / "ws-driver.json").write_text(m_res.stdout)
        (outdir / "ws-driver-stderr.txt").write_text(m_res.stderr)
        data = json.loads(m_res.stdout) if m_res.stdout.strip() else {}
        valid = bool(m_res.returncode == 0 and data.get("valid") is True)
        status = "PASS" if valid else ("FAILED_CORRECTNESS" if m_res.returncode == 0 else "FAILED_RUNTIME")
        return {
            "status": status,
            "primary_value": data.get("p99_ms") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:240],
            "metrics": {
                "p50_ms": {"value": data.get("p50_ms"), "unit": "ms"},
                "p95_ms": {"value": data.get("p95_ms"), "unit": "ms"},
                "p99_ms": {"value": data.get("p99_ms"), "unit": "ms"},
                "server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"},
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
        out, err = srv.communicate()
        (outdir / "server-stdout.txt").write_text(marker + "\n" + out)
        (outdir / "server-stderr.txt").write_text(err)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="P02,T01_JS,I01_COLD,N01,R01,Q01,B01,W01,D01")
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    case_specs = {
        "P02": ("P02", "Startup", "quick", "portable", ["default"], "milliseconds", "milliseconds", "lower", 30, 5),
        "T01_JS": ("T01", "TypeScript", "quick", "portable", ["prebuilt_js"], "milliseconds", "milliseconds", "lower", 5, 5),
        "I01_COLD": ("I01", "Filesystem", "quick", "portable", ["process_cold"], "MiB/s", "MiB/s", "higher", 5, 0),
        "N01": ("N01", "Networking", "quick", "portable", ["c1", "c16", "c64"], "valid responses/s", "responses/s", "higher", 5, 0),
        "R01": ("R01", "Modules", "quick", "portable", ["default"], "milliseconds", "milliseconds", "lower", 30, 5),
        "Q01": ("Q01", "Testing", "quick", "workflow", ["default"], "seconds", "seconds", "lower", 5, 1),
        "B01": ("B01", "Bundling", "quick", "workflow", ["default"], "seconds", "seconds", "lower", 5, 1),
        "W01": ("W01", "WebSocket", "quick", "native,portable", ["default"], "p99 RTT ms", "ms", "lower", 5, 0),
        "D01": ("D01", "Database", "quick", "portable", ["default"], "valid requests/s", "requests/s", "higher", 1, 0),
    }

    blocks: list[tuple[str, str, str, str]] = []
    for key in wanted:
        spec = case_specs[key]
        for tr in spec[3].split(","):
            for var in spec[4]:
                blocks.append((key, tr, var, spec[0]))

    fixture_srv = None
    fixture_url = ""
    if "N01" in wanted:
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

    records: list[dict] = []
    try:
        for key, tr, var, manifest_cid in blocks:
            spec = case_specs[key]
            _, cat, tier, _, _, pmetric, unit, direction, trials, warmups = spec
            if key == "D01":
                psql = shutil.which("psql") or ""
                pg = shutil.which("postgres") or ""
                for rt in RUNTIMES:
                    outdir = run_dir / "raw" / manifest_cid / tr / var / rt / "trial-01"
                    outdir.mkdir(parents=True, exist_ok=True)
                    note = f"PostgreSQL service not provisioned on buildz (which psql={psql!r}, which postgres={pg!r}); system DB installation disallowed by spec."
                    save_json(outdir / "metadata.json", {"trial": 1, "status": "SKIPPED_ENVIRONMENT", "primary_value": None, "reason": note, "raw_path": str(outdir.relative_to(run_dir))})
                    records.append({
                        "case_id": manifest_cid, "category": cat, "tier": tier, "track": tr,
                        "variant": var, "runtime": rt, "status": "SKIPPED_ENVIRONMENT",
                        "primary_metric": pmetric, "unit": unit, "direction": direction,
                        "samples": [{"trial": 1, "status": "SKIPPED_ENVIRONMENT", "primary_value": None, "raw_path": str(outdir.relative_to(run_dir)), "reason": note}],
                        "evidence_path": str(pathlib.Path("raw") / manifest_cid / tr / var / rt),
                        "reason": note,
                        "summary": {"median": None, "ci95_low": None, "ci95_high": None, "rank": None, "valid_trials": 0, "comparison": "not_ranked", "gap_to_leader_pct": None},
                    })
                continue

            # Warmups
            rng = random.Random(SEED + sum(map(ord, f"{key}:{tr}:{var}")))
            for w in range(1, warmups + 1):
                order = list(RUNTIMES)
                rng.shuffle(order)
                for rt in order:
                    wdir = run_dir / "raw" / manifest_cid / tr / var / rt / f"warmup-{w:02d}"
                    if args.resume and (wdir / "metadata.json").exists():
                        continue
                    wdir.mkdir(parents=True, exist_ok=True)
                    if key == "P02":
                        res = exec_p02(rt, wdir)
                    elif key == "T01_JS":
                        res = exec_t01_js(rt, wdir)
                    elif key == "R01":
                        res = exec_r01(rt, wdir)
                    elif key == "Q01":
                        res = exec_q01(rt, wdir)
                    elif key == "B01":
                        res = exec_b01(rt, wdir)
                    else:
                        res = {"status": "PASS"}
                    save_json(wdir / "metadata.json", res)

            by_rt: dict[str, list[dict]] = {rt: [] for rt in RUNTIMES}
            for trial in range(1, trials + 1):
                order = list(RUNTIMES)
                rng.shuffle(order)
                for rt in order:
                    outdir = run_dir / "raw" / manifest_cid / tr / var / rt / f"trial-{trial:02d}"
                    meta_path = outdir / "metadata.json"
                    if args.resume and meta_path.exists():
                        sample = json.loads(meta_path.read_text())
                        by_rt[rt].append(sample)
                        continue
                    outdir.mkdir(parents=True, exist_ok=True)
                    if key == "P02":
                        res = exec_p02(rt, outdir)
                    elif key == "T01_JS":
                        res = exec_t01_js(rt, outdir)
                    elif key == "I01_COLD":
                        res = exec_i01_cold(rt, outdir)
                    elif key == "N01":
                        res = exec_n01(rt, var, fixture_url, outdir)
                    elif key == "R01":
                        res = exec_r01(rt, outdir)
                    elif key == "Q01":
                        res = exec_q01(rt, outdir)
                    elif key == "B01":
                        res = exec_b01(rt, outdir)
                    elif key == "W01":
                        res = exec_w01(rt, tr, outdir)
                    else:
                        raise RuntimeError(key)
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
                    print(f"[{manifest_cid}/{tr}/{var}] {rt} trial {trial}/{trials}: {sample['status']}", flush=True)

            group_recs = []
            for rt in RUNTIMES:
                samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                if len(samples) < trials:
                    st = "INCOMPLETE"
                elif all(s["status"] == "PASS" for s in samples):
                    st = "PASS"
                else:
                    st = next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                group_recs.append({
                    "case_id": manifest_cid, "category": cat, "tier": tier, "track": tr,
                    "variant": var, "runtime": rt, "status": st,
                    "primary_metric": pmetric, "unit": unit, "direction": direction,
                    "samples": samples,
                    "evidence_path": str(pathlib.Path("raw") / manifest_cid / tr / var / rt),
                    "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                    "summary": {},
                })
            summarize_group_records(group_recs, seed=SEED, expected_trials=trials)
            records.extend(group_recs)
            save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [manifest_cid, tr, var]})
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
        "measurement_config": {"seed": SEED, "cases": wanted, "runner": "run_quick_pack2.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
