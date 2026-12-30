#!/usr/bin/env python3
import csv
import hashlib
import json
import math
import pathlib
import random
import re
import statistics
from typing import Any

_HERE = pathlib.Path(__file__).resolve().parent
ROOT = _HERE if (_HERE / "benchmark-manifest.json").exists() else _HERE.parent
MANIFEST_PATH = ROOT / "benchmark-manifest.json"
SCHEMA_PATH = ROOT / "results.schema.json"
RUNTIMES = ("enojs", "node", "bun", "deno")
VALID_STATUSES = {
    "PASS",
    "UNSUPPORTED",
    "FAILED_CORRECTNESS",
    "FAILED_RUNTIME",
    "FAILED_HARNESS",
    "SKIPPED_ENVIRONMENT",
    "NOT_APPLICABLE",
    "INCOMPLETE",
}
VALID_COMPARISONS = {
    "leader",
    "confirmed_tie",
    "clear_difference",
    "inconclusive",
    "not_ranked",
}
SECRET_ENV_RE = re.compile(
    r"(TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|AUTH|COOKIE|CREDENTIAL|PRIVATE_KEY)",
    re.IGNORECASE,
)


def redact_secrets(text: str) -> str:
    if not text:
        return text
    return re.sub(
        r"((?:TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|AUTHORIZATION|BEARER)[=:\s]+)([^\s\"']+)",
        r"\1<REDACTED>",
        text,
        flags=re.IGNORECASE,
    )


def redact_env(env: dict[str, str]) -> dict[str, str]:
    out: dict[str, str] = {}
    for k, v in env.items():
        out[k] = "<REDACTED>" if SECRET_ENV_RE.search(k) else redact_secrets(str(v))
    return out


def percentile(values: list[float], p: float) -> float:
    ordered = sorted(values)
    idx = max(0, min(len(ordered) - 1, math.ceil(p * len(ordered)) - 1))
    return float(ordered[idx])


def bootstrap_median_ci(values: list[float], seed: int, resamples: int = 10000) -> tuple[float, float]:
    rng = random.Random(seed)
    n = len(values)
    if n == 1:
        return float(values[0]), float(values[0])
    draws = sorted(float(statistics.median(rng.choices(values, k=n))) for _ in range(resamples))
    lo_idx = max(0, int(0.025 * resamples) - 1)
    hi_idx = min(resamples - 1, int(0.975 * resamples) - 1)
    return draws[lo_idx], draws[hi_idx]


def absolute_tie_threshold(unit: str, primary_metric: str) -> float | None:
    text = f"{primary_metric} {unit}".lower()
    if "slope" in text and "mib/min" in text:
        return 1.0
    if "rss" in text and "mib" in text:
        return 1.0
    if "rtt" in text or "latency" in text or text.strip().endswith("ms"):
        return 0.1
    if "pass percentage" in text:
        return 0.5
    return None


def compare_paired_trials(
    leader_samples: list[dict[str, Any]],
    other_samples: list[dict[str, Any]],
    direction: str,
    unit: str,
    primary_metric: str,
    seed: int,
    rel_margin: float = 0.03,
    resamples: int = 10000,
) -> dict[str, Any]:
    by_trial_a = {
        int(s["trial"]): float(s["primary_value"])
        for s in leader_samples
        if s.get("status") == "PASS" and isinstance(s.get("primary_value"), (int, float))
    }
    by_trial_b = {
        int(s["trial"]): float(s["primary_value"])
        for s in other_samples
        if s.get("status") == "PASS" and isinstance(s.get("primary_value"), (int, float))
    }
    common = sorted(set(by_trial_a) & set(by_trial_b))
    if len(common) < 2:
        return {
            "comparison": "inconclusive",
            "method": "insufficient_paired_trials",
            "paired_trials": len(common),
            "ci95_low": None,
            "ci95_high": None,
        }

    vals_a = [by_trial_a[t] for t in common]
    vals_b = [by_trial_b[t] for t in common]
    abs_tol = absolute_tie_threshold(unit, primary_metric)
    strictly_positive = all(x > 0 for x in vals_a) and all(y > 0 for y in vals_b)
    rng = random.Random(seed)
    n = len(common)

    if strictly_positive:
        paired_logs = [
            math.log(a / b) if direction == "higher" else math.log(b / a)
            for a, b in zip(vals_a, vals_b)
        ]
        draws = sorted(float(statistics.median(rng.choices(paired_logs, k=n))) for _ in range(resamples))
        ci_lo = draws[max(0, int(0.025 * resamples) - 1)]
        ci_hi = draws[min(resamples - 1, int(0.975 * resamples) - 1)]
        log_margin = math.log(1.0 + rel_margin)
        within_rel = ci_lo >= -log_margin and ci_hi <= log_margin
        clear_worse = ci_lo > log_margin
        within_abs = False
        if abs_tol is not None:
            paired_diffs = [
                (a - b) if direction == "higher" else (b - a)
                for a, b in zip(vals_a, vals_b)
            ]
            rng_abs = random.Random(seed ^ 0xA85)
            abs_draws = sorted(
                float(statistics.median(rng_abs.choices(paired_diffs, k=n))) for _ in range(resamples)
            )
            abs_lo = abs_draws[max(0, int(0.025 * resamples) - 1)]
            abs_hi = abs_draws[min(resamples - 1, int(0.975 * resamples) - 1)]
            within_abs = abs_lo >= -abs_tol and abs_hi <= abs_tol
            clear_worse = clear_worse and (abs_lo > abs_tol)
        if within_rel or within_abs:
            comp = "confirmed_tie"
        elif clear_worse:
            comp = "clear_difference"
        else:
            comp = "inconclusive"
        return {
            "comparison": comp,
            "method": "paired_bootstrap_log_ratio",
            "paired_trials": n,
            "ci95_low": ci_lo,
            "ci95_high": ci_hi,
            "log_margin": log_margin,
            "abs_margin": abs_tol,
        }

    paired_diffs = [
        (a - b) if direction == "higher" else (b - a)
        for a, b in zip(vals_a, vals_b)
    ]
    draws = sorted(float(statistics.median(rng.choices(paired_diffs, k=n))) for _ in range(resamples))
    ci_lo = draws[max(0, int(0.025 * resamples) - 1)]
    ci_hi = draws[min(resamples - 1, int(0.975 * resamples) - 1)]
    tol = abs_tol if abs_tol is not None else 1e-9
    if ci_lo >= -tol and ci_hi <= tol:
        comp = "confirmed_tie"
    elif ci_lo > tol:
        comp = "clear_difference"
    else:
        comp = "inconclusive"
    return {
        "comparison": comp,
        "method": "paired_bootstrap_difference",
        "paired_trials": n,
        "ci95_low": ci_lo,
        "ci95_high": ci_hi,
        "abs_margin": tol,
    }


def summarize_group_records(
    records: list[dict[str, Any]],
    seed: int = 20261229,
    expected_trials: int | None = None,
    rel_margin: float = 0.03,
) -> None:
    """Mutates each record's summary in-place for one (case_id, track, variant) group."""
    if not records:
        return
    first = records[0]
    direction = first["direction"]
    track = first["track"]
    unit = first["unit"]
    primary_metric = first["primary_metric"]

    for rec in records:
        samples = sorted(rec.get("samples", []), key=lambda s: s.get("trial", 0))
        passing_vals = [
            float(s["primary_value"])
            for s in samples
            if s.get("status") == "PASS" and isinstance(s.get("primary_value"), (int, float))
        ]
        req_trials = expected_trials if expected_trials is not None else len(samples)
        if rec["status"] == "PASS" and passing_vals and len(passing_vals) >= max(1, req_trials):
            med = float(statistics.median(passing_vals))
            ci_lo, ci_hi = bootstrap_median_ci(
                passing_vals,
                seed + sum(map(ord, f"{rec['case_id']}:{rec['track']}:{rec['variant']}:{rec['runtime']}")),
            )
            q1 = percentile(passing_vals, 0.25)
            q3 = percentile(passing_vals, 0.75)
            mad = float(statistics.median(abs(x - med) for x in passing_vals))
            summary = rec.setdefault("summary", {})
            summary.update(
                {
                    "median": med,
                    "ci95_low": ci_lo,
                    "ci95_high": ci_hi,
                    "rank": None,
                    "valid_trials": len(passing_vals),
                    "comparison": "not_ranked",
                    "gap_to_leader_pct": None,
                    "absolute_gap": None,
                }
            )
            metrics = summary.setdefault("metrics", {})
            metrics.update(
                {
                    "min": {"value": float(min(passing_vals)), "unit": unit},
                    "max": {"value": float(max(passing_vals)), "unit": unit},
                    "iqr": {"value": float(q3 - q1), "unit": unit},
                    "mad": {"value": mad, "unit": unit},
                }
            )
        else:
            rec["summary"] = {
                "median": None,
                "ci95_low": None,
                "ci95_high": None,
                "rank": None,
                "valid_trials": len(passing_vals),
                "comparison": "not_ranked",
                "gap_to_leader_pct": None,
                "absolute_gap": None,
                "metrics": rec.get("summary", {}).get("metrics", {}),
            }

    if track == "conformance" or first["case_id"] == "R03":
        return

    passing = [
        r for r in records
        if r["status"] == "PASS" and r["summary"]["median"] is not None
    ]
    if not passing:
        return

    passing.sort(
        key=lambda r: (
            -r["summary"]["median"] if direction == "higher" else r["summary"]["median"],
            r["runtime"],
        )
    )
    overall_leader = passing[0]
    overall_med = float(overall_leader["summary"]["median"])

    # Non-overlapping equivalence groups with competition ranking (1, 1, 3, 4).
    idx = 0
    while idx < len(passing):
        group_leader = passing[idx]
        group_rank = idx + 1
        group_leader["summary"]["rank"] = group_rank
        if idx == 0:
            group_leader["summary"]["comparison"] = "leader"
        else:
            comp_vs_overall = compare_paired_trials(
                overall_leader["samples"],
                group_leader["samples"],
                direction,
                unit,
                primary_metric,
                seed + sum(map(ord, f"cmp:{group_leader['case_id']}:{group_leader['runtime']}")),
                rel_margin=rel_margin,
            )
            group_leader["summary"]["comparison"] = comp_vs_overall["comparison"]
        j = idx + 1
        while j < len(passing):
            cand = passing[j]
            comp_vs_group = compare_paired_trials(
                group_leader["samples"],
                cand["samples"],
                direction,
                unit,
                primary_metric,
                seed + sum(map(ord, f"grp:{group_rank}:{cand['case_id']}:{cand['runtime']}")),
                rel_margin=rel_margin,
            )
            if comp_vs_group["comparison"] == "confirmed_tie":
                cand["summary"]["rank"] = group_rank
                cand["summary"]["comparison"] = (
                    "confirmed_tie"
                    if idx == 0
                    else compare_paired_trials(
                        overall_leader["samples"],
                        cand["samples"],
                        direction,
                        unit,
                        primary_metric,
                        seed + sum(map(ord, f"cmp:{cand['case_id']}:{cand['runtime']}")),
                        rel_margin=rel_margin,
                    )["comparison"]
                )
                j += 1
            else:
                break
        idx = j

    for rec in passing:
        val = float(rec["summary"]["median"])
        if overall_med > 0 and val > 0:
            rec["summary"]["gap_to_leader_pct"] = (
                (overall_med - val) / overall_med * 100.0
                if direction == "higher"
                else (val - overall_med) / overall_med * 100.0
            )
            speed_factor = (val / overall_med) if direction == "higher" else (overall_med / val)
            rec["summary"].setdefault("metrics", {})["speed_factor"] = {
                "value": float(speed_factor),
                "unit": "x_of_leader",
            }
        else:
            rec["summary"]["gap_to_leader_pct"] = None
        rec["summary"]["absolute_gap"] = (
            float(overall_med - val) if direction == "higher" else float(val - overall_med)
        )


def deterministic_trial_schedule(
    blocks: list[tuple[str, str, str]],
    trials: int,
    seed: int,
    runtimes: tuple[str, ...] = RUNTIMES,
) -> list[dict[str, Any]]:
    rng = random.Random(seed)
    schedule: list[dict[str, Any]] = []
    for case_id, track, variant in blocks:
        for trial in range(1, trials + 1):
            order = list(runtimes)
            rng.shuffle(order)
            schedule.append(
                {
                    "case_id": case_id,
                    "track": track,
                    "variant": variant,
                    "trial": trial,
                    "runtime_order": order,
                }
            )
    return schedule


def validate_results_against_schema(
    obj: dict[str, Any],
    run_dir: pathlib.Path | None = None,
    require_raw_paths: bool = True,
) -> list[str]:
    errors: list[str] = []
    required_top = (
        "schema_version",
        "run_id",
        "lock_sha256",
        "manifest_sha256",
        "environment_path",
        "capabilities_path",
        "measurement_config",
        "records",
    )
    for k in required_top:
        if k not in obj:
            errors.append(f"missing top-level key: {k}")
    if obj.get("schema_version") != "1.0":
        errors.append(f"schema_version must be '1.0', got {obj.get('schema_version')!r}")
    for sha_k in ("lock_sha256", "manifest_sha256"):
        val = obj.get(sha_k, "")
        if not isinstance(val, str) or not re.fullmatch(r"[0-9a-f]{64}", val):
            errors.append(f"{sha_k} invalid sha256: {val!r}")
    if not isinstance(obj.get("run_id"), str) or not obj["run_id"]:
        errors.append("run_id must be a non-empty string")
    if not isinstance(obj.get("measurement_config"), dict):
        errors.append("measurement_config must be an object")
    records = obj.get("records")
    if not isinstance(records, list):
        errors.append("records must be an array")
        return errors

    seen_keys: set[tuple[str, str, str, str]] = set()
    grouped: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
    for i, rec in enumerate(records):
        if not isinstance(rec, dict):
            errors.append(f"record[{i}] must be an object")
            continue
        for req in (
            "case_id", "category", "tier", "track", "variant", "runtime",
            "status", "primary_metric", "unit", "direction", "samples",
            "summary", "evidence_path",
        ):
            if req not in rec:
                errors.append(f"record[{i}] missing {req}")
        cid = rec.get("case_id", "")
        if not isinstance(cid, str) or not re.fullmatch(r"[A-Z]+[0-9]{2}", cid):
            errors.append(f"record[{i}] invalid case_id {cid!r}")
        if rec.get("tier") not in ("quick", "full"):
            errors.append(f"record[{i}] invalid tier {rec.get('tier')!r}")
        if rec.get("track") not in ("native", "portable", "workflow", "conformance"):
            errors.append(f"record[{i}] invalid track {rec.get('track')!r}")
        if rec.get("runtime") not in RUNTIMES:
            errors.append(f"record[{i}] invalid runtime {rec.get('runtime')!r}")
        if rec.get("status") not in VALID_STATUSES:
            errors.append(f"record[{i}] invalid status {rec.get('status')!r}")
        if rec.get("direction") not in ("higher", "lower"):
            errors.append(f"record[{i}] invalid direction {rec.get('direction')!r}")
        key = (str(cid), str(rec.get("track")), str(rec.get("variant")), str(rec.get("runtime")))
        if key in seen_keys:
            errors.append(f"duplicate record key: {key}")
        seen_keys.add(key)
        grouped.setdefault((key[0], key[1], key[2]), []).append(rec)

        summary = rec.get("summary")
        if not isinstance(summary, dict):
            errors.append(f"record[{i}] summary must be an object")
            continue
        for req in ("median", "ci95_low", "ci95_high", "rank", "valid_trials", "comparison", "gap_to_leader_pct"):
            if req not in summary:
                errors.append(f"record[{i}].summary missing {req}")
        if summary.get("comparison") not in VALID_COMPARISONS:
            errors.append(f"record[{i}].summary invalid comparison {summary.get('comparison')!r}")
        rank = summary.get("rank")
        if rank is not None and (isinstance(rank, bool) or not isinstance(rank, int) or not (1 <= rank <= 4)):
            errors.append(f"record[{i}].summary invalid rank {rank!r}")
        if rec.get("status") != "PASS":
            if rank is not None or summary.get("median") is not None:
                errors.append(f"record[{i}] non-PASS must have rank=null and median=null")
        if (rec.get("track") == "conformance" or cid == "R03") and rank is not None:
            errors.append(f"record[{i}] conformance/R03 row must have rank=null")

        samples = rec.get("samples", [])
        if not isinstance(samples, list):
            errors.append(f"record[{i}].samples must be an array")
            continue
        pass_vals: list[float] = []
        for j, smp in enumerate(samples):
            for req in ("trial", "status", "primary_value", "raw_path"):
                if req not in smp:
                    errors.append(f"record[{i}].samples[{j}] missing {req}")
            if smp.get("status") not in VALID_STATUSES:
                errors.append(f"record[{i}].samples[{j}] invalid status {smp.get('status')!r}")
            if smp.get("status") == "PASS":
                if not isinstance(smp.get("primary_value"), (int, float)):
                    errors.append(f"record[{i}].samples[{j}] PASS sample lacks numeric primary_value")
                else:
                    pass_vals.append(float(smp["primary_value"]))
            if require_raw_paths and run_dir is not None and smp.get("raw_path"):
                if not (run_dir / smp["raw_path"]).exists():
                    errors.append(f"record[{i}].samples[{j}] missing raw_path: {smp['raw_path']}")
        if rec.get("status") == "PASS" and pass_vals and summary.get("median") is not None:
            recomputed = float(statistics.median(pass_vals))
            if abs(recomputed - float(summary["median"])) > 1e-6 * max(1.0, abs(recomputed)):
                errors.append(f"record[{i}] median mismatch: stored={summary['median']} recomputed={recomputed}")

    for gkey, grecs in grouped.items():
        if gkey[1] == "conformance" or gkey[0] == "R03":
            continue
        passing = [r for r in grecs if r.get("status") == "PASS" and r.get("summary", {}).get("median") is not None]
        if not passing:
            continue
        higher = passing[0].get("direction") == "higher"
        ordered = sorted(
            passing,
            key=lambda r: (-r["summary"]["median"] if higher else r["summary"]["median"], r["runtime"]),
        )
        for pos, rec in enumerate(ordered):
            r_val = rec["summary"].get("rank")
            if r_val is None:
                errors.append(f"group {gkey} passing runtime {rec['runtime']} has rank=null")
            elif pos > 0:
                prev = ordered[pos - 1]
                if rec["summary"]["rank"] < prev["summary"]["rank"]:
                    errors.append(f"group {gkey} rank inversion at {rec['runtime']}")
    return errors


def write_results_csv(records: list[dict[str, Any]], csv_path: pathlib.Path) -> None:
    fields = [
        "case_id", "category", "tier", "track", "variant", "runtime", "status",
        "primary_metric", "unit", "direction", "median", "ci95_low", "ci95_high",
        "rank", "comparison", "valid_trials", "gap_to_leader_pct", "absolute_gap",
        "p50_ms", "p95_ms", "p99_ms", "server_cpu_seconds_measurement",
        "server_sampled_peak_rss_mib", "error_percent", "evidence_path", "reason",
    ]
    with csv_path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=fields)
        writer.writeheader()
        for rec in records:
            summary = rec["summary"]
            sec = summary.get("metrics", {})
            row = {
                k: rec.get(k)
                for k in (
                    "case_id", "category", "tier", "track", "variant", "runtime",
                    "status", "primary_metric", "unit", "direction", "evidence_path", "reason",
                )
            }
            row.update(
                {
                    k: summary.get(k)
                    for k in (
                        "median", "ci95_low", "ci95_high", "rank", "comparison",
                        "valid_trials", "gap_to_leader_pct", "absolute_gap",
                    )
                }
            )
            for m in (
                "p50_ms", "p95_ms", "p99_ms",
                "server_cpu_seconds_measurement", "server_sampled_peak_rss_mib",
            ):
                row[m] = sec.get(m, {}).get("value")
            err_vals = [
                s["metrics"]["error_percent"]["value"]
                for s in rec.get("samples", [])
                if "error_percent" in s.get("metrics", {})
            ]
            row["error_percent"] = float(statistics.median(err_vals)) if err_vals else None
            writer.writerow(row)


def build_coverage_summary(records: list[dict[str, Any]]) -> dict[str, dict[str, int]]:
    counts = {
        rt: {st: 0 for st in VALID_STATUSES}
        for rt in RUNTIMES
    }
    for rec in records:
        rt = rec.get("runtime")
        st = rec.get("status")
        if rt in counts and st in counts[rt]:
            counts[rt][st] += 1
    return counts


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()
