#!/usr/bin/env python3
import argparse
import base64
import hashlib
import http.server
import json
import os
import pathlib
import random
import shutil
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import (  # noqa: E402
    MANIFEST_PATH,
    RUNTIMES,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
DEPS = BASE / "deps"
NPM_CACHE = BASE / "npm-cache/_cacache/content-v2/sha512"
RUN_DEFAULT = BASE / "runs/quick-pk01-20261229"
SEED = 20261229
PKGS = [
    ("hono", "5.0.6", "sha512-1mYlei4WmYX7vg/+hN1Ok4MLmC2U6quQBOG4xBfwVIuAzmfWMckdF8N7oNqRNZrsGLF7iuhMvvxt660gf/C5SQ=="),
    ("zod", "4.6.7", "sha512-g8W2D2kU6a8untc053fX1uVBKzM7yqAxW/3zwk83+6RyF2+SKOuV+c0wBDhUwzV1PaGapmZH+rmcUzPf+3CGwg=="),
    ("lodash-es", "4.18.1", "sha512-J8xewKD/Gk22OZbhpOVSwcs60zhd95ESDwezOFuA3/099925PdHJ7OFHNTGtajL3AlZkykD32HykiMo+BIBI8A=="),
]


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
    env["PATH"] = f"{SCRATCH / 'runtimes/node/bin'}:{SCRATCH / 'runtimes/bun'}:{SCRATCH / 'runtimes/deno'}:" + env.get("PATH", "")
    env["NO_COLOR"] = "1"
    env["TZ"] = "UTC"
    return env


def locate_cached_tarball(sri: str, pkg_name: str, ver: str, fallback_dir: pathlib.Path) -> tuple[bytes, str]:
    b64 = sri.split("sha512-", 1)[1]
    hx = base64.b64decode(b64).hex()
    p = NPM_CACHE / hx[:2] / hx[2:4] / hx[4:]
    if p.is_file():
        data = p.read_bytes()
        return data, sri
    # Fallback: npm pack from deps/node_modules/<pkg>
    out = subprocess.check_output(
        [str(SCRATCH / "runtimes/node/bin/npm"), "pack", str(DEPS / "node_modules" / pkg_name), "--pack-destination", str(fallback_dir)],
        env=base_env(), text=True,
    ).strip().splitlines()[-1]
    tgz = (fallback_dir / out).read_bytes()
    sri_new = "sha512-" + base64.b64encode(hashlib.sha512(tgz).digest()).decode()
    return tgz, sri_new


def start_local_registry(tarballs: dict[str, tuple[str, bytes, str]]) -> tuple[socketserver.TCPServer, int]:
    class RegHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            return

        def do_GET(self):
            path = self.path.split("?", 1)[0]
            host = f"http://127.0.0.1:{self.server.server_address[1]}"
            for name, (ver, data, sri) in tarballs.items():
                if path == f"/{name}/-/{name}-{ver}.tgz":
                    self.send_response(200)
                    self.send_header("Content-Type", "application/octet-stream")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                if path == f"/{name}":
                    pack = {
                        "name": name,
                        "dist-tags": {"latest": ver},
                        "versions": {
                            ver: {
                                "name": name,
                                "version": ver,
                                "dist": {
                                    "tarball": f"{host}/{name}/-/{name}-{ver}.tgz",
                                    "integrity": sri,
                                }
                            }
                        },
                    }
                    raw = json.dumps(pack).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                    return
            self.send_response(404)
            self.end_headers()

    class ReusableTCP(socketserver.ThreadingMixIn, socketserver.TCPServer):
        allow_reuse_address = True

    srv = ReusableTCP(("127.0.0.1", 0), RegHandler)
    port = int(srv.server_address[1])
    t = threading.Thread(target=srv.serve_forever, daemon=True)
    t.start()
    return srv, port


def smoke_verify(proj_dir: pathlib.Path, rt: str) -> bool:
    smoke = proj_dir / "smoke.mjs"
    smoke.write_text(
        'import { Hono } from "hono";\n'
        'import { z } from "zod";\n'
        'import { uniq } from "lodash-es";\n'
        'const a = new Hono(); a.get("/ok", c => c.text("ok"));\n'
        'const n = z.number().parse(uniq([7, 7])[0]);\n'
        'console.log("PK_SMOKE_OK", n);\n'
    )
    exe = str(runtime_bin(rt))
    if rt == "deno":
        argv = [exe, "run", "--no-prompt", f"--allow-read={proj_dir}", "--allow-env", str(smoke)]
    elif rt == "node":
        argv = [str(runtime_bin("node")), str(smoke)]
    else:
        argv = [exe, str(smoke)]
    r = subprocess.run(argv, cwd=proj_dir, env=base_env(), capture_output=True, text=True, timeout=30)
    return r.returncode == 0 and r.stdout.strip() == "PK_SMOKE_OK 7"


def build_template_project(work_root: pathlib.Path, reg_url: str, tarballs: dict[str, tuple[str, bytes, str]]) -> pathlib.Path:
    tpl = work_root / "template_proj"
    tpl.mkdir(parents=True, exist_ok=True)
    pkg_json = {
        "name": "pk01-bench",
        "version": "1.0.0",
        "private": True,
        "type": "module",
        "dependencies": {name: ver for name, (ver, _, _) in tarballs.items()},
    }
    (tpl / "package.json").write_text(json.dumps(pkg_json, indent=2) + "\n")
    packages_map = {
        "": {
            "name": "pk01-bench",
            "version": "1.0.0",
            "dependencies": {name: ver for name, (ver, _, _) in tarballs.items()},
        }
    }
    for name, (ver, _, sri) in tarballs.items():
        packages_map[f"node_modules/{name}"] = {
            "version": ver,
            "resolved": f"{reg_url}/{name}/-/{name}-{ver}.tgz",
            "integrity": sri,
        }
    lock_json = {
        "name": "pk01-bench",
        "version": "1.0.0",
        "lockfileVersion": 3,
        "requires": True,
        "packages": packages_map,
    }
    (tpl / "package-lock.json").write_text(json.dumps(lock_json, indent=2) + "\n")
    # Generate bun.lock once outside timed trials
    bun_cache = work_root / "bun_init_cache"
    bun_env = base_env()
    bun_env["BUN_INSTALL_CACHE_DIR"] = str(bun_cache)
    subprocess.run(
        [str(runtime_bin("bun")), "install", "--registry", reg_url, "--lockfile-only"],
        cwd=tpl, env=bun_env, capture_output=True, text=True, timeout=60,
    )
    # Fallback if --lockfile-only unsupported: run bun install then remove node_modules
    if not (tpl / "bun.lock").exists() and not (tpl / "bun.lockb").exists():
        subprocess.run(
            [str(runtime_bin("bun")), "install", "--registry", reg_url],
            cwd=tpl, env=bun_env, capture_output=True, text=True, timeout=60,
        )
        shutil.rmtree(tpl / "node_modules", ignore_errors=True)
    # Generate deno.lock once outside timed trials
    deno_cache = work_root / "deno_init_cache"
    deno_env = base_env()
    deno_env["DENO_DIR"] = str(deno_cache)
    deno_env["NPM_CONFIG_REGISTRY"] = reg_url
    subprocess.run(
        [str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--no-prompt"],
        cwd=tpl, env=deno_env, capture_output=True, text=True, timeout=60,
    )
    shutil.rmtree(tpl / "node_modules", ignore_errors=True)
    return tpl


def run_install_trial(cid: str, rt: str, tpl: pathlib.Path, reg_url: str, warm_cache: pathlib.Path, outdir: pathlib.Path) -> dict:
    if rt == "deno":
        # Probe `deno install --node-modules-dir=auto` compatibility with local npm registry
        pass
    with tempfile.TemporaryDirectory(prefix=f"{cid}_{rt}_") as td:
        proj = pathlib.Path(td) / "proj"
        shutil.copytree(tpl, proj)
        env = base_env()
        cache_dir = warm_cache if cid in ("PK03", "PK04") else (pathlib.Path(td) / "cold_cache")
        cache_dir.mkdir(parents=True, exist_ok=True)
        if rt == "node":
            env["npm_config_cache"] = str(cache_dir)
            argv = [str(SCRATCH / "runtimes/node/bin/npm"), "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--registry", reg_url]
            if cid == "PK04":
                argv.append("--offline")
        elif rt == "bun":
            env["BUN_INSTALL_CACHE_DIR"] = str(cache_dir)
            argv = [str(runtime_bin("bun")), "install", "--frozen-lockfile", "--ignore-scripts", "--registry", reg_url]
            if cid == "PK04":
                argv = [str(runtime_bin("bun")), "install", "--frozen-lockfile", "--ignore-scripts", "--offline"]
        elif rt == "enojs":
            env["XDG_CACHE_HOME"] = str(cache_dir)
            env["ENO_NPM_REGISTRY"] = "http://127.0.0.1:1" if cid == "PK04" else reg_url
            argv = [str(runtime_bin("enojs")), "ci"]
        else:
            env["DENO_DIR"] = str(cache_dir)
            env["NPM_CONFIG_REGISTRY"] = reg_url
            argv = [str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--frozen-lockfile", "--no-prompt"]
            if cid == "PK04":
                argv.append("--cached-only")

        t0 = time.perf_counter()
        res = subprocess.run(argv, cwd=proj, env=env, capture_output=True, text=True, timeout=180)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(res.stdout)
        (outdir / "stderr.txt").write_text(res.stderr)
        if res.returncode != 0:
            low = (res.stdout + "\n" + res.stderr).lower()
            st = "UNSUPPORTED" if ("unsupported" in low or "unknown flag" in low) else "FAILED_RUNTIME"
            return {
                "status": st, "primary_value": None, "elapsed_seconds": wall,
                "valid_operations": 0, "failed_operations": 1, "argv": argv,
                "reason": (res.stderr or res.stdout).strip()[:240], "metrics": {},
            }
        ok = smoke_verify(proj, rt)
        nm_bytes = sum(p.stat().st_size for p in (proj / "node_modules").rglob("*") if p.is_file()) if (proj / "node_modules").exists() else 0
        return {
            "status": "PASS" if ok else "FAILED_CORRECTNESS",
            "primary_value": wall if ok else None,
            "elapsed_seconds": wall,
            "valid_operations": 3 if ok else 0,
            "failed_operations": 0 if ok else 1,
            "argv": argv,
            "reason": "" if ok else "post-install smoke test failed",
            "metrics": {"node_modules_bytes": {"value": nm_bytes, "unit": "bytes"}},
        }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="PK01,PK03,PK04")
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    with tempfile.TemporaryDirectory(prefix="pk_setup_") as setup_td:
        setup_dir = pathlib.Path(setup_td)
        tarballs = {}
        for name, ver, sri in PKGS:
            data, real_sri = locate_cached_tarball(sri, name, ver, setup_dir)
            tarballs[name] = (ver, data, real_sri)
        srv, port = start_local_registry(tarballs)
        reg_url = f"http://127.0.0.1:{port}"
        try:
            tpl = build_template_project(setup_dir, reg_url, tarballs)
            warm_caches = {rt: setup_dir / f"warm_{rt}" for rt in RUNTIMES}
            # Populate warm caches once outside timed trials
            for rt in RUNTIMES:
                warm_caches[rt].mkdir(parents=True, exist_ok=True)
                proj_w = setup_dir / f"warm_proj_{rt}"
                shutil.copytree(tpl, proj_w)
                env = base_env()
                if rt == "node":
                    env["npm_config_cache"] = str(warm_caches[rt])
                    subprocess.run([str(SCRATCH / "runtimes/node/bin/npm"), "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--registry", reg_url], cwd=proj_w, env=env, capture_output=True)
                elif rt == "bun":
                    env["BUN_INSTALL_CACHE_DIR"] = str(warm_caches[rt])
                    subprocess.run([str(runtime_bin("bun")), "install", "--frozen-lockfile", "--ignore-scripts", "--registry", reg_url], cwd=proj_w, env=env, capture_output=True)
                elif rt == "enojs":
                    env["XDG_CACHE_HOME"] = str(warm_caches[rt])
                    subprocess.run([str(runtime_bin("enojs")), "ci"], cwd=proj_w, env=env, capture_output=True)
                else:
                    env["DENO_DIR"] = str(warm_caches[rt])
                    env["NPM_CONFIG_REGISTRY"] = reg_url
                    subprocess.run([str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--no-prompt"], cwd=proj_w, env=env, capture_output=True)

            records = []
            for cid in wanted:
                tier = "quick" if cid == "PK01" else "full"
                rng = random.Random(SEED + sum(map(ord, cid)))
                by_rt = {rt: [] for rt in RUNTIMES}
                for trial in range(1, args.trials + 1):
                    order = list(RUNTIMES)
                    rng.shuffle(order)
                    for rt in order:
                        outdir = run_dir / "raw" / cid / "workflow" / "default" / rt / f"trial-{trial:02d}"
                        outdir.mkdir(parents=True, exist_ok=True)
                        res = run_install_trial(cid, rt, tpl, reg_url, warm_caches[rt], outdir)
                        sample = {
                            "trial": trial,
                            "status": res["status"],
                            "primary_value": res["primary_value"] if res["status"] == "PASS" else None,
                            "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                            "valid_operations": res["valid_operations"],
                            "failed_operations": res["failed_operations"],
                            "elapsed_seconds": res["elapsed_seconds"],
                            "metrics": res["metrics"],
                            "reason": res["reason"],
                            "argv": res["argv"],
                        }
                        (outdir / "metadata.json").write_text(json.dumps(sample, indent=2) + "\n")
                        by_rt[rt].append(sample)
                        print(f"[{cid}/workflow] {rt} trial {trial}/{args.trials}: {sample['status']}", flush=True)

                group_recs = []
                for rt in RUNTIMES:
                    samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                    st = "PASS" if len(samples) == args.trials and all(s["status"] == "PASS" for s in samples) else next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                    group_recs.append({
                        "case_id": cid, "category": "Packages", "tier": tier, "track": "workflow",
                        "variant": "default", "runtime": rt, "status": st,
                        "primary_metric": "seconds", "unit": "seconds", "direction": "lower",
                        "samples": samples,
                        "evidence_path": str(pathlib.Path("raw") / cid / "workflow" / "default" / rt),
                        "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                        "summary": {},
                    })
                summarize_group_records(group_recs, seed=SEED, expected_trials=args.trials)
                records.extend(group_recs)
        finally:
            srv.shutdown()

    results = {
        "schema_version": "1.0",
        "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "trials": args.trials, "runner": "run_packages.py"},
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
