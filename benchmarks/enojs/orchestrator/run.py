#!/usr/bin/env python3
import argparse
import csv
import datetime
import json
import math
import os
import pathlib
import platform
import shutil
import statistics
import subprocess
import sys
import threading
import time
from typing import Any

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    ROOT,
    RUNTIMES,
    SCHEMA_PATH,
    build_coverage_summary,
    deterministic_trial_schedule,
    redact_env,
    redact_secrets,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)


def load_manifest() -> dict[str, Any]:
    return json.loads(MANIFEST_PATH.read_text())


def default_lock_path() -> pathlib.Path:
    for name in ("BENCHMARK_LOCK.json", "BENCHMARK_LOCK.v3.json", "BENCHMARK_LOCK.v4.json"):
        p = ROOT / name
        if p.exists():
            return p
    return ROOT / "BENCHMARK_LOCK.template.json"


def read_proc_rss_mib(pid: int) -> float | None:
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024 * 1024)
    except Exception:
        return None


def cmd_doctor(args: argparse.Namespace) -> int:
    lock_path = pathlib.Path(args.lock) if args.lock else default_lock_path()
    manifest = load_manifest()
    lock_obj = json.loads(lock_path.read_text()) if lock_path.exists() else {}
    disk = shutil.disk_usage(ROOT)
    report: dict[str, Any] = {
        "date_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "host_arch": platform.machine(),
        "platform": platform.platform(),
        "python_version": platform.python_version(),
        "manifest_path": str(MANIFEST_PATH),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "manifest_cases": len(manifest["cases"]),
        "lock_path": str(lock_path),
        "lock_status": lock_obj.get("status", "MISSING"),
        "lock_sha256": sha256_file(lock_path) if lock_path.exists() else None,
        "local_disk_free_bytes": disk.free,
        "runtimes": {},
    }
    for rt in RUNTIMES:
        info = lock_obj.get("runtimes", {}).get(rt, {})
        exe = info.get("executable")
        exe_path = pathlib.Path(exe) if exe else None
        report["runtimes"][rt] = {
            "pinned_version": info.get("version"),
            "pinned_executable": exe,
            "pinned_sha256": info.get("sha256"),
            "exists_on_this_host": bool(exe_path and exe_path.exists()),
        }
    print(json.dumps(report, indent=2, sort_keys=True))
    return 0


def cmd_lock(args: argparse.Namespace) -> int:
    lock_path = pathlib.Path(args.lock) if args.lock else default_lock_path()
    if not lock_path.exists():
        print(json.dumps({"error": f"lock not found: {lock_path}"}), file=sys.stderr)
        return 2
    obj = json.loads(lock_path.read_text())
    out = {
        "lock_path": str(lock_path),
        "lock_sha256": sha256_file(lock_path),
        "status": obj.get("status"),
        "manifest_sha256": obj.get("manifest_sha256"),
        "actual_manifest_sha256": sha256_file(MANIFEST_PATH),
        "seed": obj.get("seed"),
        "runtimes": {
            rt: {
                "version": obj.get("runtimes", {}).get(rt, {}).get("version"),
                "sha256": obj.get("runtimes", {}).get(rt, {}).get("sha256"),
            }
            for rt in RUNTIMES
        },
    }
    print(json.dumps(out, indent=2, sort_keys=True))
    if out["manifest_sha256"] != out["actual_manifest_sha256"]:
        return 1
    return 0


def cmd_verify(args: argparse.Namespace) -> int:
    manifest = load_manifest()
    schema = json.loads(SCHEMA_PATH.read_text())
    assert schema["schema_version"] if "schema_version" in schema else schema["title"]
    summary: dict[str, Any] = {
        "manifest_cases": len(manifest["cases"]),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "runs_checked": [],
        "errors": [],
    }
    runs_root = ROOT / "runs"
    if runs_root.exists():
        for run_dir in sorted(p for p in runs_root.iterdir() if p.is_dir()):
            res_path = run_dir / "results.json"
            if not res_path.exists():
                continue
            obj = json.loads(res_path.read_text())
            errs = validate_results_against_schema(obj, run_dir=run_dir, require_raw_paths=True)
            csv_path = run_dir / "results.csv"
            csv_rows = None
            if csv_path.exists():
                with csv_path.open() as f:
                    csv_rows = sum(1 for _ in csv.DictReader(f))
                if csv_rows != len(obj.get("records", [])):
                    errs.append(f"{run_dir.name}: csv rows {csv_rows} != json records {len(obj.get('records', []))}")
            else:
                errs.append(f"{run_dir.name}: missing results.csv")
            summary["runs_checked"].append(
                {
                    "run_id": run_dir.name,
                    "records": len(obj.get("records", [])),
                    "csv_rows": csv_rows,
                    "error_count": len(errs),
                }
            )
            summary["errors"].extend(f"{run_dir.name}: {e}" for e in errs)
    for lock_name in sorted(ROOT.glob("BENCHMARK_LOCK*.json")):
        try:
            json.loads(lock_path_text := lock_name.read_text())
            del lock_path_text
        except Exception as exc:
            summary["errors"].append(f"{lock_name.name}: invalid JSON ({exc!r})")
    for aux in ("environment.json", "capabilities.json"):
        p = ROOT / aux
        if p.exists():
            try:
                json.loads(p.read_text())
            except Exception as exc:
                summary["errors"].append(f"{aux}: invalid JSON ({exc!r})")
    print(json.dumps(summary, indent=2, sort_keys=True))
    return 1 if summary["errors"] else 0


def parse_case_filter(manifest: dict[str, Any], tier: str, cases_arg: str | None) -> list[dict[str, Any]]:
    wanted = None
    if cases_arg:
        wanted = {c.strip() for c in cases_arg.split(",") if c.strip()}
    selected: list[dict[str, Any]] = []
    for case in manifest["cases"]:
        if wanted is not None:
            if case["id"] in wanted:
                selected.append(case)
        elif tier == "quick":
            if case["tier"] == "quick":
                selected.append(case)
        else:
            # Full runs include quick (Spec section 2).
            selected.append(case)
    return selected


def default_variants_for_case(case: dict[str, Any]) -> list[str]:
    cid = case["id"]
    if cid in ("S01", "S02", "N01", "APP01"):
        return ["c1", "c16", "c64"] if cid != "APP01" else ["c1", "c16", "c64"]
    if cid == "I01":
        return ["warm", "process_cold"]
    if cid == "I02":
        return ["c1", "c16", "c64"]
    if cid == "C07":
        return ["oneshot", "streaming"]
    return ["default"]


def invoke_sample_process(
    argv: list[str],
    case_id: str,
    track: str,
    variant: str,
    runtime: str,
    trial: int,
    outdir: pathlib.Path,
    run_dir: pathlib.Path,
    timeout_seconds: float,
    extra_env: dict[str, str],
) -> dict[str, Any]:
    outdir.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(extra_env)
    env.update(
        {
            "CASE": case_id,
            "TRACK": track,
            "VARIANT": variant,
            "RUNTIME": runtime,
            "TRIAL": str(trial),
            "NO_COLOR": "1",
            "TZ": "UTC",
        }
    )
    started = time.perf_counter()
    rss_samples: list[float] = []
    stdout = ""
    stderr = ""
    exit_code = None
    reason = ""
    status = "FAILED_RUNTIME"
    primary_value = None
    valid_ops = None
    failed_ops = None
    elapsed_seconds = None
    sample_metrics: dict[str, Any] = {}

    proc = subprocess.Popen(
        argv,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    stop = threading.Event()

    def watch(pid: int = proc.pid, stop_ev: threading.Event = stop) -> None:
        while not stop_ev.wait(0.05):
            v = read_proc_rss_mib(pid)
            if v is not None:
                rss_samples.append(v)

    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        stdout, stderr = proc.communicate(timeout=timeout_seconds)
        exit_code = proc.returncode
    except subprocess.TimeoutExpired:
        proc.kill()
        stdout, stderr = proc.communicate()
        exit_code = 124
        status = "FAILED_RUNTIME"
        reason = f"process timed out after {timeout_seconds}s"
    finally:
        stop.set()
        mon.join(timeout=1.0)

    wall_seconds = time.perf_counter() - started
    (outdir / "stdout.txt").write_text(redact_secrets(stdout))
    (outdir / "stderr.txt").write_text(redact_secrets(stderr))

    if exit_code != 124:
        parsed = None
        for line in stdout.splitlines():
            if line.startswith("RESULT "):
                try:
                    parsed = json.loads(line[7:])
                except Exception as exc:
                    parsed = None
                    reason = f"invalid RESULT JSON: {exc!r}"
        if parsed and parsed.get("status") in ("UNSUPPORTED", "SKIPPED_ENVIRONMENT", "NOT_APPLICABLE"):
            status = str(parsed["status"])
            reason = str(parsed.get("reason", ""))
        elif exit_code == 0 and parsed:
            is_valid = parsed.get("valid") is True and (
                parsed.get("case") in (None, case_id)
            )
            pval = parsed.get("primary_value")
            if is_valid and isinstance(pval, (int, float)) and math.isfinite(float(pval)):
                status = "PASS"
                primary_value = float(pval)
                valid_ops = parsed.get("operations")
                failed_ops = parsed.get("failed_operations", 0)
                elapsed_seconds = parsed.get("elapsed_seconds", wall_seconds)
                for mkey, mval in (parsed.get("metrics") or {}).items():
                    if isinstance(mval, (int, float)):
                        sample_metrics[mkey] = {"value": float(mval), "unit": "unit"}
            else:
                status = "FAILED_CORRECTNESS"
                reason = str(parsed.get("reason") or "validation failed or corrupted output")
                failed_ops = parsed.get("failed_operations", 1)
                elapsed_seconds = parsed.get("elapsed_seconds", wall_seconds)
        elif exit_code == 0:
            status = "FAILED_CORRECTNESS"
            reason = reason or "missing valid RESULT payload"
        else:
            lowered = (stderr + "\n" + stdout).lower()
            if "unsupported" in lowered and (
                "not implemented" in lowered or "not supported" in lowered
            ):
                status = "UNSUPPORTED"
                reason = stderr.strip()[:300] or "runtime reported unsupported feature"
            else:
                status = "FAILED_RUNTIME"
                reason = f"nonzero exit code {exit_code}"

    if rss_samples:
        sample_metrics["sampled_peak_rss_mib"] = {"value": max(rss_samples), "unit": "MiB"}
    sample_metrics["process_wall_seconds"] = {"value": wall_seconds, "unit": "seconds"}

    meta = {
        "trial": trial,
        "status": status,
        "primary_value": primary_value,
        "raw_path": str(outdir.relative_to(run_dir).as_posix()),
        "valid_operations": valid_ops,
        "failed_operations": failed_ops,
        "elapsed_seconds": elapsed_seconds if elapsed_seconds is not None else wall_seconds,
        "metrics": sample_metrics,
        "reason": redact_secrets(reason),
        "exit_code": exit_code,
        "argv": argv,
        "stdout_path": str((outdir / "stdout.txt").relative_to(run_dir).as_posix()),
        "stderr_path": str((outdir / "stderr.txt").relative_to(run_dir).as_posix()),
        "env": redact_env(extra_env),
    }
    (outdir / "metadata.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n")
    return meta


def render_markdown_report(run_dir: pathlib.Path, results: dict[str, Any]) -> tuple[str, str]:
    records = results["records"]
    cov = build_coverage_summary(records)
    groups: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
    for rec in records:
        groups.setdefault((rec["case_id"], rec["track"], rec["variant"]), []).append(rec)

    rank_lines = [
        f"# Rankings — {results['run_id']}",
        "",
        f"- Lock SHA-256: `{results['lock_sha256']}`",
        f"- Manifest SHA-256: `{results['manifest_sha256']}`",
        "",
    ]
    for gkey in sorted(groups):
        cid, track, variant = gkey
        grecs = sorted(groups[gkey], key=lambda r: (r["summary"]["rank"] or 99, r["runtime"]))
        first = grecs[0]
        rank_lines.append(
            f"## {cid} ({first['category']} / {track} / {variant}) — {first['primary_metric']} ({first['direction']} is better)"
        )
        rank_lines.append("")
        rank_lines.append("| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |")
        rank_lines.append("|---:|---|---:|---:|---:|---|---|---|")
        for rec in grecs:
            s = rec["summary"]
            if s["median"] is None:
                rank_lines.append(
                    f"| — | {rec['runtime']} | — | — | — | {s['comparison']} | {rec['status']} | `{rec['evidence_path']}` |"
                )
            else:
                gap = f"{s['gap_to_leader_pct']:.2f}%" if s["gap_to_leader_pct"] is not None else "n/a"
                rank_lines.append(
                    f"| {s['rank'] if s['rank'] is not None else '—'} | {rec['runtime']} | "
                    f"{s['median']:.4g} {rec['unit']} | {s['ci95_low']:.4g}–{s['ci95_high']:.4g} | "
                    f"{gap} | {s['comparison']} | {rec['status']} | `{rec['evidence_path']}` |"
                )
        rank_lines.append("")

    rep_lines = [
        f"# EnoJS benchmark result — {results['run_id']}",
        "",
        "## Environment & provenance",
        f"- Lock SHA-256: `{results['lock_sha256']}`",
        f"- Manifest SHA-256: `{results['manifest_sha256']}`",
        f"- Environment file: `{results['environment_path']}`",
        f"- Capabilities file: `{results['capabilities_path']}`",
        f"- Measurement config: `{json.dumps(results['measurement_config'], sort_keys=True)}`",
        "",
        "## Coverage",
        "| Runtime | PASS | Unsupported | Correctness failure | Runtime failure | Harness failure | Environment skip | Not applicable | Incomplete |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for rt in RUNTIMES:
        c = cov[rt]
        rep_lines.append(
            f"| {rt} | {c['PASS']} | {c['UNSUPPORTED']} | {c['FAILED_CORRECTNESS']} | "
            f"{c['FAILED_RUNTIME']} | {c['FAILED_HARNESS']} | {c['SKIPPED_ENVIRONMENT']} | "
            f"{c['NOT_APPLICABLE']} | {c['INCOMPLETE']} |"
        )
    rep_lines.append("")
    rep_lines.extend(rank_lines[4:])
    return "\n".join(rank_lines) + "\n", "\n".join(rep_lines) + "\n"


def cmd_run(args: argparse.Namespace) -> int:
    manifest = load_manifest()
    lock_path = pathlib.Path(args.lock) if args.lock else default_lock_path()
    lock_obj = json.loads(lock_path.read_text()) if lock_path.exists() else {}
    lock_sha = sha256_file(lock_path) if lock_path.exists() else ("0" * 64)
    manifest_sha = sha256_file(MANIFEST_PATH)

    selected_cases = parse_case_filter(manifest, args.tier, args.cases)
    trials = args.trials or manifest["profiles"][args.tier]["trials"]
    blocks: list[tuple[str, str, str]] = []
    case_map: dict[str, dict[str, Any]] = {}
    for c in selected_cases:
        case_map[c["id"]] = c
        for tr in c["tracks"]:
            for var in default_variants_for_case(c):
                blocks.append((c["id"], tr, var))

    schedule = deterministic_trial_schedule(blocks, trials, args.seed)
    run_id = args.run_id or f"{args.tier}-{args.seed}"
    run_dir = pathlib.Path(args.output_dir) if args.output_dir else (ROOT / "runs" / run_id)

    if args.dry_run:
        print(
            json.dumps(
                {
                    "dry_run": True,
                    "run_id": run_id,
                    "tier": args.tier,
                    "cases": [c["id"] for c in selected_cases],
                    "blocks": len(blocks),
                    "trials_per_block": trials,
                    "planned_samples": len(schedule) * len(RUNTIMES),
                    "lock_sha256": lock_sha,
                    "manifest_sha256": manifest_sha,
                },
                indent=2,
                sort_keys=True,
            )
        )
        return 0

    if not args.command_map and platform.machine() not in ("x86_64", "AMD64"):
        print(
            json.dumps(
                {
                    "error": "Refusing to run real benchmark workloads on a non-x86_64 host; run on a Linux x86_64 host or pass --dry-run / --command-map."
                }
            ),
            file=sys.stderr,
        )
        return 2

    disk_free_mb = shutil.disk_usage(run_dir.parent if run_dir.parent.exists() else ROOT).free / (1024 * 1024)
    if disk_free_mb < args.disk_budget_mb:
        print(
            json.dumps(
                {
                    "error": f"Free disk {disk_free_mb:.1f} MiB is below --disk-budget-mb {args.disk_budget_mb}"
                }
            ),
            file=sys.stderr,
        )
        return 2

    run_dir.mkdir(parents=True, exist_ok=True)
    lock_state_path = run_dir / "lock-state.json"
    current_fingerprint = {
        "lock_sha256": lock_sha,
        "manifest_sha256": manifest_sha,
        "runtime_sha256": {
            rt: lock_obj.get("runtimes", {}).get(rt, {}).get("sha256") for rt in RUNTIMES
        },
        "fixture_oracle_sha256": lock_obj.get("fixtures", {}).get("oracle_sha256"),
    }
    if args.resume and lock_state_path.exists():
        prev = json.loads(lock_state_path.read_text())
        if prev != current_fingerprint:
            print(
                json.dumps(
                    {
                        "error": "Refusing --resume: lock, manifest, fixture, or runtime binary hash mismatch.",
                        "expected": prev,
                        "actual": current_fingerprint,
                    }
                ),
                file=sys.stderr,
            )
            return 3
    else:
        lock_state_path.write_text(json.dumps(current_fingerprint, indent=2, sort_keys=True) + "\n")

    command_map = json.loads(pathlib.Path(args.command_map).read_text()) if args.command_map else {}
    (run_dir / "schedule.json").write_text(
        json.dumps({"seed": args.seed, "schedule": schedule}, indent=2) + "\n"
    )

    deadline = time.monotonic() + args.time_budget_seconds if args.time_budget_seconds else None
    grouped_samples: dict[tuple[str, str, str, str], list[dict[str, Any]]] = {}

    for entry in schedule:
        cid, tr, var, trial = entry["case_id"], entry["track"], entry["variant"], entry["trial"]
        for rt in entry["runtime_order"]:
            outdir = run_dir / "raw" / cid / tr / var / rt / f"trial-{trial:02d}"
            meta_file = outdir / "metadata.json"
            if args.resume and meta_file.exists():
                sample = json.loads(meta_file.read_text())
                grouped_samples.setdefault((cid, tr, var, rt), []).append(sample)
                continue
            if deadline is not None and time.monotonic() >= deadline:
                outdir.mkdir(parents=True, exist_ok=True)
                sample = {
                    "trial": trial,
                    "status": "INCOMPLETE",
                    "primary_value": None,
                    "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                    "reason": "time budget exceeded before trial execution",
                }
                meta_file.write_text(json.dumps(sample, indent=2, sort_keys=True) + "\n")
                grouped_samples.setdefault((cid, tr, var, rt), []).append(sample)
                continue
            argv = command_map.get(rt)
            if not argv:
                outdir.mkdir(parents=True, exist_ok=True)
                sample = {
                    "trial": trial,
                    "status": "INCOMPLETE",
                    "primary_value": None,
                    "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                    "reason": "no runner command configured for this case/runtime",
                }
                meta_file.write_text(json.dumps(sample, indent=2, sort_keys=True) + "\n")
            else:
                sample = invoke_sample_process(
                    argv=list(argv),
                    case_id=cid,
                    track=tr,
                    variant=var,
                    runtime=rt,
                    trial=trial,
                    outdir=outdir,
                    run_dir=run_dir,
                    timeout_seconds=args.timeout_seconds,
                    extra_env={"RUN_ID": run_id},
                )
                with (run_dir / "commands.jsonl").open("a") as f:
                    f.write(
                        json.dumps(
                            {
                                "case_id": cid,
                                "track": tr,
                                "variant": var,
                                "runtime": rt,
                                "trial": trial,
                                "argv": sample.get("argv"),
                                "exit_code": sample.get("exit_code"),
                                "elapsed_seconds": sample.get("elapsed_seconds"),
                                "stdout_path": sample.get("stdout_path"),
                                "stderr_path": sample.get("stderr_path"),
                                "status": sample["status"],
                            },
                            sort_keys=True,
                        )
                        + "\n"
                    )
            grouped_samples.setdefault((cid, tr, var, rt), []).append(sample)

    records: list[dict[str, Any]] = []
    for cid, tr, var in blocks:
        cdef = case_map[cid]
        unit = "requests/s" if "requests/s" in cdef["primary_metric"] else cdef["primary_metric"]
        group_recs: list[dict[str, Any]] = []
        for rt in RUNTIMES:
            samples = sorted(grouped_samples.get((cid, tr, var, rt), []), key=lambda s: s["trial"])
            if len(samples) < trials:
                rec_status = "INCOMPLETE"
            elif all(s["status"] == "PASS" for s in samples):
                rec_status = "PASS"
            else:
                rec_status = next(
                    (
                        st
                        for st in (
                            "FAILED_HARNESS",
                            "FAILED_CORRECTNESS",
                            "FAILED_RUNTIME",
                            "UNSUPPORTED",
                            "SKIPPED_ENVIRONMENT",
                            "NOT_APPLICABLE",
                        )
                        if any(s["status"] == st for s in samples)
                    ),
                    "INCOMPLETE",
                )
            rec = {
                "case_id": cid,
                "category": cdef["category"],
                "tier": cdef["tier"],
                "track": tr,
                "variant": var,
                "runtime": rt,
                "status": rec_status,
                "primary_metric": cdef["primary_metric"],
                "unit": unit,
                "direction": cdef["direction"],
                "samples": [
                    {
                        "trial": s["trial"],
                        "status": s["status"],
                        "primary_value": s["primary_value"] if s["status"] == "PASS" else None,
                        "raw_path": s["raw_path"],
                        "valid_operations": s.get("valid_operations"),
                        "failed_operations": s.get("failed_operations"),
                        "elapsed_seconds": s.get("elapsed_seconds"),
                        "metrics": s.get("metrics", {}),
                        "reason": s.get("reason", ""),
                    }
                    for s in samples
                ],
                "evidence_path": str((pathlib.Path("raw") / cid / tr / var / rt).as_posix()),
                "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                "summary": {},
            }
            group_recs.append(rec)
        summarize_group_records(group_recs, seed=args.seed, expected_trials=trials)
        records.extend(group_recs)

    results = {
        "schema_version": "1.0",
        "run_id": run_id,
        "lock_sha256": lock_sha,
        "manifest_sha256": manifest_sha,
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {
            "tier": args.tier,
            "seed": args.seed,
            "trials": trials,
            "schedule_path": "schedule.json",
        },
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    write_results_csv(records, run_dir / "results.csv")
    rankings_md, report_md = render_markdown_report(run_dir, results)
    (run_dir / "rankings.md").write_text(rankings_md)
    (run_dir / "report.md").write_text(report_md)
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    if errs:
        print(json.dumps({"validation_errors": errs}), file=sys.stderr)
        return 1
    print(json.dumps({"run_id": run_id, "records": len(records), "status": "OK"}))
    return 0


def cmd_report(args: argparse.Namespace) -> int:
    run_dir = pathlib.Path(args.run_dir) if args.run_dir else (ROOT / "runs" / args.run_id)
    res_path = run_dir / "results.json"
    if not res_path.exists():
        print(f"Missing {res_path}", file=sys.stderr)
        return 2
    results = json.loads(res_path.read_text())
    groups: dict[tuple[str, str, str], list[dict[str, Any]]] = {}
    for rec in results["records"]:
        groups.setdefault((rec["case_id"], rec["track"], rec["variant"]), []).append(rec)
    for grecs in groups.values():
        summarize_group_records(grecs, seed=args.seed)
    res_path.write_text(json.dumps(results, indent=2) + "\n")
    write_results_csv(results["records"], run_dir / "results.csv")
    rankings_md, report_md = render_markdown_report(run_dir, results)
    (run_dir / "rankings.md").write_text(rankings_md)
    (run_dir / "report.md").write_text(report_md)
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": results["run_id"], "records": len(results["records"]), "errors": errs}))
    return 1 if errs else 0


def main() -> int:
    ap = argparse.ArgumentParser(description="EnoJS Benchmark Pack Orchestrator")
    sub = ap.add_subparsers(dest="subcommand", required=True)

    p_doc = sub.add_parser("doctor")
    p_doc.add_argument("--lock", default=None)

    p_lock = sub.add_parser("lock")
    p_lock.add_argument("--lock", default=None)

    p_ver = sub.add_parser("verify")
    p_ver.add_argument("--all", action="store_true")

    p_run = sub.add_parser("run")
    p_run.add_argument("--tier", choices=("quick", "full"), required=True)
    p_run.add_argument("--seed", type=int, default=20261229)
    p_run.add_argument("--cases", default=None)
    p_run.add_argument("--resume", action="store_true")
    p_run.add_argument("--dry-run", action="store_true")
    p_run.add_argument("--time-budget", dest="time_budget_seconds", type=float, default=None)
    p_run.add_argument("--disk-budget", dest="disk_budget_mb", type=float, default=100.0)
    p_run.add_argument("--trials", type=int, default=None)
    p_run.add_argument("--timeout", dest="timeout_seconds", type=float, default=120.0)
    p_run.add_argument("--lock", default=None)
    p_run.add_argument("--run-id", default=None)
    p_run.add_argument("--output-dir", default=None)
    p_run.add_argument("--command-map", default=None)

    p_rep = sub.add_parser("report")
    p_rep.add_argument("--run-id", required=True)
    p_rep.add_argument("--run-dir", default=None)
    p_rep.add_argument("--seed", type=int, default=20261229)

    args = ap.parse_args()
    if args.subcommand == "doctor":
        return cmd_doctor(args)
    if args.subcommand == "lock":
        return cmd_lock(args)
    if args.subcommand == "verify":
        return cmd_verify(args)
    if args.subcommand == "run":
        return cmd_run(args)
    if args.subcommand == "report":
        return cmd_report(args)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
