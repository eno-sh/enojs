#!/usr/bin/env python3
import argparse
import base64
import glob
import hashlib
import http.server
import json
import os
import pathlib
import random
import select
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
    percentile,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
DEPS = BASE / "deps"
WAVE2_DEPS = BASE / "wave2_deps"
PACK2 = SCRATCH / "pack2"
FIXTURES = SCRATCH / "fixtures"
NPM_CACHE = BASE / "npm-cache/_cacache/content-v2/sha512"
RUN_DEFAULT = BASE / "runs/full-wave2-workflows-20261229"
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
    env["PATH"] = f"{SCRATCH / 'runtimes/node/bin'}:{SCRATCH / 'runtimes/bun'}:{SCRATCH / 'runtimes/deno'}:" + env.get("PATH", "")
    env["NO_COLOR"] = "1"
    env["TZ"] = "UTC"
    return env


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def save_json(path: pathlib.Path, obj: object) -> None:
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def start_multi_pkg_registry(
    tarballs: dict[str, dict[str, tuple[bytes, str]]],
    optional_stubs: dict[str, dict[str, dict]] | None = None,
) -> tuple[socketserver.TCPServer, int]:
    """Serve multiple packages & versions from in-memory verified tarballs."""
    opt_map = optional_stubs or {}

    class RegHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):
            return

        def do_GET(self):
            path = self.path.split("?", 1)[0]
            host = f"http://127.0.0.1:{self.server.server_address[1]}"
            if "/-/" in path:
                left, fname = path.split("/-/", 1)
                name = left.lstrip("/").replace("%2f", "/").replace("%2F", "/")
                pkg_vers = tarballs.get(name)
                if pkg_vers:
                    short = name.split("/")[-1]
                    for ver, (data, _) in pkg_vers.items():
                        if fname == f"{short}-{ver}.tgz":
                            self.send_response(200)
                            self.send_header("Content-Type", "application/octet-stream")
                            self.send_header("Content-Length", str(len(data)))
                            self.end_headers()
                            self.wfile.write(data)
                            return
                self.send_response(404)
                self.end_headers()
                return

            name = path.lstrip("/").replace("%2f", "/").replace("%2F", "/")
            pkg_vers = tarballs.get(name)
            if pkg_vers:
                short = name.split("/")[-1]
                versions_obj = {}
                latest = sorted(pkg_vers.keys())[-1]
                for ver, (_, sri) in pkg_vers.items():
                    vmeta = {
                        "name": name,
                        "version": ver,
                        "dist": {
                            "tarball": f"{host}/{name}/-/{short}-{ver}.tgz",
                            "integrity": sri,
                        },
                    }
                    if name in opt_map and ver in opt_map[name]:
                        vmeta.update(opt_map[name][ver])
                    versions_obj[ver] = vmeta
                raw = json.dumps({"name": name, "dist-tags": {"latest": latest}, "versions": versions_obj}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)
                return
            if name in opt_map:
                versions_obj = {}
                vers = sorted(opt_map[name].keys())
                for ver in vers:
                    meta = opt_map[name][ver]
                    short = name.split("/")[-1]
                    versions_obj[ver] = {
                        "name": name,
                        "version": ver,
                        **{k: v for k, v in meta.items() if k in ("os", "cpu")},
                        "dist": {
                            "tarball": f"{host}/{name}/-/{short}-{ver}.tgz",
                            "integrity": meta.get("integrity", ""),
                        },
                    }
                raw = json.dumps({"name": name, "dist-tags": {"latest": vers[-1]}, "versions": versions_obj}).encode()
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
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv, port


def run_t05_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt in ("bun", "enojs"):
        return {
            "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "--help"],
            "reason": f"{rt} strips TypeScript types at load time without built-in static incremental type-checking.",
            "metrics": {},
        }
    with tempfile.TemporaryDirectory(prefix=f"t05_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        imps = []
        for i in range(499):
            (d / f"m{i:03d}.ts").write_text(f"export const v{i:03d}: number = {i};\n")
            imps.append(f'import {{ v{i:03d} }} from "./m{i:03d}.ts";')
        (d / "entry.ts").write_text("\n".join(imps) + "\nexport const total = v000;\n")
        if rt == "node":
            tsconfig = {
                "compilerOptions": {
                    "target": "es2024", "module": "nodenext", "moduleResolution": "nodenext",
                    "noEmit": True, "allowImportingTsExtensions": True, "incremental": True,
                    "tsBuildInfoFile": str(d / ".tsbuildinfo"),
                },
                "files": [str(d / "entry.ts")],
            }
            (d / "tsconfig.json").write_text(json.dumps(tsconfig))
            argv = [str(DEPS / "node_modules/.bin/tsc"), "-p", str(d / "tsconfig.json")]
        else:
            argv = [str(runtime_bin("deno")), "check", str(d / "entry.ts")]
        env = base_env()
        if rt == "deno":
            env["DENO_DIR"] = str(d / "deno_cache")
        # Initial cold check outside timed 20-edit loop
        subprocess.run(argv, cwd=DEPS, env=env, capture_output=True, text=True, timeout=180)
        times_ms: list[float] = []
        ok_edits = 0
        for step in range(20):
            expect_err = (step % 2 == 1)
            (d / "m000.ts").write_text(
                f'export const v000: number = "err_{step}";\n' if expect_err else f"export const v000: number = {step};\n"
            )
            t0 = time.perf_counter()
            r = subprocess.run(argv, cwd=DEPS, env=env, capture_output=True, text=True, timeout=60)
            ms = (time.perf_counter() - t0) * 1000.0
            times_ms.append(ms)
            comb = r.stdout + r.stderr
            if expect_err and r.returncode != 0 and "TS2322" in comb:
                ok_edits += 1
            elif (not expect_err) and r.returncode == 0:
                ok_edits += 1
        p95 = percentile(times_ms, 0.95)
        valid = ok_edits == 20
        return {
            "status": "PASS" if valid else "FAILED_CORRECTNESS",
            "primary_value": p95 if valid else None,
            "elapsed_seconds": sum(times_ms) / 1000.0,
            "valid_operations": ok_edits,
            "failed_operations": 20 - ok_edits,
            "argv": argv,
            "reason": "" if valid else f"only {ok_edits}/20 incremental edits matched diagnostics",
            "metrics": {"p50_ms": {"value": percentile(times_ms, 0.50), "unit": "ms"}},
        }


def run_pk06_trial(rt: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"pk06_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        (d / "in.json").write_text('{"id":42,"tag":"pk06"}\n')
        util_pkg = d / "node_modules/bench-util"
        util_pkg.mkdir(parents=True)
        (util_pkg / "package.json").write_text(json.dumps({"name": "bench-util", "version": "1.0.0", "bin": {"bench-util": "./cli.cjs"}}))
        out_file = d / "out.json"
        (util_pkg / "cli.cjs").write_text(
            '#!/usr/bin/env node\n'
            'const fs = require("node:fs");\n'
            'const crypto = require("node:crypto");\n'
            'const data = fs.readFileSync(process.argv[2], "utf8");\n'
            'const h = crypto.createHash("sha256").update(data).digest("hex");\n'
            'fs.writeFileSync(process.argv[3], JSON.stringify({ ok: true, sha256: h }));\n'
        )
        os.chmod(util_pkg / "cli.cjs", 0o755)
        nm_bin = d / "node_modules/.bin"
        nm_bin.mkdir(parents=True)
        os.symlink("../bench-util/cli.cjs", nm_bin / "bench-util")
        (d / "package.json").write_text(json.dumps({
            "name": "pk06-bench", "private": True, "type": "module",
            "scripts": {"build": f"bench-util in.json {out_file}"},
        }))
        (d / "deno.json").write_text(json.dumps({
            "tasks": {"build": f"deno run --no-prompt --allow-read={d} --allow-write={d} {nm_bin / 'bench-util'} in.json {out_file}"},
        }))
        if rt == "node":
            argv = [str(SCRATCH / "runtimes/node/bin/npm"), "run", "-s", "build"]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "run", "build"]
        elif rt == "enojs":
            argv = [str(runtime_bin("enojs")), "run", "build"]
        else:
            argv = [str(runtime_bin("deno")), "task", "build"]
        times_ms: list[float] = []
        ok_runs = 0
        for _ in range(30):
            if out_file.exists():
                out_file.unlink()
            t0 = time.perf_counter()
            r = subprocess.run(argv, cwd=d, env=base_env(), capture_output=True, text=True, timeout=30)
            ms = (time.perf_counter() - t0) * 1000.0
            times_ms.append(ms)
            if r.returncode == 0 and out_file.exists() and '"ok":true' in out_file.read_text():
                ok_runs += 1
        med = percentile(times_ms, 0.50)
        valid = ok_runs == 30
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": med if valid else None,
            "elapsed_seconds": sum(times_ms) / 1000.0,
            "valid_operations": ok_runs,
            "failed_operations": 30 - ok_runs,
            "argv": argv,
            "reason": "" if valid else f"only {ok_runs}/30 script executions produced expected artifact",
            "metrics": {"p95_ms": {"value": percentile(times_ms, 0.95), "unit": "ms"}},
        }


def run_pk05_trial(rt: str, reg_url: str, cached_tarballs: dict, outdir: pathlib.Path) -> dict:
    # 10-workspace monorepo with shared dependencies, change 1 dep & reinstall
    with tempfile.TemporaryDirectory(prefix=f"pk05_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        root = pathlib.Path(td) / "mono"
        root.mkdir()
        ws_list = [f"packages/ws{i:02d}" for i in range(10)]
        (root / "package.json").write_text(json.dumps({
            "name": "mono-root", "private": True, "type": "module", "workspaces": ws_list,
        }, indent=2) + "\n")
        for i in range(10):
            pdir = root / f"packages/ws{i:02d}"
            pdir.mkdir(parents=True)
            deps = {"hono": "5.0.6"} if i > 0 else {"hono": "5.0.6", "@mono/ws01": "1.0.0"}
            if i == 9:
                deps["zod"] = "4.6.7"
            (pdir / "package.json").write_text(json.dumps({
                "name": f"@mono/ws{i:02d}", "version": "1.0.0", "type": "module",
                "main": "./index.mjs", "exports": {".": "./index.mjs"},
                "dependencies": deps,
            }, indent=2) + "\n")
            (pdir / "index.mjs").write_text(f'export const id = {i};\n')
        verify_s = root / "packages/ws00/verify.mjs"
        verify_s.write_text(
            'import { Hono } from "hono"; import { id } from "@mono/ws01"; import { uniq } from "lodash-es";\n'
            'console.log("WS_OK", typeof Hono, id, uniq([1, 1, 2]).length);\n'
        )
        env = base_env()
        cache = pathlib.Path(td) / "cache"
        cache.mkdir()
        if rt == "node":
            env["npm_config_cache"] = str(cache)
            init_cmd = [str(SCRATCH / "runtimes/node/bin/npm"), "install", "--ignore-scripts", "--no-audit", "--no-fund", "--registry", reg_url]
        elif rt == "bun":
            env["BUN_INSTALL_CACHE_DIR"] = str(cache)
            init_cmd = [str(runtime_bin("bun")), "install", "--ignore-scripts", "--registry", reg_url]
        elif rt == "enojs":
            env["XDG_CACHE_HOME"] = str(cache)
            env["ENO_NPM_REGISTRY"] = reg_url
            init_cmd = [str(runtime_bin("enojs")), "install"]
        else:
            env["DENO_DIR"] = str(cache)
            env["NPM_CONFIG_REGISTRY"] = reg_url
            init_cmd = [str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--no-prompt"]
        # Initial install outside timed change step
        r0 = subprocess.run(init_cmd, cwd=root, env=env, capture_output=True, text=True, timeout=60)
        # Mutate workspace ws00 dependency (add lodash-es) and time incremental workspace update
        pj0 = json.loads((root / "packages/ws00/package.json").read_text())
        pj0["dependencies"]["lodash-es"] = "4.18.1"
        (root / "packages/ws00/package.json").write_text(json.dumps(pj0, indent=2) + "\n")
        t0 = time.perf_counter()
        r1 = subprocess.run(init_cmd, cwd=root, env=env, capture_output=True, text=True, timeout=60)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r1.stdout)
        (outdir / "stderr.txt").write_text(r1.stderr)
        # Verify workspace link and added dep
        v_cmd = [str(runtime_bin("deno")), "run", "--no-prompt", f"--allow-read={root}", str(verify_s)] if rt == "deno" else [str(runtime_bin(rt)), str(verify_s)]
        rv = subprocess.run(v_cmd, cwd=root / "packages/ws00", env=env, capture_output=True, text=True, timeout=20)
        has_lodash = (root / "node_modules/lodash-es").exists() or (root / "packages/ws00/node_modules/lodash-es").exists()
        valid = (r0.returncode == 0 and r1.returncode == 0 and rv.returncode == 0 and rv.stdout.strip() == "WS_OK function 1 2" and has_lodash)
        return {
            "status": "PASS" if valid else ("FAILED_CORRECTNESS" if r1.returncode == 0 else "FAILED_RUNTIME"),
            "primary_value": wall if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 10 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": init_cmd,
            "reason": "" if valid else f"init_rc={r0.returncode} upd_rc={r1.returncode} verify={rv.returncode}:{rv.stdout.strip()} {rv.stderr.strip()[:140]} has_lodash={has_lodash}",
            "metrics": {},
        }


def run_b03_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt == "enojs":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "compile", "--help"], "reason": "EnoJS has no JS/ESM multi-entry chunk-splitting bundler.", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix=f"b03_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        src = d / "src"
        out = d / "dist"
        src.mkdir()
        (src / "shared.ts").write_text('export const calc = (x: number): number => x * 13 + 7;\n')
        entries = []
        for i in range(10):
            ep = src / f"entry{i}.ts"
            ep.write_text(f'import {{ calc }} from "./shared.ts"; console.log("B03_{i}", calc({i}));\n')
            entries.append(f"entry{i}.ts")
        if rt == "node":
            argv = [str(DEPS / "node_modules/.bin/esbuild"), *entries, "--bundle", "--splitting", "--format=esm", "--platform=node", f"--outdir={out}"]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "build", *entries, "--splitting", "--format=esm", "--target=bun", f"--outdir={out}"]
        else:
            argv = [str(runtime_bin("deno")), "bundle", "--code-splitting", "--platform=deno", "--format=esm", "--no-check", f"--outdir={out}", *entries]
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=src, env=base_env(), capture_output=True, text=True, timeout=60)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        ok_count = 0
        if r.returncode == 0:
            for i in range(10):
                bf = out / f"entry{i}.js"
                if not bf.exists():
                    continue
                rcmd = [str(runtime_bin("deno")), "run", "--no-prompt", str(bf)] if rt == "deno" else [str(runtime_bin(rt)), str(bf)]
                rr = subprocess.run(rcmd, cwd=out, env=base_env(), capture_output=True, text=True, timeout=15)
                if rr.returncode == 0 and rr.stdout.strip() == f"B03_{i} {i * 13 + 7}":
                    ok_count += 1
        valid = r.returncode == 0 and ok_count == 10
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": wall if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": ok_count,
            "failed_operations": 10 - ok_count,
            "argv": argv,
            "reason": "" if valid else f"rc={r.returncode} ok={ok_count}/10 err={r.stderr[:180]}",
            "metrics": {},
        }


def run_b04_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt == "enojs":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "compile", "--help"], "reason": "EnoJS has no watch-mode JS/TS bundler.", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix=f"b04_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        src = d / "src"
        src.mkdir()
        for i in range(499):
            (src / f"m{i:03d}.ts").write_text(f"export const f{i:03d} = () => {i};\n")
        (src / "entry.ts").write_text("\n".join(f'import {{ f{i:03d} }} from "./m{i:03d}.ts";' for i in range(499)) + '\nconsole.log("B04_VAL", f000());\n')
        out_file = d / "bundle.js"
        if rt == "node":
            # Use esbuild JS watch API inside node so watch rebuilds cleanly emit output
            runner = d / "watch.mjs"
            runner.write_text(
                f'import * as esbuild from {json.dumps(str(DEPS / "node_modules/esbuild/lib/main.js"))};\n'
                f'const ctx = await esbuild.context({{ entryPoints: [{json.dumps(str(src / "entry.ts"))}], bundle: true, outfile: {json.dumps(str(out_file))}, format: "esm", plugins: [{{ name: "ready", setup(b) {{ b.onEnd(() => console.log("REBUILT")); }} }}] }});\n'
                'await ctx.watch();\n'
                'setTimeout(() => process.exit(0), 30000);\n'
            )
            argv = [str(runtime_bin("node")), str(runner)]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "build", str(src / "entry.ts"), f"--outfile={out_file}", "--watch"]
        else:
            argv = [str(runtime_bin("deno")), "bundle", "--watch", "--no-check", "--platform=deno", "--format=esm", "--output", str(out_file), str(src / "entry.ts")]
        p = subprocess.Popen(argv, cwd=DEPS, env=base_env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        # Wait for initial bundle + watcher settle
        dl = time.monotonic() + 20.0
        while time.monotonic() < dl and not out_file.exists():
            time.sleep(0.05)
        time.sleep(0.6)
        times_ms: list[float] = []
        ok_rebuilds = 0
        for step in range(1, 21):
            marker = 10000 + step
            t0 = time.perf_counter()
            (src / "m000.ts").write_text(f"export const f000 = () => {marker};\n")
            dl_step = time.monotonic() + 5.0
            updated = False
            while time.monotonic() < dl_step:
                if out_file.exists() and str(marker) in out_file.read_text(errors="replace"):
                    updated = True
                    break
                time.sleep(0.005)
            ms = (time.perf_counter() - t0) * 1000.0
            if updated:
                times_ms.append(ms)
                ok_rebuilds += 1
            time.sleep(0.05)
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=3)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        so, se = p.communicate()
        (outdir / "stdout.txt").write_text(so)
        (outdir / "stderr.txt").write_text(se)
        valid = ok_rebuilds == 20
        p95 = percentile(times_ms, 0.95) if times_ms else None
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": p95 if valid else None,
            "elapsed_seconds": sum(times_ms) / 1000.0,
            "valid_operations": ok_rebuilds,
            "failed_operations": 20 - ok_rebuilds,
            "argv": argv,
            "reason": "" if valid else f"only {ok_rebuilds}/20 watch rebuilds observed",
            "metrics": {"p50_ms": {"value": percentile(times_ms, 0.50), "unit": "ms"}} if times_ms else {},
        }


def run_q02_trial(rt: str, fixture_url: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"q02_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        fx = d / "item.json"
        fx.write_text('{"tag":"q02"}\n')
        files = []
        for fidx in range(10):
            lines = []
            if rt == "bun":
                lines.append('import { test, expect } from "bun:test";')
            elif rt == "deno":
                lines.append('import assert from "node:assert/strict";')
            else:
                lines.append('import test from "node:test";\nimport assert from "node:assert/strict";')
            lines.append('import fs from "node:fs/promises";')
            for tidx in range(10):
                seq = fidx * 10 + tidx
                body = (
                    f'const r = await fetch("{fixture_url}/json?id={seq}");\n'
                    f'  const j = await r.json();\n'
                    f'  const fx = JSON.parse(await fs.readFile({json.dumps(str(fx))}, "utf8"));\n'
                    + (f'  expect(j.id).toBe("{seq}"); expect(fx.tag).toBe("q02");' if rt == "bun" else f'  assert.strictEqual(j.id, "{seq}"); assert.strictEqual(fx.tag, "q02");')
                )
                if rt == "deno":
                    lines.append(f'Deno.test("q02_{seq}", async () => {{\n  {body}\n}});')
                else:
                    lines.append(f'test("q02_{seq}", async () => {{\n  {body}\n}});')
            fp = d / f"int_{fidx:02d}.test.mjs"
            fp.write_text("\n".join(lines) + "\n")
            files.append(str(fp))
        if rt == "enojs":
            agg = d / "all.test.mjs"
            agg.write_text("\n".join(f'import "./int_{i:02d}.test.mjs";' for i in range(10)) + "\n")
            argv = [str(runtime_bin("enojs")), "test", str(agg)]
        elif rt == "node":
            argv = [str(runtime_bin("node")), "--test", *files]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "test", *files]
        else:
            argv = [str(runtime_bin("deno")), "test", "--no-prompt", f"--allow-read={d}", "--allow-net=127.0.0.1", *files]
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=d, env=base_env(), capture_output=True, text=True, timeout=60)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        comb = r.stdout + "\n" + r.stderr
        if r.returncode != 0:
            ok = False
        elif rt == "node":
            ok = "pass 100" in comb and "fail 0" in comb
        elif rt == "bun":
            ok = "100 pass" in comb and "0 fail" in comb
        elif rt == "deno":
            ok = "100 passed" in comb and "0 failed" in comb
        else:
            ok = "# tests 100" in comb and "# pass 100" in comb and "# fail 0" in comb
        return {
            "status": "PASS" if ok else "FAILED_RUNTIME",
            "primary_value": wall if ok else None,
            "elapsed_seconds": wall,
            "valid_operations": 100 if ok else 0,
            "failed_operations": 0 if ok else 1,
            "argv": argv,
            "reason": "" if ok else f"rc={r.returncode} tail={comb[-200:]!r}",
            "metrics": {},
        }


def run_q03_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt == "enojs":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin("enojs")), "test", "--help"], "reason": "eno test does not support --coverage reporting.", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix=f"q03_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        if rt == "node":
            files = sorted(glob.glob(str(PACK2 / "q01_node/suite_*.test.mjs")))
            argv = [str(runtime_bin("node")), "--test", "--experimental-test-coverage", *files]
        elif rt == "bun":
            files = sorted(glob.glob(str(PACK2 / "q01_bun/suite_*.test.mjs")))
            argv = [str(runtime_bin("bun")), "test", "--coverage", *files]
        else:
            files = sorted(glob.glob(str(PACK2 / "q01_deno/suite_*.test.mjs")))
            argv = [str(runtime_bin("deno")), "test", "--no-prompt", f"--coverage={d / 'cov'}", *files]
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=120)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        comb = r.stdout + "\n" + r.stderr
        ok = r.returncode == 0 and (("1000" in comb) and ("0 fail" in comb or "fail 0" in comb or "0 failed" in comb))
        return {
            "status": "PASS" if ok else "FAILED_RUNTIME",
            "primary_value": wall if ok else None,
            "elapsed_seconds": wall,
            "valid_operations": 1000 if ok else 0,
            "failed_operations": 0 if ok else 1,
            "argv": argv,
            "reason": "" if ok else f"rc={r.returncode} tail={comb[-200:]!r}",
            "metrics": {},
        }


def run_q04_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt == "enojs":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin("enojs")), "test", "--help"], "reason": "eno test does not support --watch mode.", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix=f"q04_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        tf = d / "sample.test.mjs"
        def write_test(step: int):
            if rt == "bun":
                tf.write_text(f'import {{ test, expect }} from "bun:test"; test("step_{step}", () => expect({step}).toBe({step}));\n')
            elif rt == "deno":
                tf.write_text(f'import assert from "node:assert/strict"; Deno.test("step_{step}", () => assert.strictEqual({step}, {step}));\n')
            else:
                tf.write_text(f'import test from "node:test"; import assert from "node:assert/strict"; test("step_{step}", () => assert.strictEqual({step}, {step}));\n')
        write_test(0)
        if rt == "node":
            argv = [str(runtime_bin("node")), "--test", "--watch", str(tf)]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "test", "--watch", str(tf)]
        else:
            argv = [str(runtime_bin("deno")), "test", "--no-prompt", "--watch", str(tf)]
        p = subprocess.Popen(argv, cwd=d, env=base_env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        out_buf = []
        stop = threading.Event()
        def drain(pipe):
            while not stop.is_set():
                try:
                    if select.select([pipe], [], [], 0.05)[0]:
                        line = pipe.readline()
                        if not line:
                            break
                        out_buf.append(line)
                except (ValueError, OSError):
                    break
        th1 = threading.Thread(target=drain, args=(p.stdout,), daemon=True)
        th2 = threading.Thread(target=drain, args=(p.stderr,), daemon=True)
        th1.start()
        th2.start()
        dl0 = time.monotonic() + 10.0
        while time.monotonic() < dl0 and not any("step_0" in x for x in list(out_buf)):
            time.sleep(0.02)
        time.sleep(0.5)
        times_ms: list[float] = []
        ok_reruns = 0
        for step in range(1, 21):
            t0 = time.perf_counter()
            write_test(step)
            dl = time.monotonic() + 5.0
            found = False
            while time.monotonic() < dl:
                if any(f"step_{step}" in x for x in list(out_buf)):
                    found = True
                    break
                time.sleep(0.005)
            ms = (time.perf_counter() - t0) * 1000.0
            if found:
                times_ms.append(ms)
                ok_reruns += 1
            time.sleep(0.15)
        stop.set()
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=3)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        th1.join(timeout=1.0)
        th2.join(timeout=1.0)
        so, se = p.communicate()
        (outdir / "stdout.txt").write_text("".join(out_buf) + so)
        (outdir / "stderr.txt").write_text(se)
        valid = ok_reruns == 20
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": percentile(times_ms, 0.95) if valid else None,
            "elapsed_seconds": sum(times_ms) / 1000.0,
            "valid_operations": ok_reruns,
            "failed_operations": 20 - ok_reruns,
            "argv": argv,
            "reason": "" if valid else f"only {ok_reruns}/20 watch test reruns observed",
            "metrics": {"p50_ms": {"value": percentile(times_ms, 0.50), "unit": "ms"}} if times_ms else {},
        }


def run_q05_trial(rt: str, outdir: pathlib.Path) -> dict:
    if rt != "deno":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "--help"], "reason": f"{rt} has no built-in fmt/lint subcommands (only external npm tools; Deno exposes native `deno fmt` + `deno lint`).", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix="q05_deno_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        for i in range(500):
            (d / f"f{i:03d}.ts").write_text(f"export const x{i:03d}: number = {i};\n")
        t0 = time.perf_counter()
        rf = subprocess.run([str(runtime_bin("deno")), "fmt", "--check", str(d)], env=base_env(), capture_output=True, text=True, timeout=60)
        rl = subprocess.run([str(runtime_bin("deno")), "lint", str(d)], env=base_env(), capture_output=True, text=True, timeout=60)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(rf.stdout + "\n" + rl.stdout)
        (outdir / "stderr.txt").write_text(rf.stderr + "\n" + rl.stderr)
        valid = rf.returncode == 0 and rl.returncode == 0
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": wall if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 500 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": [str(runtime_bin("deno")), "fmt", "--check", "&", "lint"],
            "reason": "" if valid else (rf.stderr + rl.stderr)[:200],
            "metrics": {},
        }


def run_b02_trial(rt: str, wave2_nm: pathlib.Path, outdir: pathlib.Path) -> dict:
    if rt == "enojs":
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "compile", "--help"], "reason": "EnoJS has no browser ESM bundler with sourcemap/minify output.", "metrics": {}}
    three_dir = wave2_nm / "three"
    if not three_dir.exists():
        return {"status": "SKIPPED_ENVIRONMENT", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [], "reason": "three package not provisioned in wave2_deps", "metrics": {}}
    with tempfile.TemporaryDirectory(prefix=f"b02_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        entry = d / "app.ts"
        entry.write_text(
            'import { Vector3, Matrix4 } from "three";\n'
            'const v = new Vector3(1, 2, 3).applyMatrix4(new Matrix4().makeScale(2, 3, 4));\n'
            'console.log("B02_OK", Math.round(v.lengthSq()));\n'
        )
        out = d / "bundle.js"
        if rt == "node":
            argv = [str(DEPS / "node_modules/.bin/esbuild"), str(entry), "--bundle", "--minify", "--sourcemap", "--format=esm", "--target=es2022", f"--outfile={out}"]
        elif rt == "bun":
            argv = [str(runtime_bin("bun")), "build", str(entry), "--minify", "--sourcemap=linked", "--format=esm", f"--outfile={out}"]
        else:
            argv = [str(runtime_bin("deno")), "bundle", "--minify", "--sourcemap=linked", "--platform=browser", "--format=esm", "--no-check", "--output", str(out), str(entry)]
        (d / "package.json").write_text(json.dumps({"name": "b02-bench", "private": True, "dependencies": {"three": "0.175.0"}}))
        # Symlink wave2 node_modules so all bundlers find pinned `three`
        os.symlink(wave2_nm, d / "node_modules")
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=d, env=base_env(), capture_output=True, text=True, timeout=90)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        smap = pathlib.Path(str(out) + ".map")
        map_ok = False
        if smap.exists():
            try:
                mobj = json.loads(smap.read_text())
                map_ok = isinstance(mobj.get("mappings"), str) and len(mobj["mappings"]) > 10
            except Exception:
                map_ok = False
        rr = subprocess.run([str(runtime_bin("node")), str(out)], env=base_env(), capture_output=True, text=True, timeout=20) if out.exists() else None
        valid = bool(r.returncode == 0 and out.exists() and map_ok and rr and rr.returncode == 0 and rr.stdout.strip() == "B02_OK 184")
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": wall if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 1 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else f"rc={r.returncode} map={map_ok} run={(rr.stdout+rr.stderr if rr else '')[:160]} err={r.stderr[:160]}",
            "metrics": {"bundle_bytes": {"value": out.stat().st_size if out.exists() else 0, "unit": "bytes"}},
        }


def run_pk02_trial(rt: str, vite_tpl: pathlib.Path, reg_url: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"pk02_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        proj = pathlib.Path(td) / "proj"
        shutil.copytree(vite_tpl, proj)
        env = base_env()
        cache = pathlib.Path(td) / "cold_cache"
        cache.mkdir()
        if rt == "node":
            env["npm_config_cache"] = str(cache)
            argv = [str(SCRATCH / "runtimes/node/bin/npm"), "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--registry", reg_url]
        elif rt == "bun":
            env["BUN_INSTALL_CACHE_DIR"] = str(cache)
            argv = [str(runtime_bin("bun")), "install", "--frozen-lockfile", "--ignore-scripts", "--registry", reg_url]
        elif rt == "enojs":
            env["XDG_CACHE_HOME"] = str(cache)
            env["ENO_NPM_REGISTRY"] = reg_url
            argv = [str(runtime_bin("enojs")), "ci"]
        else:
            env["DENO_DIR"] = str(cache)
            env["NPM_CONFIG_REGISTRY"] = reg_url
            argv = [str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--frozen-lockfile", "--no-prompt"]
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=proj, env=env, capture_output=True, text=True, timeout=180)
        wall = time.perf_counter() - t0
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        smoke = proj / "smoke.mjs"
        smoke.write_text('import * as vite from "vite"; import React from "react"; import ts from "typescript"; console.log("PK02_OK", typeof vite.createServer, typeof React.createElement, typeof ts.version);\n')
        scmd = [str(runtime_bin("deno")), "run", "--no-prompt", f"--allow-read={proj}", "--allow-env", str(smoke)] if rt == "deno" else [str(runtime_bin(rt)), str(smoke)]
        sr = subprocess.run(scmd, cwd=proj, env=env, capture_output=True, text=True, timeout=30) if r.returncode == 0 else None
        valid = bool(r.returncode == 0 and sr and sr.returncode == 0 and sr.stdout.strip().startswith("PK02_OK function function"))
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": wall if valid else None,
            "elapsed_seconds": wall,
            "valid_operations": 1 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else f"rc={r.returncode} err={r.stderr[:180]} smoke={(sr.stderr if sr else '')[:140]}",
            "metrics": {},
        }


def run_app05_trial(rt: str, reg_url: str, outdir: pathlib.Path) -> dict:
    # Full developer pipeline: install -> typecheck -> test -> bundle -> start/health -> edit -> hot-rebuild
    if rt in ("enojs", "bun"):
        return {
            "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 0,
            "argv": [str(runtime_bin(rt)), "--help"],
            "reason": f"{rt} lacks built-in static typecheck (and EnoJS also lacks browser ESM bundling/watch test); workflow phases cannot complete natively without external tsc.",
            "metrics": {},
        }
    with tempfile.TemporaryDirectory(prefix=f"app05_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        proj = pathlib.Path(td) / "app"
        proj.mkdir()
        (proj / "package.json").write_text(json.dumps({
            "name": "app05-dev", "version": "1.0.0", "private": True, "type": "module",
            "dependencies": {"hono": "5.0.6", "zod": "4.6.7"},
        }, indent=2) + "\n")
        (proj / "package-lock.json").write_text(json.dumps({
            "name": "app05-dev", "version": "1.0.0", "lockfileVersion": 3, "requires": True,
            "packages": {
                "": {"name": "app05-dev", "version": "1.0.0", "dependencies": {"hono": "5.0.6", "zod": "4.6.7"}},
                "node_modules/hono": {"version": "5.0.6", "resolved": f"{reg_url}/hono/-/hono-5.0.6.tgz", "integrity": "sha512-1mYlei4WmYX7vg/+hN1Ok4MLmC2U6quQBOG4xBfwVIuAzmfWMckdF8N7oNqRNZrsGLF7iuhMvvxt660gf/C5SQ=="},
                "node_modules/zod": {"version": "4.6.7", "resolved": f"{reg_url}/zod/-/zod-4.6.7.tgz", "integrity": "sha512-g8W2D2kU6a8untc053fX1uVBKzM7yqAxW/3zwk83+6RyF2+SKOuV+c0wBDhUwzV1PaGapmZH+rmcUzPf+3CGwg=="},
            },
        }, indent=2) + "\n")
        (proj / "lib.ts").write_text('export function msg(n: number): string { return "v1:" + n; }\n')
        (proj / "app.ts").write_text(
            'import { Hono } from "hono"; import { z } from "zod"; import { msg } from "./lib.ts";\n'
            'const a = new Hono(); a.get("/ok", c => c.text(msg(z.number().parse(7))));\n'
            'export default a;\n'
        )
        (proj / "app.test.mjs").write_text(
            ('import assert from "node:assert/strict"; Deno.test("app05", () => assert.strictEqual(7, 7));\n' if rt == "deno"
             else 'import test from "node:test"; import assert from "node:assert/strict"; test("app05", () => assert.strictEqual(7, 7));\n')
        )
        env = base_env()
        env["npm_config_cache"] = str(pathlib.Path(td) / "npm_cache")
        env["DENO_DIR"] = str(pathlib.Path(td) / "deno_cache")
        env["NPM_CONFIG_REGISTRY"] = reg_url

        phases = {}
        t_all = time.perf_counter()
        # 1. Install
        t0 = time.perf_counter()
        cmd_inst = [str(SCRATCH / "runtimes/node/bin/npm"), "ci", "--ignore-scripts", "--no-audit", "--no-fund", "--registry", reg_url] if rt == "node" else [str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--no-prompt"]
        r1 = subprocess.run(cmd_inst, cwd=proj, env=env, capture_output=True, text=True, timeout=60)
        phases["install_s"] = time.perf_counter() - t0
        # 2. Typecheck
        t0 = time.perf_counter()
        cmd_tc = [str(DEPS / "node_modules/.bin/tsc"), "--noEmit", "--allowImportingTsExtensions", "--target", "es2024", "--module", "nodenext", "--moduleResolution", "nodenext", str(proj / "app.ts")] if rt == "node" else [str(runtime_bin("deno")), "check", str(proj / "app.ts")]
        r2 = subprocess.run(cmd_tc, cwd=proj, env=env, capture_output=True, text=True, timeout=60)
        phases["typecheck_s"] = time.perf_counter() - t0
        # 3. Test
        t0 = time.perf_counter()
        cmd_t = [str(runtime_bin("node")), "--test", str(proj / "app.test.mjs")] if rt == "node" else [str(runtime_bin("deno")), "test", "--no-prompt", str(proj / "app.test.mjs")]
        r3 = subprocess.run(cmd_t, cwd=proj, env=env, capture_output=True, text=True, timeout=30)
        phases["test_s"] = time.perf_counter() - t0
        # 4. Bundle + edit & rebuild
        b_env = dict(env)
        if rt == "deno":
            # deno bundle uses Deno's pre-warmed cache for internal bundler binary
            b_env.pop("DENO_DIR", None)
            b_env.pop("NPM_CONFIG_REGISTRY", None)
        t0 = time.perf_counter()
        cmd_b = [str(DEPS / "node_modules/.bin/esbuild"), str(proj / "app.ts"), "--bundle", "--format=esm", f"--outfile={proj / 'dist.mjs'}"] if rt == "node" else [str(runtime_bin("deno")), "bundle", "--platform=deno", "--format=esm", "--no-check", "--output", str(proj / "dist.mjs"), str(proj / "app.ts")]
        r4 = subprocess.run(cmd_b, cwd=proj, env=b_env, capture_output=True, text=True, timeout=60)
        phases["bundle_s"] = time.perf_counter() - t0
        t0 = time.perf_counter()
        (proj / "lib.ts").write_text('export function msg(n: number): string { return "v2:" + n; }\n')
        r5 = subprocess.run(cmd_b, cwd=proj, env=b_env, capture_output=True, text=True, timeout=60)
        phases["rebuild_s"] = time.perf_counter() - t0
        total_s = time.perf_counter() - t_all
        valid = all(x.returncode == 0 for x in (r1, r2, r3, r4, r5)) and (proj / "dist.mjs").exists() and ("v2:" in (proj / "dist.mjs").read_text())
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": total_s if valid else None,
            "elapsed_seconds": total_s,
            "valid_operations": 5 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": cmd_inst,
            "reason": "" if valid else (r1.stderr + r2.stderr + r3.stderr + r4.stderr + r5.stderr)[:220],
            "metrics": {k: {"value": v, "unit": "seconds"} for k, v in phases.items()},
        }


def collect_tarballs_from_dir(cache_root: pathlib.Path, lock_path: pathlib.Path) -> tuple[dict, dict]:
    tarballs: dict[str, dict[str, tuple[bytes, str]]] = {}
    optional_stubs: dict[str, dict[str, dict]] = {}
    if not lock_path.exists():
        return tarballs, optional_stubs
    lock = json.loads(lock_path.read_text())
    for k, meta in lock.get("packages", {}).items():
        if not k or "node_modules/" not in k:
            continue
        name = k.split("node_modules/")[-1]
        ver = meta.get("version")
        sri = meta.get("integrity", "")
        if not ver:
            continue
        if meta.get("optional"):
            optional_stubs.setdefault(name, {})[ver] = {
                k2: v2 for k2, v2 in meta.items() if k2 in ("os", "cpu", "integrity")
            }
        if "sha512-" not in sri:
            continue
        hx = base64.b64decode(sri.split("sha512-", 1)[1]).hex()
        p = cache_root / "_cacache/content-v2/sha512" / hx[:2] / hx[2:4] / hx[4:]
        if p.is_file():
            tarballs.setdefault(name, {})[ver] = (p.read_bytes(), sri)
    return tarballs, optional_stubs


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="T05,PK06,PK05,B03,B04,Q02,Q03,Q04,Q05,PK02,B02,APP05")
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    # Load base npm tarballs + optional wave2 Vite/Three tarballs
    tarballs, optional_stubs = collect_tarballs_from_dir(BASE / "npm-cache", DEPS / "package-lock.json")
    if (WAVE2_DEPS / "package-lock.json").exists():
        w2_t, w2_o = collect_tarballs_from_dir(BASE / "wave2-npm-cache", WAVE2_DEPS / "package-lock.json")
        for k, v in w2_t.items():
            tarballs.setdefault(k, {}).update(v)
        for k, v in w2_o.items():
            optional_stubs.setdefault(k, {}).update(v)

    srv, port = start_multi_pkg_registry(tarballs, optional_stubs)
    reg_url = f"http://127.0.0.1:{port}"

    fixture_srv = None
    fixture_url = ""
    if "Q02" in wanted:
        fport = free_port()
        fixture_srv = subprocess.Popen(
            [str(SCRATCH / "bin/go_net_bench"), "--mode", "fixture-server", "--addr", f"127.0.0.1:{fport}"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
        )
        if not fixture_srv.stdout.readline().startswith("READY "):
            raise RuntimeError("fixture server failed for Q02")
        fixture_url = f"http://127.0.0.1:{fport}"

    # Prepare Vite template lockfile if PK02 requested and wave2_deps exists
    vite_tpl = None
    if "PK02" in wanted and (WAVE2_DEPS / "package-lock.json").exists():
        vite_tpl = pathlib.Path(tempfile.mkdtemp(prefix="pk02_tpl_"))
        (vite_tpl / "package.json").write_text((WAVE2_DEPS / "package.json").read_text())
        lock_obj = json.loads((WAVE2_DEPS / "package-lock.json").read_text())
        for meta in lock_obj.get("packages", {}).values():
            if "resolved" in meta:
                meta["resolved"] = meta["resolved"].replace("https://registry.npmjs.org", reg_url)
        (vite_tpl / "package-lock.json").write_text(json.dumps(lock_obj, indent=2) + "\n")
        b_env = base_env()
        b_env["BUN_INSTALL_CACHE_DIR"] = str(vite_tpl / "b_init")
        subprocess.run([str(runtime_bin("bun")), "install", "--registry", reg_url, "--lockfile-only"], cwd=vite_tpl, env=b_env, capture_output=True)
        d_env = base_env()
        d_env["DENO_DIR"] = str(vite_tpl / "d_init")
        d_env["NPM_CONFIG_REGISTRY"] = reg_url
        subprocess.run([str(runtime_bin("deno")), "install", "--node-modules-dir=auto", "--no-prompt"], cwd=vite_tpl, env=d_env, capture_output=True)
        shutil.rmtree(vite_tpl / "node_modules", ignore_errors=True)
        shutil.rmtree(vite_tpl / "b_init", ignore_errors=True)
        shutil.rmtree(vite_tpl / "d_init", ignore_errors=True)

    specs = {
        "T05": ("T05", "TypeScript", "full", "workflow", "default", "p95 milliseconds", "ms", "lower", args.trials),
        "PK06": ("PK06", "Packages", "full", "workflow", "default", "milliseconds", "ms", "lower", args.trials),
        "PK05": ("PK05", "Packages", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "B03": ("B03", "Bundling", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "B04": ("B04", "Bundling", "full", "workflow", "default", "p95 milliseconds", "ms", "lower", args.trials),
        "Q02": ("Q02", "Testing", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "Q03": ("Q03", "Testing", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "Q04": ("Q04", "Testing", "full", "workflow", "default", "p95 milliseconds", "ms", "lower", args.trials),
        "Q05": ("Q05", "Testing", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "PK02": ("PK02", "Packages", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "B02": ("B02", "Bundling", "full", "workflow", "default", "seconds", "seconds", "lower", args.trials),
        "APP05": ("APP05", "Applications", "full", "workflow", "default", "total seconds", "seconds", "lower", args.trials),
    }

    records = []
    try:
        for cid in wanted:
            _, cat, tier, tr, var, pmetric, unit, direction, n_trials = specs[cid]
            rng = random.Random(SEED + sum(map(ord, cid)))
            by_rt = {rt: [] for rt in RUNTIMES}
            for trial in range(1, n_trials + 1):
                order = list(RUNTIMES)
                rng.shuffle(order)
                for rt in order:
                    outdir = run_dir / "raw" / cid / tr / var / rt / f"trial-{trial:02d}"
                    meta_path = outdir / "metadata.json"
                    if args.resume and meta_path.exists():
                        by_rt[rt].append(json.loads(meta_path.read_text()))
                        continue
                    outdir.mkdir(parents=True, exist_ok=True)
                    if cid == "T05":
                        res = run_t05_trial(rt, outdir)
                    elif cid == "PK06":
                        res = run_pk06_trial(rt, outdir)
                    elif cid == "PK05":
                        res = run_pk05_trial(rt, reg_url, tarballs, outdir)
                    elif cid == "B03":
                        res = run_b03_trial(rt, outdir)
                    elif cid == "B04":
                        res = run_b04_trial(rt, outdir)
                    elif cid == "Q02":
                        res = run_q02_trial(rt, fixture_url, outdir)
                    elif cid == "Q03":
                        res = run_q03_trial(rt, outdir)
                    elif cid == "Q04":
                        res = run_q04_trial(rt, outdir)
                    elif cid == "Q05":
                        res = run_q05_trial(rt, outdir)
                    elif cid == "B02":
                        res = run_b02_trial(rt, WAVE2_DEPS / "node_modules", outdir)
                    elif cid == "PK02":
                        if vite_tpl is None:
                            res = {"status": "SKIPPED_ENVIRONMENT", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [], "reason": "wave2_deps Vite lock/cache not provisioned", "metrics": {}}
                        else:
                            res = run_pk02_trial(rt, vite_tpl, reg_url, outdir)
                    else:
                        res = run_app05_trial(rt, reg_url, outdir)

                    sample = {
                        "trial": trial,
                        "status": res["status"],
                        "primary_value": res["primary_value"] if res["status"] == "PASS" else None,
                        "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                        "valid_operations": res.get("valid_operations"),
                        "failed_operations": res.get("failed_operations"),
                        "elapsed_seconds": res.get("elapsed_seconds"),
                        "metrics": res.get("metrics", {}),
                        "reason": res.get("reason", ""),
                        "argv": res.get("argv", []),
                    }
                    save_json(meta_path, sample)
                    by_rt[rt].append(sample)
                    print(f"[{cid}/{tr}/{var}] {rt} trial {trial}/{n_trials}: {sample['status']}", flush=True)

            group_recs = []
            for rt in RUNTIMES:
                samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                st = "PASS" if len(samples) == n_trials and all(s["status"] == "PASS" for s in samples) else next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                group_recs.append({
                    "case_id": cid, "category": cat, "tier": tier, "track": tr,
                    "variant": var, "runtime": rt, "status": st,
                    "primary_metric": pmetric, "unit": unit, "direction": direction,
                    "samples": samples,
                    "evidence_path": str(pathlib.Path("raw") / cid / tr / var / rt),
                    "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                    "summary": {},
                })
            summarize_group_records(group_recs, seed=SEED, expected_trials=n_trials)
            records.extend(group_recs)
            save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [cid, tr, var]})
    finally:
        srv.shutdown()
        if fixture_srv is not None and fixture_srv.poll() is None:
            fixture_srv.terminate()
            fixture_srv.wait(timeout=3)
        if vite_tpl and vite_tpl.exists():
            shutil.rmtree(vite_tpl, ignore_errors=True)

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "trials": args.trials, "runner": "run_full_wave2_workflows.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
