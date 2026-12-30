#!/usr/bin/env python3
import argparse
import json
import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    RUNTIMES,
    sha256_file,
    validate_results_against_schema,
    write_results_csv,
)

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
DEPS = BASE / "deps"
RUN_DEFAULT = BASE / "runs/quick-x01-20261229"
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


def ensure_test262_sparse(dest: pathlib.Path) -> tuple[pathlib.Path, str]:
    repo = dest / "test262"
    if not (repo / "harness/assert.js").exists():
        if repo.exists():
            subprocess.run(["rm", "-rf", str(repo)], check=True)
        subprocess.run(
            ["git", "clone", "--depth=1", "--filter=blob:none", "--sparse",
             "https://github.com/tc39/test262.git", str(repo)],
            check=True, capture_output=True, text=True, timeout=180,
        )
        subprocess.run(
            ["git", "-C", str(repo), "sparse-checkout", "set", "harness", "test/language/expressions", "test/language/statements"],
            check=True, capture_output=True, text=True, timeout=180,
        )
    commit = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()
    return repo, commit


def parse_frontmatter(text: str) -> dict:
    m = re.search(r"/\*---(.*?)---\*/", text, re.DOTALL)
    if not m:
        return {}
    block = m.group(1)
    meta: dict = {"flags": [], "includes": [], "features": [], "negative": None}
    lines = block.splitlines()
    cur_key = None
    in_neg = False
    for raw in lines:
        line = raw.rstrip()
        if not line.strip():
            continue
        if line.startswith("negative:"):
            in_neg = True
            meta["negative"] = {}
            cur_key = None
            continue
        if in_neg and raw.startswith("  "):
            kv = line.strip().split(":", 1)
            if len(kv) == 2:
                meta["negative"][kv[0].strip()] = kv[1].strip()
            continue
        in_neg = False
        if re.match(r"^[a-zA-Z0-9_-]+:", line):
            k, v = line.split(":", 1)
            cur_key = k.strip()
            v = v.strip()
            if v.startswith("[") and v.endswith("]"):
                items = [x.strip().strip("'\"") for x in v[1:-1].split(",") if x.strip()]
                meta[cur_key] = items
            elif v:
                meta[cur_key] = v
        elif raw.strip().startswith("- ") and cur_key in ("flags", "includes", "features"):
            meta[cur_key].append(raw.strip()[2:].strip().strip("'\""))
    return meta


def run_one_test262(repo: pathlib.Path, test_path: pathlib.Path, rt: str, tmpdir: pathlib.Path) -> str:
    text = test_path.read_text(encoding="utf-8", errors="replace")
    meta = parse_frontmatter(text)
    flags = set(meta.get("flags", []))
    # Skip tests requiring $262 host agent/realm primitives or unsupported flags
    if "CanBlockIsFalse" in flags or "CanBlockIsTrue" in flags or "module" in flags:
        return "UNSUPPORTED"
    if "$262" in text:
        return "UNSUPPORTED"

    harness_parts = []
    if "raw" not in flags:
        harness_parts.append((repo / "harness/sta.js").read_text())
        harness_parts.append((repo / "harness/assert.js").read_text())
        for inc in meta.get("includes", []):
            inc_p = repo / "harness" / inc
            if not inc_p.exists():
                return "UNSUPPORTED"
            harness_parts.append(inc_p.read_text())
    if "async" in flags:
        harness_parts.append(
            'function $DONE(err) { if (err) { console.error("TEST262_DONE_ERR", err); process.exit(1); } else { console.log("TEST262_DONE_OK"); } }\n'
        )

    strict_prefix = '"use strict";\n' if ("onlyStrict" in flags and "raw" not in flags) else ""
    combined = strict_prefix + "\n".join(harness_parts) + "\n" + text + "\n"
    run_file = tmpdir / ("case.mjs" if "module" in flags else "case.js")
    run_file.write_text(combined, encoding="utf-8")

    exe = str(runtime_bin(rt))
    if rt == "deno":
        argv = [exe, "run", "--no-prompt", "--quiet", str(run_file)]
    else:
        argv = [exe, str(run_file)]

    try:
        res = subprocess.run(argv, cwd=tmpdir, env=base_env(), capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired:
        return "FAIL"

    neg = meta.get("negative")
    if neg:
        expected_err = neg.get("type", "")
        ok = res.returncode != 0 and (not expected_err or expected_err in (res.stderr + res.stdout))
        return "PASS" if ok else "FAIL"
    if "async" in flags:
        return "PASS" if (res.returncode == 0 and "TEST262_DONE_OK" in res.stdout) else "FAIL"
    return "PASS" if res.returncode == 0 else "FAIL"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--sample-count", type=int, default=200)
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)

    repo, commit = ensure_test262_sparse(SCRATCH / "upstream")
    all_tests = sorted(
        p for p in (repo / "test/language").rglob("*.js")
        if not p.name.endswith("_FIXTURE.js")
    )
    rng = random.Random(SEED)
    sampled = rng.sample(all_tests, min(args.sample_count, len(all_tests)))

    records = []
    with tempfile.TemporaryDirectory(prefix="x01_run_") as td:
        tmpdir = pathlib.Path(td)
        for rt in RUNTIMES:
            counts = {"PASS": 0, "FAIL": 0, "UNSUPPORTED": 0}
            details = []
            for p in sampled:
                outcome = run_one_test262(repo, p, rt, tmpdir)
                counts[outcome] += 1
                if outcome != "PASS":
                    details.append({"test": p.relative_to(repo).as_posix(), "outcome": outcome})
            eligible = counts["PASS"] + counts["FAIL"]
            pass_pct = (100.0 * counts["PASS"] / eligible) if eligible else 0.0
            outdir = run_dir / "raw/X01/conformance/default" / rt / "trial-01"
            outdir.mkdir(parents=True, exist_ok=True)
            report_obj = {
                "test262_commit": commit,
                "total_discovered_tests": len(all_tests),
                "sampled_tests": len(sampled),
                "eligible_attempted": eligible,
                "passed": counts["PASS"],
                "failed": counts["FAIL"],
                "unsupported_or_host_dependent": counts["UNSUPPORTED"],
                "pass_percentage": pass_pct,
                "non_pass_sample": details[:100],
            }
            (outdir / "test262-summary.json").write_text(json.dumps(report_obj, indent=2) + "\n")
            sample = {
                "trial": 1,
                "status": "PASS",
                "primary_value": pass_pct,
                "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                "valid_operations": counts["PASS"],
                "failed_operations": counts["FAIL"],
                "reason": (
                    f"Seeded {len(sampled)}/{len(all_tests)} representative Test262 language tests "
                    f"(commit {commit[:12]}): eligible={eligible}, pass={counts['PASS']}, fail={counts['FAIL']}, skipped_host={counts['UNSUPPORTED']}."
                ),
            }
            (outdir / "metadata.json").write_text(json.dumps(sample, indent=2) + "\n")
            records.append({
                "case_id": "X01", "category": "Compatibility", "tier": "quick", "track": "conformance",
                "variant": "default", "runtime": rt, "status": "PASS",
                "primary_metric": "pass percentage", "unit": "pass percentage", "direction": "higher",
                "samples": [sample],
                "evidence_path": str(pathlib.Path("raw/X01/conformance/default") / rt),
                "reason": sample["reason"],
                "summary": {
                    "median": pass_pct, "ci95_low": pass_pct, "ci95_high": pass_pct,
                    "rank": None, "valid_trials": 1, "comparison": "not_ranked", "gap_to_leader_pct": None,
                },
            })
            print(f"[X01] {rt}: {pass_pct:.2f}% ({counts['PASS']}/{eligible}, unsupported={counts['UNSUPPORTED']})", flush=True)

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "test262_commit": commit, "sampled": len(sampled), "total_pool": len(all_tests)},
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "commit": commit, "records": len(records), "errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
