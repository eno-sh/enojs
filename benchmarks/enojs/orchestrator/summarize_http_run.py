#!/usr/bin/env python3
import argparse
import csv
import hashlib
import json
import math
import pathlib
import random
import statistics

ROOT = pathlib.Path(__file__).parents[1]
MANIFEST_PATH = ROOT / "benchmark-manifest.json"
RUNTIMES = ("enojs", "node", "bun", "deno")


def median_ci(values, seed):
    rng = random.Random(seed)
    n = len(values)
    draws = sorted(statistics.median(rng.choices(values, k=n)) for _ in range(10000))
    return draws[249], draws[9749]


def percentile(values, p):
    items = sorted(values)
    return items[max(0, min(len(items) - 1, math.ceil(p * len(items)) - 1))]


def status_for(samples, expected):
    if len(samples) < expected:
        return "INCOMPLETE"
    if all(x["status"] == "PASS" for x in samples):
        return "PASS"
    for status in ("FAILED_HARNESS", "FAILED_CORRECTNESS", "FAILED_RUNTIME",
                   "UNSUPPORTED", "SKIPPED_ENVIRONMENT", "NOT_APPLICABLE"):
        if any(x["status"] == status for x in samples):
            return status
    return "INCOMPLETE"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run_dir", type=pathlib.Path)
    ap.add_argument("--lock-sha256", required=True)
    ap.add_argument("--expected-trials", type=int, default=5)
    args = ap.parse_args()
    run_dir = args.run_dir.resolve()
    manifest = json.loads(MANIFEST_PATH.read_text())
    cases = {x["id"]: x for x in manifest["cases"]}
    grouped = {}
    for path in sorted((run_dir / "raw").rglob("metadata.json")):
        try:
            sample = json.loads(path.read_text())
        except Exception as exc:
            sample = {
                "case_id": path.parents[4].name, "track": path.parents[3].name,
                "variant": path.parents[2].name, "runtime": path.parents[1].name,
                "trial": 0, "status": "FAILED_HARNESS", "primary_value": None,
                "reason": f"metadata parse error: {exc!r}",
            }
        key = (sample["case_id"], sample["track"], sample["variant"], sample["runtime"])
        grouped.setdefault(key, []).append(sample)

    records = []
    for key in sorted(grouped):
        case_id, track, variant, runtime = key
        definition = cases[case_id]
        samples = sorted(grouped[key], key=lambda x: x.get("trial", 0))
        status = status_for(samples, args.expected_trials)
        primary_unit = (
            "requests/s" if "requests/s" in definition["primary_metric"]
            else definition["primary_metric"]
        )
        values = [
            x["primary_value"] for x in samples
            if x.get("status") == "PASS" and isinstance(x.get("primary_value"), (int, float))
        ]
        if status == "PASS" and len(values) == args.expected_trials:
            med = statistics.median(values)
            ci_low, ci_high = median_ci(
                values, manifest["seed"] + sum(map(ord, "".join(key)))
            )
            summary = {
                "median": med, "ci95_low": ci_low, "ci95_high": ci_high,
                "rank": None, "valid_trials": len(values), "comparison": "not_ranked",
                "gap_to_leader_pct": None,
                "metrics": {
                    "min": {"value": min(values), "unit": primary_unit},
                    "max": {"value": max(values), "unit": primary_unit},
                    "iqr": {
                        "value": percentile(values, .75) - percentile(values, .25),
                        "unit": primary_unit,
                    },
                    "mad": {
                        "value": statistics.median(abs(x - med) for x in values),
                        "unit": primary_unit,
                    },
                },
            }
        else:
            summary = {
                "median": None, "ci95_low": None, "ci95_high": None,
                "rank": None, "valid_trials": len(values), "comparison": "not_ranked",
                "gap_to_leader_pct": None,
            }
        record_samples = []
        for sample in samples:
            raw_path = sample.get("raw_path")
            if raw_path is None:
                raw_path = str(pathlib.Path("raw") / case_id / track / variant /
                               runtime / f"trial-{sample.get('trial', 0):02d}")
            metrics = {}
            for name, unit in (
                ("p50_ms", "ms"), ("p90_ms", "ms"), ("p95_ms", "ms"),
                ("p99_ms", "ms"), ("max_ms", "ms"),
                ("server_cpu_seconds_measurement", "seconds"),
                ("client_cpu_seconds", "seconds"),
                ("server_sampled_peak_rss_mib", "MiB"),
                ("client_cpu_percent_of_4_cores", "percent"),
                ("error_percent", "percent"),
            ):
                if sample.get(name) is not None:
                    metrics[name] = {"value": sample[name], "unit": unit}
            record_samples.append({
                "trial": sample.get("trial", 1),
                "status": sample.get("status", "INCOMPLETE"),
                "primary_value": sample.get("primary_value"),
                "raw_path": raw_path,
                "valid_operations": sample.get("valid_operations"),
                "failed_operations": sample.get("failed_operations"),
                "elapsed_seconds": sample.get("elapsed_seconds"),
                "metrics": metrics,
                "reason": sample.get("reason", ""),
            })
        records.append({
            "case_id": case_id, "category": definition["category"], "tier": definition["tier"],
            "track": track, "variant": variant, "runtime": runtime, "status": status,
            "primary_metric": definition["primary_metric"],
            "unit": primary_unit,
            "direction": definition["direction"], "samples": record_samples,
            "summary": summary,
            "evidence_path": str(pathlib.Path("raw") / case_id / track / variant / runtime),
        })

    groups = {}
    for record in records:
        groups.setdefault((record["case_id"], record["track"], record["variant"]), []).append(record)
    for group in groups.values():
        passing = [r for r in group if r["status"] == "PASS"]
        higher = passing[0]["direction"] == "higher" if passing else True
        passing.sort(key=lambda r: (
            -r["summary"]["median"] if higher else r["summary"]["median"],
            r["runtime"],
        ))
        leader = passing[0]["summary"]["median"] if passing else None
        for index, record in enumerate(passing):
            record["summary"]["rank"] = index + 1
            record["summary"]["comparison"] = "leader" if index == 0 else "inconclusive"
            if leader not in (None, 0):
                val = record["summary"]["median"]
                record["summary"]["gap_to_leader_pct"] = (
                    (leader - val) / leader * 100 if higher else (val - leader) / leader * 100
                )
            for metric_name in ("p50_ms", "p95_ms", "p99_ms", "server_sampled_peak_rss_mib",
                                "server_cpu_seconds_measurement"):
                vals = [
                    s["metrics"][metric_name]["value"]
                    for s in record["samples"]
                    if metric_name in s["metrics"]
                ]
                if vals:
                    unit = record["samples"][0]["metrics"][metric_name]["unit"]
                    record["summary"].setdefault("metrics", {})[metric_name] = {
                        "value": statistics.median(vals), "unit": unit,
                    }

    output = {
        "schema_version": "1.0",
        "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256,
        "manifest_sha256": hashlib.sha256(MANIFEST_PATH.read_bytes()).hexdigest(),
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {
            "expected_trials_per_record": args.expected_trials,
            "schedule_path": "schedule.json",
            "analysis": "median and 10000-resample bootstrap CI; observed rank only; comparative inference is inconclusive with five trials",
        },
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(output, indent=2) + "\n")
    fields = [
        "case_id", "category", "tier", "track", "variant", "runtime", "status",
        "primary_metric", "unit", "direction", "median", "ci95_low", "ci95_high",
        "rank", "valid_trials", "gap_to_leader_pct", "p50_ms", "p95_ms", "p99_ms",
        "server_cpu_seconds_measurement", "server_sampled_peak_rss_mib", "error_percent",
        "evidence_path",
    ]
    with (run_dir / "results.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=fields)
        writer.writeheader()
        for record in records:
            summary = record["summary"]
            secondary = summary.get("metrics", {})
            row = {key: record.get(key) for key in (
                "case_id", "category", "tier", "track", "variant", "runtime",
                "status", "primary_metric", "unit", "direction", "evidence_path",
            )}
            row.update({key: summary.get(key) for key in (
                "median", "ci95_low", "ci95_high", "rank", "valid_trials",
                "gap_to_leader_pct",
            )})
            for name in ("p50_ms", "p95_ms", "p99_ms",
                         "server_cpu_seconds_measurement", "server_sampled_peak_rss_mib"):
                row[name] = secondary.get(name, {}).get("value")
            row["error_percent"] = statistics.median(
                s["metrics"]["error_percent"]["value"] for s in record["samples"]
                if "error_percent" in s["metrics"]
            ) if any("error_percent" in s["metrics"] for s in record["samples"]) else None
            writer.writerow(row)
    with (run_dir / "rankings.md").open("w") as f:
        f.write(f"# {run_dir.name} — HTTP Quick observed rankings\n\n")
        f.write(f"Lock SHA-256: `{args.lock_sha256}`. Five trials per complete record.\n\n")
        for group_key in sorted(groups):
            case_id, track, variant = group_key
            f.write(f"## {case_id} / {track} / {variant}\n\n")
            f.write("| Observed rank | Runtime | Median | 95% CI | Gap to leader | Status |\n")
            f.write("|---:|---|---:|---:|---:|---|\n")
            group = sorted(groups[group_key], key=lambda x: x["summary"]["rank"] or 99)
            for record in group:
                s = record["summary"]
                if s["median"] is None:
                    f.write(f"| — | {record['runtime']} | — | — | — | {record['status']} |\n")
                else:
                    f.write(
                        f"| {s['rank']} | {record['runtime']} | {s['median']:.3f} "
                        f"{record['unit']} | {s['ci95_low']:.3f}–{s['ci95_high']:.3f} "
                        f"| {s['gap_to_leader_pct']:.2f}% | {record['status']} |\n"
                    )
            f.write("\n")
    print(json.dumps({
        "run_id": output["run_id"], "records": len(records),
        "results": str(run_dir / "results.json"),
        "csv": str(run_dir / "results.csv"),
        "rankings": str(run_dir / "rankings.md"),
    }, sort_keys=True))


if __name__ == "__main__":
    main()
