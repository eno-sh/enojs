#!/usr/bin/env python3
import argparse
import json
import math
import os
import pathlib
import random
import select
import statistics
import subprocess
import threading
import time

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
FIX = BASE / "scratch/quick-startup"
SCRATCH = BASE / "scratch"
RUN = BASE / "runs/quick-startup-20261229"
SEED = 20261229
RUNTIMES = ("enojs", "node", "bun", "deno")
MANIFEST_SHA = "8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3"
CASE_META = {
    "M01": ("Memory", "steady RSS", "MiB", "lower", 5, 30),
    "P01": ("Startup", "milliseconds", "milliseconds", "lower", 30, None),
    "T01": ("TypeScript", "milliseconds", "milliseconds", "lower", 5, None),
}


def runtime_argv(runtime, case):
    if runtime == "enojs":
        script = FIX / ("m01.mjs" if case == "M01" else "p01.mjs" if case == "P01" else "t01/main.ts")
        return [str(SCRATCH / "eno-source/target/release/eno"), str(script)]
    if runtime == "node":
        script = FIX / ("m01.mjs" if case == "M01" else "p01.mjs" if case == "P01" else "t01/main.ts")
        return [str(SCRATCH / "runtimes/node/bin/node"), str(script)]
    if runtime == "bun":
        script = FIX / ("m01.mjs" if case == "M01" else "p01.mjs" if case == "P01" else "t01/main.ts")
        return [str(SCRATCH / "runtimes/bun/bun"), str(script)]
    script = FIX / ("m01.mjs" if case == "M01" else "p01.mjs" if case == "P01" else "t01/main.ts")
    argv = [str(SCRATCH / "runtimes/deno/deno"), "run", "--no-prompt",
            "--allow-read=" + str(FIX), "--no-check"]
    return argv + [str(script)]


def save_json(path, obj):
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def proc_rss(pid):
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024 * 1024)
    except Exception:
        return None


def invoke(case, runtime, trial, outdir, warmup=False):
    argv = runtime_argv(runtime, case)
    outdir.mkdir(parents=True, exist_ok=True)
    started = time.perf_counter()
    rss = []
    reason = None
    exit_code = None
    stdout = ""
    stderr = ""
    primary = None
    status = "FAILED_RUNTIME"
    if case != "M01":
        try:
            proc = subprocess.run(argv, cwd=BASE / "deps", capture_output=True,
                                  text=True, timeout=120,
                                  env={**os.environ, "TZ": "UTC", "NO_COLOR": "1"})
            stdout, stderr, exit_code = proc.stdout, proc.stderr, proc.returncode
            elapsed = time.perf_counter() - started
            if case == "P01":
                valid = exit_code == 0 and stdout.strip() == "P01_OK"
            else:
                valid = exit_code == 0 and stdout.strip() == "T01_OK 4851"
            if valid:
                status = "PASS"
                primary = elapsed * 1000
            elif exit_code != 0 and case == "T01" and any(
                token in stderr.lower()
                for token in ("unknown file extension", "unsupported typescript",
                              "typescript syntax is not supported", "cannot load .ts")
            ):
                status = "UNSUPPORTED"
                reason = "runtime rejected the type-only TypeScript entrypoint"
            elif exit_code == 0:
                status = "FAILED_CORRECTNESS"
                reason = "stdout marker or T01 oracle did not match"
            else:
                reason = "process exited nonzero"
        except subprocess.TimeoutExpired as exc:
            stdout = exc.stdout.decode(errors="replace") if isinstance(exc.stdout, bytes) else (exc.stdout or "")
            stderr = exc.stderr.decode(errors="replace") if isinstance(exc.stderr, bytes) else (exc.stderr or "")
            elapsed = time.perf_counter() - started
            exit_code = 124
            reason = "process timed out after 120 seconds"
    else:
        proc = None
        try:
            proc = subprocess.Popen(argv, cwd=BASE / "deps", stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, text=True, bufsize=1,
                                    env={**os.environ, "TZ": "UTC", "NO_COLOR": "1"})
            deadline = time.monotonic() + 15
            ready_line = ""
            while time.monotonic() < deadline and proc.poll() is None:
                if select.select([proc.stdout], [], [], 0.2)[0]:
                    ready_line = proc.stdout.readline()
                    if ready_line.strip() == "READY_M01":
                        break
            if ready_line.strip() != "READY_M01":
                raise RuntimeError("did not receive READY_M01")
            rss_started = time.monotonic()
            values = []
            stop = threading.Event()

            def watch():
                while not stop.wait(0.1):
                    v = proc_rss(proc.pid)
                    if v is not None:
                        values.append((time.monotonic() - rss_started, v))

            monitor = threading.Thread(target=watch, daemon=True)
            monitor.start()
            rest, stderr = proc.communicate(timeout=40)
            stop.set()
            monitor.join(timeout=1)
            stdout = ready_line + rest
            exit_code = proc.returncode
            elapsed = time.perf_counter() - started
            rss = [v for _, v in values]
            steady = [v for t, v in values if t >= 20]
            valid = exit_code == 0 and "M01_DONE" in stdout and len(steady) >= 50
            if valid:
                status = "PASS"
                primary = statistics.median(steady)
            elif exit_code == 0:
                status = "FAILED_CORRECTNESS"
                reason = "M01 completion marker or steady RSS sampling window missing"
            else:
                reason = "M01 process exited nonzero"
        except subprocess.TimeoutExpired:
            elapsed = time.perf_counter() - started
            exit_code = 124
            reason = "M01 process timed out"
            if proc is not None:
                proc.kill()
                stdout, stderr = proc.communicate()
        except Exception as exc:
            elapsed = time.perf_counter() - started
            reason = repr(exc)
            if proc is not None and proc.poll() is None:
                proc.kill()
                stdout, stderr = proc.communicate()

    (outdir / "stdout.txt").write_text(stdout)
    (outdir / "stderr.txt").write_text(stderr)
    metadata = {
        "case_id": case, "runtime": runtime, "trial": trial,
        "kind": "warmup" if warmup else "measurement", "status": status,
        "exit_code": exit_code, "argv": argv, "elapsed_seconds": elapsed,
        "primary_value": None if warmup else primary,
        "sampled_peak_rss_mib": max(rss) if rss else None,
        "steady_rss_sample_count": len(rss), "reason": reason,
        "raw_path": str(outdir.relative_to(RUN)),
    }
    save_json(outdir / "metadata.json", metadata)
    return metadata


def percentile(values, p):
    a = sorted(values)
    return a[max(0, min(len(a)-1, math.ceil(p * len(a)) - 1))]


def bootstrap_ci(values, seed):
    rng = random.Random(seed)
    n = len(values)
    draws = sorted(statistics.median(rng.choices(values, k=n)) for _ in range(10000))
    return draws[249], draws[9749]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--resume", action="store_true")
    args = ap.parse_args()
    RUN.mkdir(parents=True, exist_ok=True)
    (RUN / "raw").mkdir(exist_ok=True)
    rng = random.Random(SEED)
    trial_counts = {case: CASE_META[case][4] for case in CASE_META}
    completed = {}
    if args.resume:
        for p in (RUN / "raw").rglob("metadata.json"):
            try:
                x = json.loads(p.read_text())
                if x.get("kind") == "measurement":
                    completed[(x["case_id"], x["runtime"], x["trial"])] = x
            except Exception:
                pass
    schedule = []
    warm_schedule = []
    records = []
    for case in ("M01", "P01", "T01"):
        # Five fresh-process warmups in balanced randomized order.
        warm_by_runtime = {r: [] for r in RUNTIMES}
        for i in range(1, 6):
            order = list(RUNTIMES)
            rng.shuffle(order)
            warm_schedule.append({"case_id": case, "round": i, "runtime_order": order})
            for runtime in order:
                outdir = RUN / "raw" / case / runtime / "warmup" / f"trial-{i:02d}"
                metadata_path = outdir / "metadata.json"
                if metadata_path.exists():
                    try:
                        warm_by_runtime[runtime].append(json.loads(metadata_path.read_text()))
                        continue
                    except Exception:
                        pass
                warm_by_runtime[runtime].append(invoke(case, runtime, i, outdir, warmup=True))
        by_runtime = {r: [] for r in RUNTIMES}
        for trial in range(1, trial_counts[case] + 1):
            order = list(RUNTIMES)
            rng.shuffle(order)
            schedule.append({"case_id": case, "trial": trial, "runtime_order": order})
            for runtime in order:
                key = (case, runtime, trial)
                if key in completed:
                    sample = completed[key]
                else:
                    outdir = RUN / "raw" / case / runtime / f"trial-{trial:02d}"
                    sample = invoke(case, runtime, trial, outdir)
                    with (RUN / "commands.jsonl").open("a") as f:
                        f.write(json.dumps(sample, sort_keys=True) + "\n")
                by_runtime[runtime].append(sample)
        category, metric, unit, direction, _, _ = CASE_META[case]
        case_rows = []
        for runtime in RUNTIMES:
            samples = by_runtime[runtime]
            values = [x["primary_value"] for x in samples
                      if x["status"] == "PASS" and x["primary_value"] is not None]
            if len(values) == trial_counts[case]:
                status = "PASS"
                med = statistics.median(values)
                low, high = bootstrap_ci(values, SEED + sum(map(ord, case + runtime)))
                summary = {
                    "median": med, "ci95_low": low, "ci95_high": high,
                    "rank": None, "valid_trials": len(values),
                    "comparison": "not_ranked", "gap_to_leader_pct": None,
                    "metrics": {
                        "min": {"value": min(values), "unit": unit},
                        "max": {"value": max(values), "unit": unit},
                        "iqr": {"value": percentile(values, .75)-percentile(values, .25), "unit": unit},
                        "mad": {"value": statistics.median(abs(x-med) for x in values), "unit": unit},
                    },
                }
            elif samples and all(x["status"] == "UNSUPPORTED" for x in samples):
                status = "UNSUPPORTED"
                summary = {"median": None, "ci95_low": None, "ci95_high": None,
                           "rank": None, "valid_trials": 0, "comparison": "not_ranked",
                           "gap_to_leader_pct": None}
            else:
                status = next((x["status"] for x in samples if x["status"] != "PASS"), "INCOMPLETE")
                summary = {"median": None, "ci95_low": None, "ci95_high": None,
                           "rank": None, "valid_trials": len(values), "comparison": "not_ranked",
                           "gap_to_leader_pct": None}
            rec = {
                "case_id": case, "category": category, "tier": "quick",
                "track": "portable", "variant": "default", "runtime": runtime,
                "status": status, "primary_metric": metric, "unit": unit,
                "direction": direction,
                "samples": [{
                    "trial": x["trial"], "status": x["status"],
                    "primary_value": x["primary_value"],
                    "raw_path": str(pathlib.Path("raw") / case / runtime /
                                    f"trial-{x['trial']:02d}"),
                    "elapsed_seconds": x["elapsed_seconds"],
                    "reason": x.get("reason", ""),
                    "metrics": {
                        "sampled_peak_rss_mib": {
                            "value": x.get("sampled_peak_rss_mib"), "unit": "MiB"
                        }
                    },
                } for x in samples],
                "evidence_path": str(pathlib.Path("raw") / case / runtime),
                "summary": summary,
            }
            case_rows.append(rec)
        passing = [r for r in case_rows if r["status"] == "PASS"]
        passing.sort(key=lambda r: r["summary"]["median"], reverse=direction == "higher")
        leader = passing[0]["summary"]["median"] if passing else None
        for idx, rec in enumerate(passing):
            rec["summary"]["rank"] = idx + 1
            rec["summary"]["comparison"] = "leader" if idx == 0 else "inconclusive"
            if leader not in (None, 0):
                rec["summary"]["gap_to_leader_pct"] = (
                    (leader-rec["summary"]["median"])/leader*100 if direction == "higher"
                    else (rec["summary"]["median"]-leader)/leader*100
                )
        records.extend(case_rows)
    save_json(RUN / "schedule.json", {
        "seed": SEED, "warmups_per_runtime_case": 5,
        "warmup_schedule": warm_schedule, "measurement_schedule": schedule,
    })
    output = {
        "schema_version": "1.0", "run_id": "quick-startup-20261229",
        "lock_sha256": "PENDING_LOCK_SHA256", "manifest_sha256": MANIFEST_SHA,
        "environment_path": "environment.json", "capabilities_path": "capabilities.json",
        "measurement_config": {
            "seed": SEED, "warmups_per_runtime_case": 5,
            "trials": {"P01": 30, "M01": 5, "T01": 5},
            "runtime_order": "seeded randomized within each case/trial block",
            "M01": "30 seconds after READY; steady RSS median over final 10 seconds",
            "T01": "erasable type-only TS; Deno run uses --no-check",
        },
        "records": records,
    }
    save_json(RUN / "results.json", output)
    print(json.dumps({"run": str(RUN), "records": len(records),
                      "trials": sum(trial_counts.values()) * len(RUNTIMES)}, sort_keys=True))


if __name__ == "__main__":
    main()
