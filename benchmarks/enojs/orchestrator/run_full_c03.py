#!/usr/bin/env python3
import json
import math
import os
import pathlib
import random
import statistics
import subprocess
import threading
import time

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
WORKLOAD = BASE / "full_c03_workload.mjs"
RUN = BASE / "runs/full-c03-20261229"
SEED = 20261229
MANIFEST_SHA = "8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3"
RUNTIMES = ("enojs", "node", "bun", "deno")
TRIALS = 7


def commands():
    runtimes = SCRATCH / "runtimes"
    eno = SCRATCH / "eno-source/target/release/eno"
    return {
        "enojs": [str(eno), str(WORKLOAD)],
        "node": [str(runtimes / "node/bin/node"), str(WORKLOAD)],
        "bun": [str(runtimes / "bun/bun"), str(WORKLOAD)],
        "deno": [str(runtimes / "deno/deno"), "run", "--no-prompt",
                 "--allow-env=ITERATIONS,WARMUP_ITERATIONS", str(WORKLOAD)],
    }


def save_json(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def rss_mib(pid):
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024 * 1024)
    except Exception:
        return None


def median_ci(values, seed):
    rng = random.Random(seed)
    draws = sorted(statistics.median(rng.choices(values, k=len(values))) for _ in range(10000))
    return draws[249], draws[9749]


def main():
    RUN.mkdir(parents=True, exist_ok=True)
    (RUN / "raw").mkdir(exist_ok=True)
    rng = random.Random(SEED)
    schedule = []
    by_runtime = {runtime: [] for runtime in RUNTIMES}
    argv_by_runtime = commands()
    for trial in range(1, TRIALS + 1):
        order = list(RUNTIMES)
        rng.shuffle(order)
        schedule.append({
            "case_id": "C03", "track": "portable", "variant": "default",
            "trial": trial, "runtime_order": order,
        })
        for runtime in order:
            outdir = RUN / "raw" / "C03" / "portable" / runtime / "default" / f"trial-{trial:02d}"
            outdir.mkdir(parents=True, exist_ok=True)
            argv = argv_by_runtime[runtime]
            env = {**os.environ, "ITERATIONS": "10", "WARMUP_ITERATIONS": "5",
                   "TZ": "UTC", "NO_COLOR": "1"}
            started = time.perf_counter()
            process = subprocess.Popen(argv, cwd=BASE / "deps", env=env,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                       text=True, bufsize=1)
            rss_samples = []
            stop = threading.Event()

            def watch(pid=process.pid):
                while not stop.wait(0.01):
                    value = rss_mib(pid)
                    if value is not None:
                        rss_samples.append(value)

            monitor = threading.Thread(target=watch, daemon=True)
            monitor.start()
            try:
                stdout, stderr = process.communicate(timeout=180)
                exit_code = process.returncode
            except subprocess.TimeoutExpired:
                process.kill()
                stdout, stderr = process.communicate()
                exit_code = 124
            elapsed_wall = time.perf_counter() - started
            stop.set()
            monitor.join(timeout=1)
            (outdir / "stdout.txt").write_text(stdout)
            (outdir / "stderr.txt").write_text(stderr)
            result = None
            for line in stdout.splitlines():
                if line.startswith("RESULT "):
                    result = json.loads(line[7:])
            valid = bool(exit_code == 0 and result and result.get("valid") is True
                         and result.get("case") == "C03")
            status = "PASS" if valid else ("FAILED_CORRECTNESS" if exit_code == 0 else "FAILED_RUNTIME")
            sample = {
                "case_id": "C03", "track": "portable", "variant": "default",
                "runtime": runtime, "trial": trial, "status": status,
                "exit_code": exit_code, "argv": argv,
                "elapsed_seconds": result.get("elapsed_seconds") if result else None,
                "primary_value": result.get("primary_value") if result else None,
                "valid_operations": result.get("iterations") if result else None,
                "failed_operations": 0 if valid else None,
                "result": result, "process_wall_seconds": elapsed_wall,
                "sampled_peak_rss_mib": max(rss_samples) if rss_samples else None,
                "raw_path": str(outdir.relative_to(RUN)),
                "reason": "" if valid else "matrix oracle mismatch or process failure",
            }
            save_json(outdir / "metadata.json", sample)
            with (RUN / "commands.jsonl").open("a") as f:
                f.write(json.dumps(sample, sort_keys=True) + "\n")
            by_runtime[runtime].append(sample)
            print(f"[{trial}/{TRIALS}] C03 {runtime}: {status}", flush=True)

    records = []
    for runtime in RUNTIMES:
        samples = by_runtime[runtime]
        values = [x["primary_value"] for x in samples
                  if x["status"] == "PASS" and isinstance(x["primary_value"], (int, float))]
        status = "PASS" if len(values) == TRIALS else next(
            (x["status"] for x in samples if x["status"] != "PASS"), "INCOMPLETE"
        )
        if len(values) == TRIALS:
            med = statistics.median(values)
            low, high = median_ci(values, SEED + sum(map(ord, "C03" + runtime)))
            q1, q3 = sorted(values)[max(0, math.ceil(.25 * len(values)) - 1)], sorted(values)[
                max(0, math.ceil(.75 * len(values)) - 1)
            ]
            summary = {
                "median": med, "ci95_low": low, "ci95_high": high,
                "rank": None, "valid_trials": len(values), "comparison": "not_ranked",
                "gap_to_leader_pct": None,
                "metrics": {
                    "min": {"value": min(values), "unit": "iterations/s"},
                    "max": {"value": max(values), "unit": "iterations/s"},
                    "iqr": {"value": q3 - q1, "unit": "iterations/s"},
                    "mad": {"value": statistics.median(abs(x - med) for x in values),
                            "unit": "iterations/s"},
                },
            }
        else:
            summary = {
                "median": None, "ci95_low": None, "ci95_high": None,
                "rank": None, "valid_trials": len(values),
                "comparison": "not_ranked", "gap_to_leader_pct": None,
            }
        records.append({
            "case_id": "C03", "category": "CPU", "tier": "full",
            "track": "portable", "variant": "default", "runtime": runtime,
            "status": status, "primary_metric": "iterations/s", "unit": "iterations/s",
            "direction": "higher",
            "samples": [{
                "trial": x["trial"], "status": x["status"],
                "primary_value": x["primary_value"],
                "raw_path": str(pathlib.Path("raw") / "C03" / "portable" /
                                runtime / "default" / f"trial-{x['trial']:02d}"),
                "valid_operations": x["valid_operations"],
                "failed_operations": x["failed_operations"],
                "elapsed_seconds": x["elapsed_seconds"],
                "metrics": {
                    "process_wall_seconds": {"value": x["process_wall_seconds"], "unit": "seconds"},
                    "sampled_peak_rss_mib": {"value": x["sampled_peak_rss_mib"], "unit": "MiB"},
                },
                "reason": x["reason"],
            } for x in samples],
            "evidence_path": str(pathlib.Path("raw") / "C03" / "portable" / runtime / "default"),
            "summary": summary,
        })
    passing = [x for x in records if x["status"] == "PASS"]
    passing.sort(key=lambda x: x["summary"]["median"], reverse=True)
    leader = passing[0]["summary"]["median"] if passing else None
    for index, record in enumerate(passing):
        record["summary"]["rank"] = index + 1
        record["summary"]["comparison"] = "leader" if index == 0 else "inconclusive"
        if leader:
            record["summary"]["gap_to_leader_pct"] = (
                (leader - record["summary"]["median"]) / leader * 100
            )
    save_json(RUN / "schedule.json", {"seed": SEED, "schedule": schedule})
    output = {
        "schema_version": "1.0", "run_id": "full-c03-20261229",
        "lock_sha256": "PENDING_LOCK_SHA256", "manifest_sha256": MANIFEST_SHA,
        "environment_path": "environment.json", "capabilities_path": "capabilities.json",
        "measurement_config": {
            "trials": TRIALS, "warmup_iterations_per_fresh_process": 5,
            "measured_iterations_per_process": 10, "seed": SEED,
            "runtime_order": "seeded randomized by case/trial block",
            "scope": "single full-tier representative CPU case only; not the 75-case Full tier",
        },
        "records": records,
    }
    save_json(RUN / "results.json", output)
    print(json.dumps({"run": str(RUN), "records": len(records), "trials": TRIALS}, sort_keys=True))


if __name__ == "__main__":
    main()
