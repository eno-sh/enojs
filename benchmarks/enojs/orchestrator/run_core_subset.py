#!/usr/bin/env python3
import argparse, hashlib, json, math, os, pathlib, random, statistics, subprocess, threading, time

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
FIXTURES = SCRATCH / "fixtures"
RUN = BASE / "runs" / "quick-core-20261229"
SEED = 20261229
RUNTIMES = ("enojs", "node", "bun", "deno")
CASE_META = {
    "A01": ("Async", "valid steps/s", "steps/s", "higher"),
    "C01": ("CPU", "MiB/s", "MiB/s", "higher"),
    "C02": ("CPU", "iterations/s", "iterations/s", "higher"),
    "I01": ("Filesystem", "MiB/s", "MiB/s", "higher"),
}

def commands():
    r = SCRATCH / "runtimes"
    return {
        "enojs": [str(SCRATCH / "eno-source/target/release/eno"), str(BASE / "core_workload.mjs")],
        "node": [str(r / "node/bin/node"), str(BASE / "core_workload.mjs")],
        "bun": [str(r / "bun/bun"), str(BASE / "core_workload.mjs")],
        "deno": [str(r / "deno/deno"), "run", "--no-prompt",
                 "--allow-read=" + str(FIXTURES),
                 "--allow-env=CASE,FIXTURES,VARIANT,WARMUP_ITERATIONS",
                 str(BASE / "core_workload.mjs")],
    }

def rss_mib(pid):
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024*1024)
    except Exception:
        return None

def pct(xs, p):
    a = sorted(xs)
    return a[max(0, min(len(a)-1, math.ceil(p*len(a))-1))] if a else None

def bootstrap_median(xs, seed):
    rng = random.Random(seed)
    n = len(xs)
    vals = sorted(statistics.median(rng.choices(xs, k=n)) for _ in range(10000))
    return vals[249], vals[9749]

def summarize(values, seed):
    if not values:
        return {"median": None, "min": None, "max": None, "iqr": None,
                "mad": None, "ci95_low": None, "ci95_high": None}
    med = statistics.median(values)
    q1, q3 = pct(values, .25), pct(values, .75)
    return {"median": med, "min": min(values), "max": max(values),
            "iqr": q3-q1, "mad": statistics.median(abs(x-med) for x in values),
            "ci95_low": bootstrap_median(values, seed)[0],
            "ci95_high": bootstrap_median(values, seed)[1]}

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--cases", default="A01,C01,C02,I01")
    args = ap.parse_args()
    requested = [x.strip() for x in args.cases.split(",") if x.strip()]
    unknown = set(requested)-set(CASE_META)
    if unknown:
        raise SystemExit("unsupported by this runner: " + ",".join(sorted(unknown)))
    RUN.mkdir(parents=True, exist_ok=True)
    (RUN / "raw").mkdir(exist_ok=True)
    commands_by_runtime = commands()
    env_base = os.environ.copy()
    eno_src = SCRATCH / "eno-source"
    env_base["LD_LIBRARY_PATH"] = str(eno_src / "target/release") + ":" + str(eno_src / "target/libjs-build/lib") + ":" + env_base.get("LD_LIBRARY_PATH", "")
    rng = random.Random(SEED)
    rows = []
    schedule = []
    for case_id in requested:
        category, metric, unit, direction = CASE_META[case_id]
        by_runtime = {r: [] for r in RUNTIMES}
        for trial in range(1, args.trials+1):
            block = list(RUNTIMES)
            rng.shuffle(block)
            schedule.append({"case_id": case_id, "track": "portable", "variant": "default",
                             "trial": trial, "runtime_order": block})
            for runtime in block:
                outdir = RUN / "raw" / case_id / "portable" / runtime / "default" / f"trial-{trial:02d}"
                outdir.mkdir(parents=True, exist_ok=True)
                env = env_base.copy()
                env.update({"CASE": case_id, "FIXTURES": str(FIXTURES),
                            "VARIANT": "default", "WARMUP_ITERATIONS": "5"})
                argv = commands_by_runtime[runtime]
                started = time.perf_counter()
                proc = subprocess.Popen(argv, cwd=BASE/"deps", env=env,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                        text=True, bufsize=1)
                rss_values = []
                done = threading.Event()
                def watch():
                    while not done.wait(.005):
                        val = rss_mib(proc.pid)
                        if val is not None:
                            rss_values.append(val)
                monitor = threading.Thread(target=watch, daemon=True)
                monitor.start()
                try:
                    stdout, stderr = proc.communicate(timeout=120)
                    rc = proc.returncode
                except subprocess.TimeoutExpired:
                    proc.kill()
                    stdout, stderr = proc.communicate()
                    rc = 124
                elapsed_wall = time.perf_counter() - started
                done.set(); monitor.join(timeout=1)
                (outdir/"stdout.txt").write_text(stdout)
                (outdir/"stderr.txt").write_text(stderr)
                result = None
                for line in stdout.splitlines():
                    if line.startswith("RESULT "):
                        result = json.loads(line[7:])
                valid = bool(rc == 0 and result and result.get("valid") is True
                             and result.get("case") == case_id)
                status = "PASS" if valid else ("FAILED_CORRECTNESS" if rc == 0 else "FAILED_RUNTIME")
                primary = result.get("primary_value") if result else None
                evidence = {"trial": trial, "status": status, "primary_value": primary,
                            "valid_operations": result.get("operations") if result else None,
                            "failed_operations": 0 if valid else None,
                            "elapsed_seconds": result.get("elapsed_seconds") if result else elapsed_wall,
                            "process_wall_seconds": elapsed_wall,
                            "sampled_peak_rss_mib": max(rss_values) if rss_values else None,
                            "result": result, "exit_code": rc, "argv": argv}
                (outdir/"metadata.json").write_text(json.dumps(evidence, indent=2)+"\n")
                by_runtime[runtime].append(evidence)
                with (RUN/"commands.jsonl").open("a") as f:
                    f.write(json.dumps({"case_id":case_id,"trial":trial,"runtime":runtime,
                                        "argv":argv,"exit_code":rc,"elapsed_wall_seconds":elapsed_wall,
                                        "raw_path":str(outdir.relative_to(RUN))})+"\n")
        runtime_rows = []
        for runtime in RUNTIMES:
            samples = by_runtime[runtime]
            vals = [s["primary_value"] for s in samples if s["status"] == "PASS" and isinstance(s["primary_value"], (int,float))]
            sample_statuses = {s["status"] for s in samples}
            if len(vals) == args.trials:
                status = "PASS"
            elif "FAILED_CORRECTNESS" in sample_statuses:
                status = "FAILED_CORRECTNESS"
            elif "FAILED_RUNTIME" in sample_statuses:
                status = "FAILED_RUNTIME"
            else:
                status = "INCOMPLETE"
            summary = (summarize(vals, SEED + sum(map(ord, case_id+runtime)))
                       if status == "PASS" else
                       {"median": None, "min": None, "max": None, "iqr": None,
                        "mad": None, "ci95_low": None, "ci95_high": None})
            rec = {"case_id":case_id,"category":category,"tier":"quick","track":"portable",
                   "variant":"default","runtime":runtime,"status":status,
                   "primary_metric":metric,"unit":unit,"direction":direction,
                   "samples":[{"trial":s["trial"],"status":s["status"],"primary_value":s["primary_value"],
                               "raw_path":str((pathlib.Path("raw")/case_id/"portable"/runtime/"default"/f"trial-{s['trial']:02d}").as_posix()),
                               "valid_operations":s["valid_operations"],"failed_operations":s["failed_operations"],
                               "elapsed_seconds":s["elapsed_seconds"],
                               "metrics":{"process_wall_seconds":{"value":s["process_wall_seconds"],"unit":"seconds"},
                                          "sampled_peak_rss_mib":{"value":s["sampled_peak_rss_mib"],"unit":"MiB"}}}
                              for s in samples],
                   "evidence_path":str(pathlib.Path("raw")/case_id/"portable"/runtime/"default"),
                   "summary":{"median":summary["median"],"ci95_low":summary["ci95_low"],"ci95_high":summary["ci95_high"],
                              "rank":None,"valid_trials":len(vals),"comparison":"not_ranked",
                              "gap_to_leader_pct":None,
                              "metrics":{"min":{"value":summary["min"],"unit":unit},
                                         "max":{"value":summary["max"],"unit":unit},
                                         "iqr":{"value":summary["iqr"],"unit":unit},
                                         "mad":{"value":summary["mad"],"unit":unit}}}}
            runtime_rows.append(rec)
        passing = [x for x in runtime_rows if x["status"] == "PASS" and x["summary"]["median"] is not None]
        passing.sort(key=lambda x:x["summary"]["median"], reverse=direction=="higher")
        for i, rec in enumerate(passing):
            rec["summary"]["rank"] = i+1
            rec["summary"]["comparison"] = "leader" if i == 0 else "inconclusive"
        leader = passing[0]["summary"]["median"] if passing else None
        for rec in runtime_rows:
            if rec in passing and leader is not None and leader != 0:
                rec["summary"]["gap_to_leader_pct"] = ((leader-rec["summary"]["median"])/leader*100 if direction=="higher"
                                                          else (rec["summary"]["median"]-leader)/leader*100)
        rows.extend(runtime_rows)
    (RUN/"schedule.json").write_text(json.dumps({"seed":SEED,"schedule":schedule},indent=2)+"\n")
    output = {"schema_version":"1.0","run_id":"quick-core-20261229",
              "lock_sha256":"PENDING_LOCK_SHA256","manifest_sha256":"8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3",
              "environment_path":"environment.json","capabilities_path":"capabilities.json",
              "measurement_config":{"trials":args.trials,"warmup_iterations_per_fresh_process":5,
                                    "seed":SEED,"runtime_order":"seeded randomized by trial block",
                                    "primary_timer":"performance.now inside same fixed JavaScript workload"},
              "records":rows}
    (RUN/"results.json").write_text(json.dumps(output,indent=2)+"\n")
    print(json.dumps({"run":str(RUN),"case_count":len(requested),"records":len(rows),
                      "trial_count":args.trials,"schedule":str(RUN/"schedule.json")},sort_keys=True))

if __name__=="__main__":
    main()
