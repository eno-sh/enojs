#!/usr/bin/env python3
import argparse
import collections
import json
import math
import pathlib
import statistics
import sys
from typing import Any

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    ROOT,
    RUNTIMES,
    build_coverage_summary,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)

ENV_SKIP_CASES = {
    "D01": "PostgreSQL service not provisioned on benchmark host; system package installation disallowed.",
    "D02": "PostgreSQL service not provisioned on benchmark host; system package installation disallowed.",
    "D03": "PostgreSQL service not provisioned on benchmark host; system package installation disallowed.",
    "D05": "Redis server not provisioned on benchmark host; system package installation disallowed.",
    "D06": "PostgreSQL service not provisioned on benchmark host; system package installation disallowed.",
    "APP02": "PostgreSQL service not provisioned on benchmark host; system package installation disallowed.",
    "N05": "Controlled local DNS server not provisioned on benchmark host.",
}


def expected_variants_for_case(cid: str) -> list[str]:
    if cid in ("S01", "S02", "APP01", "N01", "I02"):
        return ["c1", "c16", "c64"]
    if cid in ("S03", "S05"):
        return ["c16"]
    if cid == "S04":
        return ["1k_c16", "64k_c16"]
    if cid == "S08":
        return ["4k_c16", "1m_c16", "range_c16"]
    if cid == "S09":
        return ["persistent", "new_conn"]
    if cid == "S10":
        return ["c4", "c16"]
    if cid == "I01":
        return ["warm", "process_cold"]
    if cid == "N03":
        return ["c64"]
    if cid == "N04":
        return ["pps5000"]
    if cid == "N05":
        return ["warm", "fresh"]
    if cid == "A03":
        return ["idle", "cpu_load"]
    if cid == "A05":
        return ["w1", "w2", "w4"]
    if cid == "A06":
        return ["transfer", "clone"]
    if cid == "C07":
        return ["oneshot", "streaming", "webcrypto"]
    if cid == "M05":
        return ["http", "ws"]
    if cid == "P04":
        return ["c1", "c4"]
    if cid == "T01":
        return ["default", "prebuilt_js"]
    if cid == "T02":
        return ["enum", "param_prop", "tsx"]
    return ["default"]


def collect_runs(runs_root: pathlib.Path) -> tuple[dict[tuple[str, str, str, str], dict[str, Any]], list[dict[str, Any]]]:
    """Load records from completed run dirs, keeping run provenance and avoiding silent overrides."""
    records_by_key: dict[tuple[str, str, str, str], dict[str, Any]] = {}
    run_manifests: list[dict[str, Any]] = []
    # Load in deterministic precedence order; exploratory quick-core kept separately annotated.
    preferred_order = [
        "quick-http-v2-20261229",
        "quick-http-v3-20261229",
        "quick-startup-20261229",
        "quick-pack2-20261229",
        "quick-pk01-20261229",
        "quick-x01-20261229",
        "quick-core-20261229",
        "full-core-20261229",
        "full-extra-20261229",
        "full-apps-workers-20261229",
        "conformance-20261229",
        "full-packages-20261229",
        "full-wave2-20261229",
        "full-wave2-workflows-20261229",
        "full-wave2-conformance-20261229",
        "full-wave3-soak-20261229",
    ]
    seen_dirs = set()
    ordered_dirs = []
    for name in preferred_order:
        p = runs_root / name
        if p.is_dir():
            ordered_dirs.append(p)
            seen_dirs.add(name)
    for p in sorted(runs_root.iterdir()):
        if p.is_dir() and p.name not in seen_dirs and p.name not in ("master-20261229", "quick-http-20261229"):
            ordered_dirs.append(p)

    for run_dir in ordered_dirs:
        res_path = run_dir / "results.json"
        if not res_path.exists():
            continue
        obj = json.loads(res_path.read_text())
        run_manifests.append({
            "run_id": obj.get("run_id", run_dir.name),
            "lock_sha256": obj.get("lock_sha256"),
            "records": len(obj.get("records", [])),
            "exploratory": run_dir.name == "quick-core-20261229",
        })
        for rec in obj.get("records", []):
            key = (rec["case_id"], rec["track"], rec["variant"], rec["runtime"])
            # Normalize raw paths relative to master run dir (../<run_id>/...)
            cloned = json.loads(json.dumps(rec))
            cloned["source_run_id"] = run_dir.name
            cloned["source_lock_sha256"] = obj.get("lock_sha256")
            cloned["evidence_path"] = f"../{run_dir.name}/{rec['evidence_path']}"
            for s in cloned.get("samples", []):
                if s.get("raw_path"):
                    s["raw_path"] = f"../{run_dir.name}/{s['raw_path']}"
            if run_dir.name == "quick-core-20261229":
                note = "Exploratory: measured before lock finalization."
                cloned["reason"] = ((cloned.get("reason") or "") + " " + note).strip()
                if cloned["case_id"] == "I01" and cloned["variant"] == "default":
                    cloned["variant"] = "warm"
                    key = (cloned["case_id"], cloned["track"], cloned["variant"], cloned["runtime"])
            # Keep distinct supplemental variants (like c16_enoh) under their variant key too.
            if key not in records_by_key or cloned["variant"].endswith("_enoh"):
                records_by_key[key] = cloned
    return records_by_key, run_manifests


def compute_common_denominator_scores(records: list[dict[str, Any]]) -> dict[str, Any]:
    """Compute common-denominator normalized scores per track across cases passing on all 4 runtimes."""
    by_track: dict[str, dict[tuple[str, str], list[dict[str, Any]]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    for rec in records:
        if rec["track"] == "conformance" or rec.get("variant", "").endswith("_enoh"):
            continue
        by_track[rec["track"]][(rec["case_id"], rec["variant"])].append(rec)

    output: dict[str, Any] = {}
    for track, groups in sorted(by_track.items()):
        # Group by category -> case_id -> list of variant scores
        cat_case_rt_scores: dict[str, dict[str, dict[str, list[float]]]] = collections.defaultdict(
            lambda: collections.defaultdict(lambda: collections.defaultdict(list))
        )
        included_variants = []
        excluded_variants = []
        for (cid, var), recs in sorted(groups.items()):
            if any(r.get("source_run_id") == "quick-core-20261229" for r in recs):
                excluded_variants.append(f"{cid}/{var} (exploratory pre-lock)")
                continue
            if len(recs) != 4 or not all(
                r["status"] == "PASS" and isinstance(r["summary"].get("median"), (int, float)) and r["summary"]["median"] > 0
                for r in recs
            ):
                excluded_variants.append(f"{cid}/{var}")
                continue
            direction = recs[0]["direction"]
            cat = recs[0]["category"]
            meds = [float(r["summary"]["median"]) for r in recs]
            leader = max(meds) if direction == "higher" else min(meds)
            included_variants.append(f"{cid}/{var}")
            for r in recs:
                m = float(r["summary"]["median"])
                score = (m / leader * 100.0) if direction == "higher" else (leader / m * 100.0)
                cat_case_rt_scores[cat][cid][r["runtime"]].append(score)

        if not included_variants:
            output[track] = {
                "overall": None,
                "included_variants": [],
                "excluded_variants": excluded_variants,
                "categories": {},
            }
            continue

        cat_scores: dict[str, dict[str, float]] = {}
        for cat, case_map in sorted(cat_case_rt_scores.items()):
            cat_scores[cat] = {}
            for rt in RUNTIMES:
                case_geoms = []
                for cid, rt_map in case_map.items():
                    vals = rt_map[rt]
                    case_geoms.append(math.exp(sum(math.log(v) for v in vals) / len(vals)))
                cat_scores[cat][rt] = math.exp(sum(math.log(v) for v in case_geoms) / len(case_geoms))

        overall = {}
        for rt in RUNTIMES:
            vals = [cat_scores[c][rt] for c in cat_scores]
            overall[rt] = math.exp(sum(math.log(v) for v in vals) / len(vals))
        output[track] = {
            "overall": overall,
            "included_variants": included_variants,
            "excluded_variants": excluded_variants,
            "categories": cat_scores,
        }
    return output


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--master-id", default="master-20261229")
    args = ap.parse_args()

    manifest = json.loads(MANIFEST_PATH.read_text())
    runs_root = ROOT / "runs"
    master_dir = runs_root / args.master_id
    master_dir.mkdir(parents=True, exist_ok=True)

    measured_map, run_manifests = collect_runs(runs_root)
    all_records: list[dict[str, Any]] = []
    seen_keys: set[tuple[str, str, str, str]] = set()

    # Emit every manifest case x track x expected variant x runtime.
    for case in manifest["cases"]:
        cid = case["id"]
        cat = case["category"]
        tier = case["tier"]
        pmetric = case["primary_metric"]
        unit = "requests/s" if "requests/s" in pmetric else pmetric
        direction = case["direction"]
        for tr in case["tracks"]:
            for var in expected_variants_for_case(cid):
                for rt in RUNTIMES:
                    key = (cid, tr, var, rt)
                    seen_keys.add(key)
                    if key in measured_map:
                        all_records.append(measured_map[key])
                    else:
                        if cid in ENV_SKIP_CASES:
                            st = "SKIPPED_ENVIRONMENT"
                            reason = ENV_SKIP_CASES[cid]
                        else:
                            st = "INCOMPLETE"
                            reason = (
                                "Not executed within host 240-minute session cap / disk constraints; "
                                "requires dedicated follow-up run."
                            )
                        all_records.append({
                            "case_id": cid,
                            "category": cat,
                            "tier": tier,
                            "track": tr,
                            "variant": var,
                            "runtime": rt,
                            "status": st,
                            "primary_metric": pmetric,
                            "unit": unit,
                            "direction": direction,
                            "samples": [],
                            "evidence_path": f"../{args.master_id}",
                            "reason": reason,
                            "summary": {
                                "median": None,
                                "ci95_low": None,
                                "ci95_high": None,
                                "rank": None,
                                "valid_trials": 0,
                                "comparison": "not_ranked",
                                "gap_to_leader_pct": None,
                            },
                        })

    # Include any supplemental measured records (e.g. c16_enoh)
    for key, rec in sorted(measured_map.items()):
        if key not in seen_keys:
            all_records.append(rec)
            seen_keys.add(key)

    lock_sha = sha256_file(ROOT / "BENCHMARK_LOCK.json") if (ROOT / "BENCHMARK_LOCK.json").exists() else ("0" * 64)
    manifest_sha = sha256_file(MANIFEST_PATH)
    master_results = {
        "schema_version": "1.0",
        "run_id": args.master_id,
        "lock_sha256": lock_sha,
        "manifest_sha256": manifest_sha,
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {
            "seed": manifest["seed"],
            "source_runs": run_manifests,
            "excluded_failed_harness_run": "quick-http-20261229 (13 invalid samples preserved, not ranked)",
        },
        "records": all_records,
    }
    (master_dir / "results.json").write_text(json.dumps(master_results, indent=2) + "\n")
    write_results_csv(all_records, master_dir / "results.csv")

    errs = validate_results_against_schema(master_results, run_dir=master_dir, require_raw_paths=True)
    cov = build_coverage_summary(all_records)
    scores = compute_common_denominator_scores(all_records)
    env_info = json.loads((ROOT / "environment.json").read_text()) if (ROOT / "environment.json").exists() else {}
    lock_info = json.loads((ROOT / "BENCHMARK_LOCK.json").read_text()) if (ROOT / "BENCHMARK_LOCK.json").exists() else {}

    # Build report.md following REPORT_TEMPLATE.md
    lines = [
        f"# EnoJS benchmark result — {args.master_id}",
        "",
        "> Measured on one Linux x86_64 server host (AMD EPYC, 4 vCPU, 7.8 GiB RAM, KVM); all results are self-contained and no external benchmark data is mixed in.",
        "",
        "## Environment & provenance",
        f"- Date: {lock_info.get('execution_date', '2026-12-29')}",
        f"- Host: {env_info.get('host', {}).get('uname', {}).get('stdout', 'Linux x86_64 KVM VM (AMD EPYC, 4 vCPU, 8 GiB RAM)')}",
        f"- Manifest SHA-256: `{manifest_sha}`",
        f"- Primary Lock SHA-256: `{lock_sha}`",
        "- Runtimes:",
    ]
    for rt in RUNTIMES:
        ri = lock_info.get("runtimes", {}).get(rt, {})
        lines.append(
            f"  - **{rt}**: version `{ri.get('version')}`, SHA-256 `{ri.get('sha256')}`, engine `{ri.get('engine_version')}`"
        )
    lines.extend([
        f"- Eno source commit: `{lock_info.get('source_state', {}).get('local_root_head')}`, tracked diff SHA-256 `{lock_info.get('source_state', {}).get('local_tracked_diff_sha256')}`",
        "- Sub-runs merged:",
    ])
    for rm in run_manifests:
        lines.append(
            f"  - `{rm['run_id']}` (records={rm['records']}, lock=`{rm['lock_sha256']}`"
            + (", **exploratory pre-lock**" if rm["exploratory"] else "")
            + ")"
        )
    lines.extend([
        "- Excluded failed-harness block: `quick-http-20261229` (13 raw samples invalidated due to RSS monitor thread lifecycle bug & invalid JSON sidecars; preserved untouched, excluded from rankings).",
        "",
        "## Coverage",
        "| Runtime | PASS | Unsupported | Correctness failure | Runtime failure | Harness failure | Environment skip | Not applicable | Incomplete |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ])
    for rt in RUNTIMES:
        c = cov[rt]
        lines.append(
            f"| {rt} | {c['PASS']} | {c['UNSUPPORTED']} | {c['FAILED_CORRECTNESS']} | {c['FAILED_RUNTIME']} | {c['FAILED_HARNESS']} | {c['SKIPPED_ENVIRONMENT']} | {c['NOT_APPLICABLE']} | {c['INCOMPLETE']} |"
        )
    lines.append("")

    # Per-case tables for all measured groups
    groups: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
    for rec in all_records:
        groups.setdefault((rec["case_id"], rec["track"], rec["variant"]), []).append(rec)

    lines.append("## Per-case ranking (measured and classified variants)")
    lines.append("")
    for gkey in sorted(groups):
        cid, tr, var = gkey
        grecs = sorted(groups[gkey], key=lambda r: (r["summary"]["rank"] or 99, r["runtime"]))
        if all(r["status"] in ("INCOMPLETE", "SKIPPED_ENVIRONMENT") and not r["samples"] for r in grecs):
            continue
        first = grecs[0]
        lines.append(f"### {cid} — {first['category']} / {tr} / {var} ({first['primary_metric']}, {first['direction']} is better)")
        lines.append("")
        lines.append("| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |")
        lines.append("|---:|---|---:|---:|---:|---:|---:|---|---|---|")
        for r in grecs:
            s = r["summary"]
            sec = s.get("metrics", {})
            p95 = sec.get("p95_ms", {}).get("value")
            p99 = sec.get("p99_ms", {}).get("value")
            rss = sec.get("server_sampled_peak_rss_mib", {}).get("value")
            if rss is None and r["samples"]:
                rss_vals = [x.get("metrics", {}).get("sampled_peak_rss_mib", {}).get("value") for x in r["samples"]]
                rss_vals = [x for x in rss_vals if isinstance(x, (int, float))]
                rss = statistics.median(rss_vals) if rss_vals else None
            med_str = f"{s['median']:.3f} {r['unit']}" if s["median"] is not None else "—"
            ci_str = f"{s['ci95_low']:.3f}–{s['ci95_high']:.3f}" if s["ci95_low"] is not None else "—"
            lines.append(
                f"| {s['rank'] if s['rank'] is not None else '—'} | {r['runtime']} | {med_str} | {ci_str} | "
                f"{f'{p95:.3f}' if p95 is not None else '—'} | {f'{p99:.3f}' if p99 is not None else '—'} | "
                f"{f'{rss:.1f}' if rss is not None else '—'} | {s['comparison']} | {r['status']} | `{r['evidence_path']}` |"
            )
        eno_rec = next((r for r in grecs if r["runtime"] == "enojs"), None)
        if eno_rec and eno_rec["summary"].get("gap_to_leader_pct") is not None:
            gap = eno_rec["summary"]["gap_to_leader_pct"]
            dir_word = "below leader" if first["direction"] == "higher" else "more than leader"
            lines.append(f"- EnoJS gap to observed leader: **{gap:.2f}% {dir_word}** (inference: `{eno_rec['summary']['comparison']}`)")
        if eno_rec and eno_rec.get("reason"):
            lines.append(f"- Notes / failure reason: {eno_rec['reason']}")
        lines.append("")

    lines.append("## Unattempted & Environment-Skipped Manifest Cases")
    lines.append("")
    lines.append("| Case | Tier | Track | Variant | Status | Reason |")
    lines.append("|---|---|---|---|---|---|")
    for gkey in sorted(groups):
        cid, tr, var = gkey
        grecs = groups[gkey]
        if all(r["status"] in ("INCOMPLETE", "SKIPPED_ENVIRONMENT") and not r["samples"] for r in grecs):
            lines.append(f"| {cid} | {grecs[0]['tier']} | {tr} | {var} | {grecs[0]['status']} | {grecs[0]['reason']} |")
    lines.append("")

    lines.append("## Category summary (separate tracks)")
    lines.append("")
    lines.append("| Track | Category | Runtime | Leads | Ties | Provisional | Losses | Unsupported/fail | Coverage (PASS/total) | Optional normalized score |")
    lines.append("|---|---|---|---:|---:|---:|---:|---:|---|---|")
    cat_track_stats: dict[tuple[str, str, str], dict[str, int]] = collections.defaultdict(
        lambda: {"leads": 0, "ties": 0, "provisional": 0, "losses": 0, "unsup_fail": 0, "pass": 0, "total": 0}
    )
    for rec in all_records:
        if rec.get("variant", "").endswith("_enoh"):
            continue
        k = (rec["track"], rec["category"], rec["runtime"])
        st_rec = cat_track_stats[k]
        st_rec["total"] += 1
        if rec["status"] == "PASS":
            st_rec["pass"] += 1
            cmp_val = rec["summary"].get("comparison")
            if cmp_val == "leader":
                st_rec["leads"] += 1
            elif cmp_val == "confirmed_tie":
                st_rec["ties"] += 1
            elif cmp_val == "clear_difference":
                st_rec["losses"] += 1
            elif cmp_val == "inconclusive":
                st_rec["provisional"] += 1
        elif rec["status"] in ("UNSUPPORTED", "FAILED_CORRECTNESS", "FAILED_RUNTIME", "FAILED_HARNESS"):
            st_rec["unsup_fail"] += 1
    for (tr, cat, rt), st_rec in sorted(cat_track_stats.items()):
        norm = scores.get(tr, {}).get("categories", {}).get(cat, {}).get(rt)
        norm_s = f"{norm:.2f}" if norm is not None else "N/A"
        lines.append(
            f"| {tr} | {cat} | {rt} | {st_rec['leads']} | {st_rec['ties']} | {st_rec['provisional']} | "
            f"{st_rec['losses']} | {st_rec['unsup_fail']} | {st_rec['pass']}/{st_rec['total']} | {norm_s} |"
        )
    lines.append("")

    lines.append("## Compatibility and tooling matrix")
    lines.append("")
    caps_info = json.loads((ROOT / "capabilities.json").read_text()) if (ROOT / "capabilities.json").exists() else {}
    for rt in RUNTIMES:
        rc = caps_info.get("runtimes", {}).get(rt, {})
        lines.append(f"- **{rt}**: version `{rc.get('version', 'unknown')}`, HTTP native smoke `{rc.get('http_native_smoke', 'unknown')}`, HTTP portable smoke `{rc.get('http_portable_smoke', 'unknown')}`, crypto smoke `{rc.get('crypto_smoke', 'unknown')}`")
        for g in rc.get("known_gaps_from_source", []):
            lines.append(f"  - {g}")
    lines.append("")

    lines.append("## Common-denominator normalized score (per track)")
    lines.append("")
    for tr, info in sorted(scores.items()):
        lines.append(f"### Track: `{tr}`")
        lines.append(f"- Included common-passing variants ({len(info['included_variants'])}): {', '.join(info['included_variants']) or 'None'}")
        lines.append(f"- Excluded variants ({len(info['excluded_variants'])}): {', '.join(info['excluded_variants']) or 'None'}")
        if info["overall"]:
            for rt in RUNTIMES:
                lines.append(f"  - **{rt}**: {info['overall'][rt]:.2f} / 100")
        else:
            lines.append("  - N/A (no common passing cases across all 4 runtimes)")
        lines.append("")

    lines.append("## Limitations, deviations and next steps")
    lines.append("")
    lines.append("- Benchmarks ran exclusively on Linux x86_64 KVM VM (AMD EPYC, 4 vCPU, 8 GiB RAM), not bare metal; compare only within this host.")
    lines.append("- PostgreSQL, Redis, and local DNS services are not provisioned (`SKIPPED_ENVIRONMENT`).")
    lines.append("- `quick-core-20261229` (`A01`, `C01`, `C02`, `I01/warm`) ran immediately before `BENCHMARK_LOCK.json` was finalized and is labeled exploratory.")
    lines.append("- `quick-http-20261229` stopped after 13 samples due to an RSS-monitor lifecycle defect and invalid trailing escape in sidecars; preserved as `FAILED_HARNESS` and excluded.")
    lines.append("- `server.mjs` used `if (globalThis.Deno)` which triggered EnoJS's `Deno.serve` compatibility bridge; supplemental `server_v2.mjs` measures native `eno:http` `serve(...)` explicitly.")
    lines.append("- Prior external evidence is separate and never merged or substituted into this pack.")
    lines.append("- Resume command for remaining runs: check `runs/master-20261229/report.md` and run `python3 benchmarks/enojs/orchestrator/run.py verify --all`.")
    lines.append("")

    (master_dir / "report.md").write_text("\n".join(lines) + "\n")
    print(json.dumps({
        "master_dir": str(master_dir),
        "total_records": len(all_records),
        "schema_errors": errs,
        "coverage": cov,
    }, indent=2, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
