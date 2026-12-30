#!/usr/bin/env python3
import argparse
import json
import math
import os
import pathlib
import random
import select
import socket
import statistics
import subprocess
import sys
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
DEPS = BASE / "deps"
FIXTURES = SCRATCH / "fixtures"
RUN_DEFAULT = BASE / "runs/full-wave3-soak-20261229"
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


def run_js_argv(rt: str, script: pathlib.Path) -> list[str]:
    exe = str(runtime_bin(rt))
    if rt == "deno":
        tmp_root = os.environ.get("TMPDIR", "/tmp")
        return [
            exe, "run", "--no-prompt",
            f"--allow-read={BASE},{tmp_root},/tmp",
            f"--allow-write={BASE},{tmp_root},/tmp",
            "--allow-net=127.0.0.1", "--no-check", "--allow-env",
            str(script),
        ]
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


def start_server(rt: str, script: pathlib.Path, case: str, track: str, port: int):
    argv = run_js_argv(rt, script)
    env = base_env()
    env.update({
        "CASE": case,
        "TRACK": track,
        "PORT": str(port),
        "PRODUCTS_FILE": str(FIXTURES / "products.json"),
    })
    p = subprocess.Popen(argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    dl = time.monotonic() + 25.0
    while time.monotonic() < dl and p.poll() is None:
        if select.select([p.stdout], [], [], 0.2)[0]:
            marker = p.stdout.readline().strip()
            if marker:
                break
    return p, marker, argv


def stop_server(p):
    if p.poll() is None:
        p.terminate()
        try:
            p.wait(timeout=3)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
    return p.communicate()


def run_w03_trial(rt: str, track: str, duration_s: int, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv, marker, argv = start_server(rt, DEPS / "server_ws.mjs", "W03", track, port)
    if not marker.startswith("READY "):
        so, se = stop_server(srv)
        (outdir / "server-stderr.txt").write_text(se)
        if srv.returncode == 42 or "UNSUPPORTED_NATIVE_WS_SERVER" in se:
            return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": argv, "reason": "Runtime does not expose a native WebSocket server API.", "metrics": {}}
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": se[:220], "metrics": {}}
    rss: list[float] = []
    stop = threading.Event()
    def watch():
        while not stop.wait(0.25):
            v = proc_rss_mib(srv.pid)
            if v is not None:
                rss.append(v)
    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_full_wave2")
        r = subprocess.run([driver, "--case", "W03", "--addr", f"127.0.0.1:{port}", "--rate", "100", "--duration", str(duration_s)], capture_output=True, text=True, timeout=duration_s + 60)
        (outdir / "driver.json").write_text(r.stdout)
        (outdir / "driver-stderr.txt").write_text(r.stderr)
        data = json.loads(r.stdout) if r.stdout.strip() else {}
        valid = bool(r.returncode == 0 and data.get("valid") is True)
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:200],
            "metrics": {"server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"}},
        }
    except subprocess.TimeoutExpired:
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": float(duration_s), "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": "W03 timed out", "metrics": {}}
    finally:
        stop.set()
        mon.join(timeout=1.0)
        stop_server(srv)


def run_m05_trial(rt: str, track: str, proto: str, hold_s: int, outdir: pathlib.Path) -> dict:
    port = free_port()
    script = DEPS / ("server_ws.mjs" if proto == "ws" else "server_v2.mjs")
    srv, marker, argv = start_server(rt, script, "S01" if proto == "http" else "W01", track, port)
    if not marker.startswith("READY "):
        so, se = stop_server(srv)
        (outdir / "server-stderr.txt").write_text(se)
        if srv.returncode == 42 or "UNSUPPORTED_NATIVE_WS_SERVER" in se:
            return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": argv, "reason": "Runtime lacks native WebSocket server API.", "metrics": {}}
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": se[:220], "metrics": {}}
    try:
        # Baseline RSS over 2s idle
        time.sleep(1.5)
        base_samples = [v for _ in range(10) if (time.sleep(0.1) is None) and (v := proc_rss_mib(srv.pid)) is not None]
        baseline_mib = statistics.median(base_samples) if base_samples else 0.0

        driver = str(SCRATCH / "bin/go_full_wave2")
        drv_case = "M05_WS" if proto == "ws" else "M05_HTTP"
        dp = subprocess.Popen(
            [driver, "--case", drv_case, "--addr", f"127.0.0.1:{port}", "--url", f"http://127.0.0.1:{port}", "--concurrency", "1000", "--duration", str(hold_s)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
        )
        line = ""
        dl = time.monotonic() + 30.0
        while time.monotonic() < dl and dp.poll() is None:
            if select.select([dp.stdout], [], [], 0.2)[0]:
                line = dp.stdout.readline().strip()
                if line == "IDLE_ESTABLISHED":
                    break
        hold_samples: list[float] = []
        stop = threading.Event()
        def watch():
            while not stop.wait(0.25):
                v = proc_rss_mib(srv.pid)
                if v is not None:
                    hold_samples.append(v)
        mon = threading.Thread(target=watch, daemon=True)
        mon.start()
        try:
            d_out, d_err = dp.communicate(timeout=hold_s + 45)
        except subprocess.TimeoutExpired:
            dp.kill()
            d_out, d_err = dp.communicate()
            stop.set()
            mon.join(timeout=1.0)
            return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": float(hold_s), "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": "M05 driver timed out", "metrics": {}}
        stop.set()
        mon.join(timeout=1.0)
        (outdir / "driver.json").write_text(d_out)
        (outdir / "driver-stderr.txt").write_text(d_err)
        data = json.loads(d_out) if d_out.strip() else {}
        valid = bool(dp.returncode == 0 and data.get("valid") is True and len(hold_samples) >= 5)
        steady_mib = statistics.median(hold_samples[-min(len(hold_samples), 40):]) if hold_samples else baseline_mib
        inc_kib = (steady_mib - baseline_mib) * 1024.0 / 1000.0
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": inc_kib if valid else None,
            "elapsed_seconds": float(hold_s),
            "valid_operations": 1000 if valid else 0,
            "failed_operations": data.get("failed_operations", 0) if data else 1,
            "argv": argv,
            "reason": "" if valid else f"M05 failed: {d_err[:180]}",
            "metrics": {
                "baseline_rss_mib": {"value": baseline_mib, "unit": "MiB"},
                "steady_1000conn_rss_mib": {"value": steady_mib, "unit": "MiB"},
            },
        }
    finally:
        stop_server(srv)


def run_m04_trial(rt: str, track: str, duration_s: int, rate: float, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv, marker, argv = start_server(rt, DEPS / "server_v2.mjs", "S02", track, port)
    if not marker.startswith("READY "):
        _, se = stop_server(srv)
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": se[:220], "metrics": {}}
    rss_series: list[tuple[float, float]] = []
    stop = threading.Event()
    t0 = time.monotonic()
    def watch():
        while not stop.wait(5.0):
            v = proc_rss_mib(srv.pid)
            if v is not None:
                rss_series.append(((time.monotonic() - t0) / 60.0, v))
    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_full_wave2")
        r = subprocess.run([driver, "--case", "M04_RATE", "--url", f"http://127.0.0.1:{port}", "--rate", str(rate), "--duration", str(duration_s), "--concurrency", "16"], capture_output=True, text=True, timeout=duration_s + 90)
        stop.set()
        mon.join(timeout=1.0)
        (outdir / "driver.json").write_text(r.stdout)
        (outdir / "rss_series.json").write_text(json.dumps(rss_series))
        data = json.loads(r.stdout) if r.stdout.strip() else {}
        valid = bool(r.returncode == 0 and data.get("valid") is True and len(rss_series) >= 5)
        # OLS slope MiB/min ignoring first 60s warmup
        pts = [(t, y) for t, y in rss_series if t >= 1.0] or rss_series
        if len(pts) >= 2:
            mx = sum(t for t, _ in pts) / len(pts)
            my = sum(y for _, y in pts) / len(pts)
            denom = sum((t - mx) ** 2 for t, _ in pts)
            slope = (sum((t - mx) * (y - my) for t, y in pts) / denom) if denom > 0 else 0.0
        else:
            slope = 0.0
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": slope if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", float(duration_s)),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:200],
            "metrics": {
                "start_rss_mib": {"value": pts[0][1] if pts else 0.0, "unit": "MiB"},
                "end_rss_mib": {"value": pts[-1][1] if pts else 0.0, "unit": "MiB"},
                "p99_ms": {"value": data.get("p99_ms"), "unit": "ms"},
            },
        }
    except subprocess.TimeoutExpired:
        stop.set()
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": float(duration_s), "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": "M04 timed out", "metrics": {}}
    finally:
        stop.set()
        stop_server(srv)


def pilot_sustainable_rate(track: str) -> float:
    """Determine common sustainable rate on slowest runtime (enojs) in 20s pilot stages (<=0.1% err, p99<=100ms)."""
    candidate_rates = [8000, 15000, 22000, 30000]
    best = 5000.0
    for rate in candidate_rates:
        ok_all = True
        for rt in RUNTIMES:
            port = free_port()
            srv, marker, _ = start_server(rt, DEPS / "server_v2.mjs", "S02", track, port)
            if not marker.startswith("READY "):
                stop_server(srv)
                ok_all = False
                break
            try:
                r = subprocess.run([str(SCRATCH / "bin/go_full_wave2"), "--case", "S11_RATE", "--url", f"http://127.0.0.1:{port}", "--rate", str(rate), "--duration", "15", "--concurrency", "32"], capture_output=True, text=True, timeout=45)
                d = json.loads(r.stdout) if r.stdout.strip() else {}
                if not (r.returncode == 0 and d.get("valid") is True and d.get("p99_ms", 999) <= 100.0):
                    ok_all = False
                    break
            finally:
                stop_server(srv)
        if ok_all:
            best = float(rate)
        else:
            break
    return best


def run_s11_trial(rt: str, track: str, soak_s: int, rate: float, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv, marker, argv = start_server(rt, DEPS / "server_v2.mjs", "S02", track, port)
    if not marker.startswith("READY "):
        _, se = stop_server(srv)
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": se[:220], "metrics": {}}
    rss: list[float] = []
    stop = threading.Event()
    def watch():
        while not stop.wait(2.0):
            v = proc_rss_mib(srv.pid)
            if v is not None:
                rss.append(v)
    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_full_wave2")
        # 60s fixed-rate warmup stage + soak_s (900s) steady soak at 70% common sustainable rate
        subprocess.run([driver, "--case", "S11_RATE", "--url", f"http://127.0.0.1:{port}", "--rate", str(rate), "--duration", "60", "--concurrency", "32"], capture_output=True, text=True, timeout=120)
        r = subprocess.run([driver, "--case", "S11_RATE", "--url", f"http://127.0.0.1:{port}", "--rate", str(rate), "--duration", str(soak_s), "--concurrency", "32"], capture_output=True, text=True, timeout=soak_s + 120)
        (outdir / "driver.json").write_text(r.stdout)
        data = json.loads(r.stdout) if r.stdout.strip() else {}
        valid = bool(r.returncode == 0 and data.get("valid") is True)
        return {
            "status": "PASS" if valid else ("FAILED_CORRECTNESS" if r.returncode == 0 else "FAILED_RUNTIME"),
            "primary_value": data.get("p99_ms") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:200],
            "metrics": {
                "offered_rate": {"value": rate, "unit": "requests/s"},
                "error_percent": {"value": data.get("error_percent", 0.0), "unit": "percent"},
                "server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"},
            },
        }
    except subprocess.TimeoutExpired:
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": float(soak_s), "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": "S11 timed out", "metrics": {}}
    finally:
        stop.set()
        mon.join(timeout=1.0)
        stop_server(srv)


def run_s12_trial(rt: str, track: str, overload_rate: float, low_rate: float, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv, marker, argv = start_server(rt, DEPS / "server_v2.mjs", "S01", track, port)
    if not marker.startswith("READY "):
        _, se = stop_server(srv)
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": se[:220], "metrics": {}}
    try:
        driver = str(SCRATCH / "bin/go_full_wave2")
        r = subprocess.run([driver, "--case", "S12", "--url", f"http://127.0.0.1:{port}", "--rate", str(overload_rate), "--low-rate", str(low_rate)], capture_output=True, text=True, timeout=150)
        (outdir / "driver.json").write_text(r.stdout)
        data = json.loads(r.stdout) if r.stdout.strip() else {}
        valid = bool(r.returncode == 0 and data.get("valid") is True)
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 60.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": argv,
            "reason": "" if valid else (r.stderr or r.stdout)[:200],
            "metrics": {},
        }
    finally:
        stop_server(srv)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="W03,M05,S12,S11,M04")
    ap.add_argument("--soak-trials", type=int, default=1)
    ap.add_argument("--w03-trials", type=int, default=5)
    ap.add_argument("--m05-trials", type=int, default=3)
    ap.add_argument("--s12-trials", type=int, default=3)
    ap.add_argument("--soak-seconds", type=int, default=900)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    specs = {
        "W03": ("W03", "WebSocket", "full", ["native", "portable"], ["default"], "successful sessions/s", "sessions/s", "higher", args.w03_trials),
        "M05": ("M05", "Memory", "full", ["native", "portable"], ["http", "ws"], "incremental RSS KiB/connection", "KiB/connection", "lower", args.m05_trials),
        "S12": ("S12", "HTTP", "full", ["native", "portable"], ["default"], "recovery seconds", "seconds", "lower", args.s12_trials),
        "S11": ("S11", "HTTP", "full", ["native", "portable"], ["default"], "p99 latency ms", "ms", "lower", args.soak_trials),
        "M04": ("M04", "Memory", "full", ["native", "portable"], ["default"], "RSS slope MiB/min", "MiB/min", "lower", args.soak_trials),
    }

    pilot_rates = {}
    if "S11" in wanted or "S12" in wanted:
        for tr in ("native", "portable"):
            pilot_rates[tr] = pilot_sustainable_rate(tr)
            print(f"[PILOT] sustainable common capacity {tr} = {pilot_rates[tr]} req/s", flush=True)

    records = []
    for cid in wanted:
        _, cat, tier, tracks, variants, pmetric, unit, direction, n_trials = specs[cid]
        for tr in tracks:
            for var in variants:
                rng = random.Random(SEED + sum(map(ord, f"{cid}:{tr}:{var}")))
                by_rt = {rt: [] for rt in RUNTIMES}
                for trial in range(1, n_trials + 1):
                    order = list(RUNTIMES)
                    rng.shuffle(order)
                    for rt in order:
                        outdir = run_dir / "raw" / cid / tr / var / rt / f"trial-{trial:02d}"
                        meta_path = outdir / "metadata.json"
                        if args.resume and meta_path.exists():
                            by_rt[rt].append(json.loads(meta_path.read_text()))
                            continue
                        outdir.mkdir(parents=True, exist_ok=True)
                        if cid == "W03":
                            res = run_w03_trial(rt, tr, 60, outdir)
                        elif cid == "M05":
                            res = run_m05_trial(rt, tr, var, 60, outdir)
                        elif cid == "S12":
                            cap = pilot_rates.get(tr, 15000.0)
                            res = run_s12_trial(rt, tr, cap * 1.25, cap * 0.25, outdir)
                        elif cid == "S11":
                            cap = pilot_rates.get(tr, 15000.0)
                            res = run_s11_trial(rt, tr, args.soak_seconds, cap * 0.70, outdir)
                        else:
                            res = run_m04_trial(rt, tr, args.soak_seconds, 200.0, outdir)
                        sample = {
                            "trial": trial, "status": res["status"],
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
                        by_rt[rt].append(sample)
                        print(f"[{cid}/{tr}/{var}] {rt} trial {trial}/{n_trials}: {sample['status']}", flush=True)

                group_recs = []
                for rt in RUNTIMES:
                    samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                    st = "PASS" if len(samples) == n_trials and all(s["status"] == "PASS" for s in samples) else next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                    group_recs.append({
                        "case_id": cid, "category": cat, "tier": tier, "track": tr,
                        "variant": var, "runtime": rt, "status": st,
                        "primary_metric": pmetric, "unit": unit, "direction": direction,
                        "samples": samples,
                        "evidence_path": str(pathlib.Path("raw") / cid / tr / var / rt),
                        "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                        "summary": {},
                    })
                summarize_group_records(group_recs, seed=SEED, expected_trials=n_trials)
                records.extend(group_recs)
                save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [cid, tr, var]})

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "soak_seconds": args.soak_seconds, "pilot_rates": pilot_rates, "runner": "run_full_wave3_soak.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
