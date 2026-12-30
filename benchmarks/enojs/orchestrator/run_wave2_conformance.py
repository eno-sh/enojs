#!/usr/bin/env python3
import argparse
import collections
import http.server
import json
import os
import pathlib
import random
import re
import socketserver
import subprocess
import sys
import tempfile
import threading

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
UPSTREAM = SCRATCH / "upstream"
RUN_DEFAULT = BASE / "runs/full-wave2-conformance-20261229"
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


def ensure_sparse_repo(name: str, url: str, sparse_dirs: list[str]) -> tuple[pathlib.Path, str]:
    repo = UPSTREAM / name
    if not (repo / ".git").exists():
        if repo.exists():
            subprocess.run(["rm", "-rf", str(repo)], check=True)
        UPSTREAM.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "--depth=1", "--filter=blob:none", "--sparse", url, str(repo)],
            check=True, capture_output=True, text=True, timeout=240,
        )
        subprocess.run(
            ["git", "-C", str(repo), "sparse-checkout", "set", *sparse_dirs],
            check=True, capture_output=True, text=True, timeout=240,
        )
    commit = subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"], text=True).strip()
    return repo, commit


def run_wpt_x02(run_dir: pathlib.Path) -> list[dict]:
    wpt_areas = [
        "url",
        "encoding",
        "streams",
        "WebCryptoAPI",
        "fetch/api/basic",
        "html/webappapis/timers",
    ]
    repo, commit = ensure_sparse_repo("wpt", "https://github.com/web-platform-tests/wpt.git", ["resources", *wpt_areas])
    th_js = (repo / "resources/testharness.js").read_text(encoding="utf-8", errors="replace")

    rng = random.Random(SEED)
    selected: list[tuple[str, pathlib.Path]] = []
    nonapplicable_count = 0
    for area in wpt_areas:
        area_tests = []
        for p in sorted((repo / area).rglob("*.any.js")):
            txt = p.read_text(encoding="utf-8", errors="replace")
            # Exclude browser DOM, global=window-only, HTTP origin server /resources/testdriver, get_host_info tests
            globals_m = re.findall(r"//\s*META:\s*global=([^\r\n]+)", txt)
            if globals_m and not any(g in ",".join(globals_m) for g in ("default", "worker", "dedicatedworker", "jsshell", "shadowrealm")):
                nonapplicable_count += 1
                continue
            if any(tok in txt for tok in ("document.", "window.", "XMLHttpRequest", "get_host_info", "fetch_tests_from_worker", "importScripts", "/common/")):
                nonapplicable_count += 1
                continue
            if re.search(r"//\s*META:\s*script=/", txt):
                # Check if local META script exists under repo
                scripts = re.findall(r"//\s*META:\s*script=([^\r\n]+)", txt)
                if any(not (repo / s.lstrip("/")).is_file() for s in scripts):
                    nonapplicable_count += 1
                    continue
            area_tests.append(p)
        rng.shuffle(area_tests)
        for p in area_tests[:25]:
            selected.append((area, p))

    records = []
    class WptHandler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *a, **kw):
            super().__init__(*a, directory=str(repo), **kw)
        def log_message(self, *a):
            return

    class ReusableTCP(socketserver.ThreadingMixIn, socketserver.TCPServer):
        allow_reuse_address = True

    srv = ReusableTCP(("127.0.0.1", 0), WptHandler)
    wpt_base = f"http://127.0.0.1:{srv.server_address[1]}"
    threading.Thread(target=srv.serve_forever, daemon=True).start()

    try:
      with tempfile.TemporaryDirectory(prefix="x02_wpt_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        tmp = pathlib.Path(td)
        for rt in RUNTIMES:
            area_stats = collections.defaultdict(lambda: {"pass": 0, "fail": 0, "skip": 0})
            details = []
            for idx, (area, tp) in enumerate(selected):
                txt = tp.read_text(encoding="utf-8", errors="replace")
                rel = tp.relative_to(repo).as_posix()
                scripts = re.findall(r"//\s*META:\s*script=([^\r\n]+)", txt)
                parts = [
                    "globalThis.self = globalThis;\n",
                    "globalThis.GLOBAL = { isWindow: () => false, isWorker: () => false, isShadowRealm: () => false };\n",
                    f"globalThis.location = {{ href: {json.dumps(f'{wpt_base}/{rel}')}, origin: {json.dumps(wpt_base)}, protocol: 'http:', host: '127.0.0.1' }};\n",
                    "const _origFetch = globalThis.fetch;\n",
                    "globalThis.fetch = (u, init) => _origFetch(typeof u === 'string' && !u.startsWith('http') ? new URL(u, globalThis.location.href).href : u, init);\n",
                    th_js + "\n",
                    "setup({ explicit_done: false });\n",
                ]
                missing_script = False
                for sc in scripts:
                    sp = (repo / sc.lstrip("/")) if sc.startswith("/") else (tp.parent / sc)
                    if not sp.is_file():
                        missing_script = True
                        break
                    parts.append(sp.read_text(encoding="utf-8", errors="replace") + "\n")
                if missing_script:
                    area_stats[area]["skip"] += 1
                    continue
                parts.append(txt + "\n")
                parts.append(
                    'add_completion_callback((tests, status) => {\n'
                    '  const failed = tests.filter(t => t.status !== t.PASS);\n'
                    '  console.log("WPT_RESULT " + JSON.stringify({ status: status.status, total: tests.length, passed: tests.length - failed.length, failed: failed.length }));\n'
                    '  if (status.status !== 0 || failed.length > 0 || tests.length === 0) process.exitCode = 1;\n'
                    '});\n'
                )
                case_file = tmp / f"wpt_{rt}_{idx}.mjs"
                # Ensure process import for Deno/EnoJS if needed without polluting script scope
                case_file.write_text('import process from "node:process";\n' + "\n".join(parts), encoding="utf-8")
                exe = str(runtime_bin(rt))
                argv = [exe, "run", "--no-prompt", "--quiet", f"--allow-read={tmp},{repo}", "--allow-net=127.0.0.1", str(case_file)] if rt == "deno" else [exe, str(case_file)]
                try:
                    r = subprocess.run(argv, cwd=tmp, env=base_env(), capture_output=True, text=True, timeout=15)
                except subprocess.TimeoutExpired:
                    area_stats[area]["fail"] += 1
                    details.append({"area": area, "test": tp.relative_to(repo).as_posix(), "outcome": "TIMEOUT"})
                    continue
                res = None
                for line in r.stdout.splitlines():
                    if line.startswith("WPT_RESULT "):
                        try:
                            res = json.loads(line[11:])
                        except Exception:
                            res = None
                ok = bool(r.returncode == 0 and res and res.get("failed", 1) == 0 and res.get("passed", 0) > 0)
                if ok:
                    area_stats[area]["pass"] += 1
                else:
                    area_stats[area]["fail"] += 1
                    details.append({"area": area, "test": tp.relative_to(repo).as_posix(), "rc": r.returncode, "err": (r.stderr or r.stdout)[:160]})

            passed = sum(v["pass"] for v in area_stats.values())
            failed = sum(v["fail"] for v in area_stats.values())
            eligible = passed + failed
            pct = (100.0 * passed / eligible) if eligible else 0.0
            outdir = run_dir / "raw/X02/conformance/default" / rt / "trial-01"
            outdir.mkdir(parents=True, exist_ok=True)
            (outdir / "wpt-summary.json").write_text(json.dumps({
                "wpt_commit": commit, "nonapplicable_filtered": nonapplicable_count,
                "eligible": eligible, "passed": passed, "failed": failed,
                "pass_percentage": pct, "by_area": dict(area_stats), "non_pass_sample": details[:80],
            }, indent=2) + "\n")
            sample = {
                "trial": 1, "status": "PASS", "primary_value": pct,
                "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                "valid_operations": passed, "failed_operations": failed,
                "reason": f"WPT commit {commit[:12]} selected applicable tests: eligible={eligible}, pass={passed}, fail={failed}, browser_nonapplicable_filtered={nonapplicable_count}.",
            }
            (outdir / "metadata.json").write_text(json.dumps(sample, indent=2) + "\n")
            records.append({
                "case_id": "X02", "category": "Compatibility", "tier": "full", "track": "conformance",
                "variant": "default", "runtime": rt, "status": "PASS",
                "primary_metric": "pass percentage", "unit": "percent", "direction": "higher",
                "samples": [sample], "evidence_path": str(pathlib.Path("raw/X02/conformance/default") / rt),
                "reason": sample["reason"],
                "summary": {"median": pct, "ci95_low": pct, "ci95_high": pct, "rank": None, "valid_trials": 1, "comparison": "not_ranked", "gap_to_leader_pct": None},
            })
            print(f"[X02/conformance] {rt}: {pct:.2f}% ({passed}/{eligible})", flush=True)
    finally:
      srv.shutdown()
    return records


def run_node_core_x03(run_dir: pathlib.Path) -> list[dict]:
    repo, commit = ensure_sparse_repo("node", "https://github.com/nodejs/node.git", ["test/common", "test/parallel", "test/fixtures"])
    par = repo / "test/parallel"
    prefixes = {
        "fs": "test-fs-",
        "path": "test-path-",
        "buffer": "test-buffer-",
        "events": "test-events-",
        "http": "test-http-",
        "stream": "test-stream",
        "crypto": "test-crypto-",
        "net": "test-net-",
        "worker_threads": "test-worker-",
    }
    rng = random.Random(SEED)
    selected: list[tuple[str, pathlib.Path]] = []
    excluded_internal = 0
    for api, pfx in prefixes.items():
        cands = []
        for p in sorted(par.glob(f"{pfx}*.js")) + sorted(par.glob(f"{pfx}*.mjs")):
            txt = p.read_text(encoding="utf-8", errors="replace")
            if "--expose-internals" in txt or "internal/" in txt or "require('internal" in txt or 'require("internal' in txt:
                excluded_internal += 1
                continue
            cands.append(p)
        rng.shuffle(cands)
        for p in cands[:15]:
            selected.append((api, p))

    records = []
    for rt in RUNTIMES:
        api_stats = collections.defaultdict(lambda: {"pass": 0, "fail": 0})
        details = []
        for api, tp in selected:
            exe = str(runtime_bin(rt))
            argv = [exe, "run", "--no-prompt", "--allow-all", "--quiet", str(tp)] if rt == "deno" else [exe, str(tp)]
            try:
                r = subprocess.run(argv, cwd=par, env=base_env(), capture_output=True, text=True, timeout=15)
                ok = r.returncode == 0
                err_txt = (r.stderr or r.stdout)[:160]
            except subprocess.TimeoutExpired:
                ok = False
                err_txt = "TIMEOUT 15s"
            if ok:
                api_stats[api]["pass"] += 1
            else:
                api_stats[api]["fail"] += 1
                details.append({"api": api, "test": tp.name, "err": err_txt})

        passed = sum(v["pass"] for v in api_stats.values())
        failed = sum(v["fail"] for v in api_stats.values())
        eligible = passed + failed
        pct = (100.0 * passed / eligible) if eligible else 0.0
        outdir = run_dir / "raw/X03/conformance/default" / rt / "trial-01"
        outdir.mkdir(parents=True, exist_ok=True)
        (outdir / "node-tests-summary.json").write_text(json.dumps({
            "node_commit": commit, "excluded_internal_tests": excluded_internal,
            "eligible": eligible, "passed": passed, "failed": failed,
            "pass_percentage": pct, "by_api": dict(api_stats), "non_pass_sample": details[:100],
        }, indent=2) + "\n")
        sample = {
            "trial": 1, "status": "PASS", "primary_value": pct,
            "raw_path": str(outdir.relative_to(run_dir).as_posix()),
            "valid_operations": passed, "failed_operations": failed,
            "reason": f"Node core commit {commit[:12]} selected parallel tests (no --expose-internals): eligible={eligible}, pass={passed}, fail={failed}, excluded_internal={excluded_internal}.",
        }
        (outdir / "metadata.json").write_text(json.dumps(sample, indent=2) + "\n")
        records.append({
            "case_id": "X03", "category": "Compatibility", "tier": "full", "track": "conformance",
            "variant": "default", "runtime": rt, "status": "PASS",
            "primary_metric": "pass percentage", "unit": "percent", "direction": "higher",
            "samples": [sample], "evidence_path": str(pathlib.Path("raw/X03/conformance/default") / rt),
            "reason": sample["reason"],
            "summary": {"median": pct, "ci95_low": pct, "ci95_high": pct, "rank": None, "valid_trials": 1, "comparison": "not_ranked", "gap_to_leader_pct": None},
        })
        print(f"[X03/conformance] {rt}: {pct:.2f}% ({passed}/{eligible})", flush=True)
    return records


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="X02,X03")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    records = []
    if "X02" in wanted:
        records.extend(run_wpt_x02(run_dir))
    if "X03" in wanted:
        records.extend(run_node_core_x03(run_dir))

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "runner": "run_wave2_conformance.py"},
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
