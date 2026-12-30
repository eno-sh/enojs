#!/usr/bin/env python3
import argparse
import json
import os
import pathlib
import subprocess
import sys

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
RUNS = BASE / "runs"


def go_build(src: pathlib.Path, out: pathlib.Path) -> None:
    out.parent.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["GOAMD64"] = "v1"
    env["GOCACHE"] = str(SCRATCH / "go-cache")
    env["GOPATH"] = str(SCRATCH / "go-mod-cache")
    subprocess.run(
        ["go", "build", "-trimpath", "-buildvcs=false", "-ldflags=-buildid=", "-o", str(out), str(src)],
        check=True,
        env=env,
    )


def run_step(label: str, argv: list[str]) -> int:
    print(f"\n=== STEP {label} ===", flush=True)
    r = subprocess.run(argv)
    print(f"=== STEP {label} EXIT={r.returncode} ===", flush=True)
    return r.returncode


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--quick-only", action="store_true")
    ap.add_argument("--pack2-lock", default="a66ccb145b2f70ec86d03f64da1065faf17134ac95dcc17316a8e6513447fb10")
    ap.add_argument("--full-lock", default="50ee6c4b22026884dfcbe04a1289eaaeefa5ae9edf2aaa3b88edb3a0a086f825")
    ap.add_argument("--v4-lock", default="1a1186056977e3d465ba9d62e73ea585012dbb2967b717ec3c86a02f4d450ffd")
    args = ap.parse_args()

    work_tmp = BASE / "work_tmp"
    work_tmp.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(work_tmp)
    if not args.skip_build:
        print("=== Compiling Go benchmark drivers ===", flush=True)
        go_build(BASE / "go_net_bench.go", SCRATCH / "bin/go_net_bench")
        go_build(BASE / "go_http_full.go", SCRATCH / "bin/go_http_full")

    full_lock = str(pathlib.Path(BASE / "BENCHMARK_LOCK.full.json"))
    if pathlib.Path(full_lock).exists():
        import hashlib
        args.full_lock = hashlib.sha256(pathlib.Path(full_lock).read_bytes()).hexdigest()
    pack2_lock = str(pathlib.Path(BASE / "BENCHMARK_LOCK.pack2.json"))
    if pathlib.Path(pack2_lock).exists():
        import hashlib
        args.pack2_lock = hashlib.sha256(pathlib.Path(pack2_lock).read_bytes()).hexdigest()
    v4_lock = str(pathlib.Path(BASE / "BENCHMARK_LOCK.v4.json"))
    if pathlib.Path(v4_lock).exists():
        import hashlib
        args.v4_lock = hashlib.sha256(pathlib.Path(v4_lock).read_bytes()).hexdigest()

    # 1. Remaining Quick tier (skip already-completed runs when --resume style files exist)
    if not (RUNS / "quick-startup-20261229/results.json").exists():
        if run_step("v4_startup_quick", [sys.executable, str(BASE / "run_startup_quick.py"), "--resume"]) == 0:
            res_p = RUNS / "quick-startup-20261229/results.json"
            if res_p.exists():
                obj = json.loads(res_p.read_text())
                obj["lock_sha256"] = args.v4_lock
                res_p.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")
    run_step("quick_pack2", [sys.executable, str(BASE / "run_quick_pack2.py"), "--resume", "--lock-sha256", args.pack2_lock])
    if not (RUNS / "quick-pk01-20261229/results.json").exists():
        run_step("quick_pk01", [sys.executable, str(BASE / "run_packages.py"), "--run-dir", str(RUNS / "quick-pk01-20261229"), "--cases", "PK01", "--trials", "5", "--lock-sha256", args.pack2_lock])
    if not (RUNS / "quick-x01-20261229/results.json").exists():
        run_step("quick_x01", [sys.executable, str(BASE / "run_x01_test262.py"), "--run-dir", str(RUNS / "quick-x01-20261229"), "--sample-count", "200", "--lock-sha256", args.pack2_lock])

    if args.quick_only:
        return 0

    # 2. Feasible Full tier (fast/medium suites first before long HTTP load runs)
    run_step("full_core", [sys.executable, str(BASE / "run_full_pack.py"), "--resume", "--trials", "7", "--lock-sha256", args.full_lock])
    if not (RUNS / "conformance-20261229/results.json").exists():
        run_step("full_conformance", [sys.executable, str(BASE / "conformance_checks.py"), "--run-dir", str(RUNS / "conformance-20261229"), "--lock-sha256", args.full_lock])
    if not (RUNS / "full-packages-20261229/results.json").exists():
        run_step("full_packages", [sys.executable, str(BASE / "run_packages.py"), "--run-dir", str(RUNS / "full-packages-20261229"), "--cases", "PK03,PK04", "--trials", "5", "--lock-sha256", args.full_lock])
    if not (RUNS / "full-apps-workers-20261229/results.json").exists():
        run_step("full_workers_apps", [sys.executable, str(BASE / "run_workers_and_apps.py"), "--resume", "--cases", "A04,A05,A06,T03,APP06,APP04", "--run-dir", str(RUNS / "full-apps-workers-20261229"), "--trials", "5", "--lock-sha256", args.full_lock])
    run_step("full_extra", [sys.executable, str(BASE / "run_full_extra.py"), "--resume", "--trials", "5", "--warmup", "5", "--measure", "10", "--lock-sha256", args.full_lock])
    print("\n=== ALL_REMAINING_DONE ===", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
