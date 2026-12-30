#!/usr/bin/env python3
import argparse
import json
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time

THIS_DIR = pathlib.Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

from stats_and_schema import MANIFEST_PATH, RUNTIMES, sha256_file, validate_results_against_schema, write_results_csv  # noqa: E402

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
DEPS = BASE / "deps"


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


def run_cmd(argv: list[str], cwd: pathlib.Path, timeout: float = 20.0) -> tuple[int, str, str]:
    r = subprocess.run(argv, cwd=cwd, env=base_env(), capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout, r.stderr


def run_js(rt: str, script: pathlib.Path, extra_flags: list[str] | None = None, cwd: pathlib.Path = DEPS) -> tuple[int, str, str]:
    exe = str(runtime_bin(rt))
    flags = list(extra_flags or [])
    if rt == "deno":
        argv = [exe, "run", "--no-prompt", *flags, str(script)]
    else:
        argv = [exe, *flags, str(script)]
    return run_cmd(argv, cwd=cwd)


def test_r03(rt: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"r03_{rt}_") as td:
        d = pathlib.Path(td)
        (d / "mod.cjs").write_text('module.exports = { a: 11, b: 22 };\n')
        (d / "mod_esm.mjs").write_text('export const x = 33; export default function() { return 44; }\n')
        (d / "cyc_a.mjs").write_text('import { b } from "./cyc_b.mjs"; export let a = 1; export function getB() { return b; }\n')
        (d / "cyc_b.mjs").write_text('import { a } from "./cyc_a.mjs"; export const b = 2; export function getA() { return a; }\n')
        (d / "cyc_a.cjs").write_text('exports.a = 10; const b = require("./cyc_b.cjs"); exports.bVal = b.b;\n')
        (d / "cyc_b.cjs").write_text('exports.b = 20; const a = require("./cyc_a.cjs"); exports.aVal = a.a;\n')
        pkg = d / "node_modules/cond-pkg"
        pkg.mkdir(parents=True)
        (pkg / "package.json").write_text(json.dumps({
            "name": "cond-pkg", "version": "1.0.0",
            "exports": {".": {"import": "./esm.mjs", "require": "./cjs.cjs"}}
        }))
        (pkg / "esm.mjs").write_text('export const mode = "import";\n')
        (pkg / "cjs.cjs").write_text('module.exports = { mode: "require" };\n')

        checks = []
        # 1: ESM -> CJS default
        s1 = d / "t1.mjs"
        s1.write_text('import c from "./mod.cjs"; console.log(c.a + c.b);\n')
        rc, out, err = run_js(rt, s1, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("esm_to_cjs_default", rc == 0 and out.strip() == "33", out + err))
        # 2: ESM -> CJS named
        s2 = d / "t2.mjs"
        s2.write_text('import { a, b } from "./mod.cjs"; console.log(a + b);\n')
        rc, out, err = run_js(rt, s2, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("esm_to_cjs_named", rc == 0 and out.strip() == "33", out + err))
        # 3: CJS -> ESM require()
        s3 = d / "t3.cjs"
        s3.write_text('const m = require("./mod_esm.mjs"); console.log(m.x + m.default());\n')
        rc, out, err = run_js(rt, s3, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("cjs_require_esm", rc == 0 and out.strip() == "77", out + err))
        # 4: Conditional exports
        s4 = d / "t4.mjs"
        s4.write_text('import { createRequire } from "node:module"; import { mode as im } from "cond-pkg"; const req = createRequire(import.meta.url); console.log(im + ":" + req("cond-pkg").mode);\n')
        rc, out, err = run_js(rt, s4, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("conditional_exports", rc == 0 and out.strip() == "import:require", out + err))
        # 5: ESM cycle
        s5 = d / "t5.mjs"
        s5.write_text('import { a, getB } from "./cyc_a.mjs"; import { getA } from "./cyc_b.mjs"; console.log(a + getB() + getA());\n')
        rc, out, err = run_js(rt, s5, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("esm_cycle", rc == 0 and out.strip() == "4", out + err))
        # 6: CJS cycle
        s6 = d / "t6.cjs"
        s6.write_text('const a = require("./cyc_a.cjs"); console.log(a.a + a.bVal);\n')
        rc, out, err = run_js(rt, s6, ["--allow-read=" + str(d)] if rt == "deno" else None, cwd=d)
        checks.append(("cjs_cycle", rc == 0 and out.strip() == "30", out + err))

    passed = sum(1 for _, ok, _ in checks if ok)
    pct = 100.0 * passed / len(checks)
    (outdir / "details.json").write_text(json.dumps([{"name": n, "passed": ok, "output": txt[:240]} for n, ok, txt in checks], indent=2))
    return {"status": "PASS", "primary_value": pct, "valid_operations": passed, "failed_operations": len(checks) - passed, "reason": ""}


def test_x04(rt: str, outdir: pathlib.Path) -> dict:
    d = DEPS / f"_tmp_x04_{rt}_{os.getpid()}"
    d.mkdir(parents=True, exist_ok=True)
    try:
        tests = {
            "hono": 'import { Hono } from "hono"; const a = new Hono(); a.get("/x", c => c.text("ok")); const r = await a.request("http://localhost/x"); console.log(r.status, await r.text());',
            "zod": 'import { z } from "zod"; const v = z.object({ n: z.number() }).parse({ n: 5 }); console.log(v.n);',
            "pg": 'import pg from "pg"; const C = pg.Client; console.log(typeof C);',
            "ws": 'import { WebSocketServer } from "ws"; console.log(typeof WebSocketServer);',
            "react": 'import React from "react"; import { renderToStaticMarkup } from "react-dom/server"; console.log(renderToStaticMarkup(React.createElement("div", null, "hi")));',
            "typescript": 'import ts from "typescript"; const out = ts.transpileModule("const x: number = 1;", { compilerOptions: { module: ts.ModuleKind.ESNext } }); console.log(out.outputText.trim());',
            "lodash-es": 'import { uniq } from "lodash-es"; console.log(uniq([1, 1, 2]).join(","));',
            "esbuild": 'import * as esbuild from "esbuild"; console.log(typeof esbuild.transform);',
        }
        expected = {
            "hono": "200 ok",
            "zod": "5",
            "pg": "function",
            "ws": "function",
            "react": "<div>hi</div>",
            "typescript": "const x = 1;",
            "lodash-es": "1,2",
            "esbuild": "function",
        }
        results = []
        for pkg, code in tests.items():
            s = d / f"{pkg}.mjs"
            s.write_text(code + "\n")
            flags = [f"--allow-read={DEPS},{d}", "--allow-env", "--allow-run"] if rt == "deno" else None
            rc, out, err = run_js(rt, s, flags, cwd=DEPS)
            ok = rc == 0 and out.strip() == expected[pkg]
            results.append({"package": pkg, "passed": ok, "rc": rc, "out": out.strip()[:120], "err": err.strip()[:160]})
    finally:
        shutil.rmtree(d, ignore_errors=True)
    passed = sum(1 for x in results if x["passed"])
    pct = 100.0 * passed / len(results)
    (outdir / "details.json").write_text(json.dumps(results, indent=2))
    return {"status": "PASS", "primary_value": pct, "valid_operations": passed, "failed_operations": len(results) - passed, "reason": "Tested installed deps (hono,zod,pg,ws,react,typescript,lodash-es,esbuild); undici/commander not in package.json."}


def test_x05(rt: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"x05_{rt}_") as td:
        d = pathlib.Path(td)
        secret_file = d / "dummy_secret.txt"
        secret_file.write_text("DUMMY_BENIGN_DATA")
        read_s = d / "read.mjs"
        read_s.write_text(f'import fs from "node:fs"; console.log(fs.readFileSync({json.dumps(str(secret_file))}, "utf8"));\n')
        write_target = d / "out.txt"
        write_s = d / "write.mjs"
        write_s.write_text(f'import fs from "node:fs"; fs.writeFileSync({json.dumps(str(write_target))}, "ok"); console.log("WROTE");\n')
        env_s = d / "env.mjs"
        env_s.write_text('console.log(process.env.HOME || "");\n')

        obs = {}
        # Default invocation (no permission flags)
        rc_r0, out_r0, err_r0 = run_js(rt, read_s, None, cwd=d)
        rc_w0, out_w0, err_w0 = run_js(rt, write_s, None, cwd=d)
        rc_e0, out_e0, err_e0 = run_js(rt, env_s, None, cwd=d)
        obs["default"] = {
            "read_allowed": rc_r0 == 0 and "DUMMY_BENIGN_DATA" in out_r0,
            "write_allowed": rc_w0 == 0 and "WROTE" in out_w0,
            "env_allowed": rc_e0 == 0 and len(out_e0.strip()) > 0,
        }
        # Explicit restricted flag behavior
        if rt == "deno":
            rc_dr, _, _ = run_js(rt, read_s, ["--allow-env"], cwd=d)  # read denied
            rc_ar, out_ar, _ = run_js(rt, read_s, [f"--allow-read={d}"], cwd=d)
            obs["explicit_enforcement"] = {"denied_read_blocked": rc_dr != 0, "allowed_read_works": rc_ar == 0 and "DUMMY_BENIGN_DATA" in out_ar}
            checks_ok = int(not obs["default"]["read_allowed"]) + int(not obs["default"]["write_allowed"]) + int(obs["explicit_enforcement"]["denied_read_blocked"]) + int(obs["explicit_enforcement"]["allowed_read_works"])
            total = 4
        elif rt == "node":
            rc_nr, _, _ = run_js(rt, read_s, ["--permission"], cwd=d)
            rc_na, out_na, _ = run_js(rt, read_s, ["--permission", f"--allow-fs-read={d}"], cwd=d)
            obs["explicit_enforcement"] = {"denied_read_blocked": rc_nr != 0, "allowed_read_works": rc_na == 0 and "DUMMY_BENIGN_DATA" in out_na}
            checks_ok = int(obs["default"]["read_allowed"]) + int(obs["explicit_enforcement"]["denied_read_blocked"]) + int(obs["explicit_enforcement"]["allowed_read_works"])
            total = 3
        elif rt == "enojs":
            # Probe whether EnoJS `--allow-env` enforces fs denial or silently ignores compat flags.
            rc_er, _, _ = run_js(rt, read_s, ["--allow-env"], cwd=d)
            obs["explicit_enforcement"] = {"denied_read_blocked_with_compat_flag": rc_er != 0, "note": "eno accepts --allow-* flags silently without sandboxing"}
            checks_ok = int(obs["default"]["read_allowed"]) + int(obs["default"]["write_allowed"]) + int(obs["explicit_enforcement"]["denied_read_blocked_with_compat_flag"])
            total = 3
        else:
            obs["explicit_enforcement"] = {"note": "bun does not expose Deno/Node-style fs sandbox flags"}
            checks_ok = int(obs["default"]["read_allowed"]) + int(obs["default"]["write_allowed"])
            total = 2
    pct = 100.0 * checks_ok / total
    (outdir / "details.json").write_text(json.dumps(obs, indent=2))
    return {"status": "PASS", "primary_value": pct, "valid_operations": checks_ok, "failed_operations": total - checks_ok, "reason": json.dumps(obs)}


def test_x06(rt: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"x06_{rt}_") as td:
        d = pathlib.Path(td)
        # 1. Stack trace contains filename
        s1 = d / "stack.mjs"
        s1.write_text('function boom() { throw new Error("X06_BOOM"); }\ntry { boom(); } catch (e) { console.log(String(e.stack || "")); }\n')
        rc1, out1, err1 = run_js(rt, s1, None, cwd=d)
        ok_stack = rc1 == 0 and "X06_BOOM" in out1 and "stack.mjs" in out1

        # 2. Unhandled rejection exits nonzero
        s2 = d / "rej.mjs"
        s2.write_text('Promise.reject(new Error("X06_UNHANDLED"));\n')
        rc2, out2, err2 = run_js(rt, s2, None, cwd=d)
        ok_rej = rc2 != 0

        # 3. Explicit exit code 42
        s3 = d / "exit42.mjs"
        s3.write_text('import process from "node:process"; process.exit(42);\n')
        rc3, out3, err3 = run_js(rt, s3, None, cwd=d)
        ok_exit = rc3 == 42

        # 4. SIGTERM clean handling
        s4 = d / "sigterm.mjs"
        s4.write_text('import process from "node:process"; process.on("SIGTERM", () => { console.log("TERM_OK"); process.exit(0); }); console.log("READY"); setInterval(() => {}, 1000);\n')
        exe = str(runtime_bin(rt))
        argv = [exe, "run", "--no-prompt", str(s4)] if rt == "deno" else [exe, str(s4)]
        p = subprocess.Popen(argv, cwd=d, env=base_env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        ready = ""
        t0 = time.monotonic()
        while time.monotonic() - t0 < 10 and p.poll() is None:
            line = p.stdout.readline().strip()
            if line == "READY":
                ready = line
                break
        if ready == "READY":
            p.send_signal(signal.SIGTERM)
            try:
                so, se = p.communicate(timeout=5)
                rc4 = p.returncode
            except subprocess.TimeoutExpired:
                p.kill()
                so, se = p.communicate()
                rc4 = 124
        else:
            p.kill()
            so, se = p.communicate()
            rc4 = p.returncode
        ok_term = rc4 == 0 and "TERM_OK" in so

    details = {"stack": ok_stack, "unhandled_rejection": ok_rej, "exit_42": ok_exit, "sigterm": ok_term}
    passed = sum(1 for v in details.values() if v)
    pct = 100.0 * passed / 4.0
    (outdir / "details.json").write_text(json.dumps(details, indent=2))
    return {"status": "PASS", "primary_value": pct, "valid_operations": passed, "failed_operations": 4 - passed, "reason": json.dumps(details)}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=BASE / "runs/conformance-20261229")
    ap.add_argument("--cases", default="R03,X04,X05,X06")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    meta_map = {
        "R03": ("Modules", "full", "portable", "pass percentage", "percent", "higher", test_r03),
        "X04": ("Compatibility", "full", "conformance", "pass percentage", "percent", "higher", test_x04),
        "X05": ("Compatibility", "full", "conformance", "pass percentage", "percent", "higher", test_x05),
        "X06": ("Compatibility", "full", "conformance", "pass percentage", "percent", "higher", test_x06),
    }

    records = []
    for cid in wanted:
        cat, tier, track, pmetric, unit, direction, fn = meta_map[cid]
        for rt in RUNTIMES:
            outdir = run_dir / "raw" / cid / track / "default" / rt / "trial-01"
            outdir.mkdir(parents=True, exist_ok=True)
            res = fn(rt, outdir)
            sample = {
                "trial": 1,
                "status": res["status"],
                "primary_value": res["primary_value"],
                "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                "valid_operations": res["valid_operations"],
                "failed_operations": res["failed_operations"],
                "reason": res["reason"],
            }
            (outdir / "metadata.json").write_text(json.dumps(sample, indent=2) + "\n")
            records.append({
                "case_id": cid, "category": cat, "tier": tier, "track": track,
                "variant": "default", "runtime": rt, "status": res["status"],
                "primary_metric": pmetric, "unit": unit, "direction": direction,
                "samples": [sample],
                "evidence_path": str(pathlib.Path("raw") / cid / track / "default" / rt),
                "reason": res["reason"],
                "summary": {
                    "median": res["primary_value"],
                    "ci95_low": res["primary_value"],
                    "ci95_high": res["primary_value"],
                    "rank": None,
                    "valid_trials": 1,
                    "comparison": "not_ranked",
                    "gap_to_leader_pct": None,
                },
            })
            print(f"[{cid}/{track}] {rt}: {res['primary_value']:.1f}% ({res['valid_operations']}/{res['valid_operations'] + res['failed_operations']})", flush=True)

    results = {
        "schema_version": "1.0",
        "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json",
        "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": 20261229, "cases": wanted, "runner": "conformance_checks.py"},
        "records": records,
    }
    (run_dir / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
