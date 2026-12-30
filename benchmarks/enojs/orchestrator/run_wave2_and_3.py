#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
import pathlib
import subprocess
import sys

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
RUNS = BASE / "runs"


def run_step(label: str, argv: list[str]) -> int:
    print(f"\n=== STEP {label} ===", flush=True)
    r = subprocess.run(argv)
    print(f"=== STEP {label} EXIT={r.returncode} ===", flush=True)
    return r.returncode


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--skip-soak", action="store_true")
    args = ap.parse_args()

    work_tmp = BASE / "work_tmp"
    work_tmp.mkdir(parents=True, exist_ok=True)
    os.environ["TMPDIR"] = str(work_tmp)

    if not args.skip_build:
        env = os.environ.copy()
        env["GOAMD64"] = "v1"
        env["GOCACHE"] = str(SCRATCH / "go-cache")
        env["GOPATH"] = str(SCRATCH / "go-mod-cache")
        subprocess.run(
            ["go", "build", "-trimpath", "-buildvcs=false", "-ldflags=-buildid=",
             "-o", str(SCRATCH / "bin/go_full_wave2"), str(BASE / "go_full_wave2.go")],
            check=True, env=env,
        )

    lock_path = BASE / "BENCHMARK_LOCK.wave2.json"
    lock_sha = hashlib.sha256(lock_path.read_bytes()).hexdigest() if lock_path.exists() else ("0" * 64)

    if not (RUNS / "full-wave2-20261229/results.json").exists():
        run_step("wave2_core", [sys.executable, str(BASE / "run_full_wave2.py"), "--resume", "--trials", "5", "--lock-sha256", lock_sha])
    if not (RUNS / "full-wave2-workflows-20261229/results.json").exists():
        run_step("wave2_workflows", [sys.executable, str(BASE / "run_full_wave2_workflows.py"), "--resume", "--trials", "5", "--lock-sha256", lock_sha])
    if not (RUNS / "full-wave2-conformance-20261229/results.json").exists():
        run_step("wave2_conformance", [sys.executable, str(BASE / "run_wave2_conformance.py"), "--lock-sha256", lock_sha])

    print("\n=== WAVE2_DONE ===", flush=True)
    if args.skip_soak:
        return 0

    if not (RUNS / "full-wave3-soak-20261229/results.json").exists():
        run_step("wave3_soak", [sys.executable, str(BASE / "run_full_wave3_soak.py"), "--resume", "--lock-sha256", lock_sha])

    print("\n=== WAVE3_DONE ===", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
