#!/usr/bin/env python3
import argparse
import hashlib
import json
import math
import os
import pathlib
import random
import select
import shutil
import socket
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
FIXTURES = SCRATCH / "fixtures"
PACK2 = SCRATCH / "pack2"
DEPS = BASE / "deps"
RUN_DEFAULT = BASE / "runs/full-apps-workers-20261229"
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


def run_js_argv(rt: str, script: pathlib.Path, allow_env: str = "", extra_rw: str = "") -> list[str]:
    exe = str(runtime_bin(rt))
    if rt == "deno":
        rw = f"{BASE},/tmp" + (f",{extra_rw}" if extra_rw else "")
        argv = [
            exe, "run", "--no-prompt",
            f"--allow-read={rw}", f"--allow-write={rw}",
            "--allow-net=127.0.0.1", "--no-check",
        ]
        argv.append(f"--allow-env={allow_env}" if allow_env else "--allow-env")
        argv.append(str(script))
        return argv
    return [exe, str(script)]


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def proc_rss_mib(pid: int) -> float | None:
    try:
        pages = int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / (1024 * 1024)
    except Exception:
        return None


def save_json(path: pathlib.Path, obj: object) -> None:
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n")


def run_a04(rt: str, track: str, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    # 30 independent processes; each measures 1 worker startup + ready + terminate.
    script = workdir / f"a04_{track}.mjs"
    if track == "native":
        # Web Worker API
        worker_file = workdir / "a04_web_worker.mjs"
        worker_file.write_text('self.onmessage = (e) => self.postMessage("READY:" + e.data);\n')
        script.write_text(
            f'import process from "node:process";\n'
            f'import {{ performance }} from "node:perf_hooks";\n'
            f'if (typeof Worker === "undefined") {{ console.log("RESULT " + JSON.stringify({{status:"UNSUPPORTED",reason:"Web Worker unavailable"}})); process.exit(0); }}\n'
            f'const t0 = performance.now();\n'
            f'const w = new Worker(new URL("./a04_web_worker.mjs", import.meta.url).href, {{ type: "module" }});\n'
            f'await new Promise((resolve, reject) => {{\n'
            f'  w.onmessage = (e) => {{ if (e.data === "READY:ping") resolve(); else reject(new Error("bad reply")); }};\n'
            f'  w.onerror = (e) => reject(new Error(String(e?.message || e)));\n'
            f'  w.postMessage("ping");\n'
            f'}});\n'
            f'await w.terminate();\n'
            f'const ms = performance.now() - t0;\n'
            f'console.log("RESULT " + JSON.stringify({{valid:true,primary_value:ms,elapsed_seconds:ms/1000}}));\n'
        )
    else:
        script.write_text(
            'import { Worker, isMainThread, parentPort } from "node:worker_threads";\n'
            'import { fileURLToPath } from "node:url";\n'
            'import { performance } from "node:perf_hooks";\n'
            'if (!isMainThread) {\n'
            '  parentPort.on("message", (m) => parentPort.postMessage("READY:" + m));\n'
            '} else {\n'
            '  const t0 = performance.now();\n'
            '  const w = new Worker(fileURLToPath(import.meta.url));\n'
            '  await new Promise((resolve, reject) => {\n'
            '    w.on("message", (m) => { if (m === "READY:ping") resolve(); else reject(new Error("bad")); });\n'
            '    w.on("error", reject);\n'
            '    w.postMessage("ping");\n'
            '  });\n'
            '  await w.terminate();\n'
            '  const ms = performance.now() - t0;\n'
            '  console.log("RESULT " + JSON.stringify({valid:true,primary_value:ms,elapsed_seconds:ms/1000}));\n'
            '}\n'
        )
    argv = run_js_argv(rt, script, extra_rw=str(workdir))
    samples_ms = []
    for _ in range(30):
        r = subprocess.run(argv, cwd=workdir, env=base_env(), capture_output=True, text=True, timeout=30)
        res = None
        for line in r.stdout.splitlines():
            if line.startswith("RESULT "):
                res = json.loads(line[7:])
        if res and res.get("status") == "UNSUPPORTED":
            return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": argv, "reason": res.get("reason", ""), "metrics": {}}
        if r.returncode != 0 or not res or not res.get("valid"):
            (outdir / "stderr.txt").write_text(r.stderr)
            (outdir / "stdout.txt").write_text(r.stdout)
            low = (r.stdout + r.stderr).lower()
            st = "UNSUPPORTED" if ("not implemented" in low or "unsupported" in low or "not supported" in low) else "FAILED_RUNTIME"
            return {"status": st, "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": len(samples_ms), "failed_operations": 1, "argv": argv, "reason": (r.stderr or r.stdout).strip()[:240], "metrics": {}}
        samples_ms.append(float(res["primary_value"]))
    med = sorted(samples_ms)[15]
    return {"status": "PASS", "primary_value": med, "elapsed_seconds": sum(samples_ms) / 1000.0, "valid_operations": 30, "failed_operations": 0, "argv": argv, "reason": "", "metrics": {}}


def run_a05(rt: str, workers: int, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    script = workdir / "a05.mjs"
    script.write_text(
        'import process from "node:process";\n'
        'import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";\n'
        'import { fileURLToPath } from "node:url";\n'
        'import { performance } from "node:perf_hooks";\n'
        'function cpuTask(seed) {\n'
        '  let x = (seed * 2654435761) >>> 0;\n'
        '  for (let i = 0; i < 200000; i++) { x = (Math.imul(x ^ (x >>> 13), 1597334677) + i) >>> 0; }\n'
        '  return x;\n'
        '}\n'
        'if (!isMainThread) {\n'
        '  let acc = 0;\n'
        '  for (const s of workerData.seeds) acc = (acc + cpuTask(s)) >>> 0;\n'
        '  parentPort.postMessage(acc);\n'
        '} else {\n'
        '  const workers = Number(process.env.WORKERS || "1");\n'
        '  const totalTasks = 64;\n'
        '  const buckets = Array.from({ length: workers }, () => []);\n'
        '  for (let i = 0; i < totalTasks; i++) buckets[i % workers].push(i + 1);\n'
        '  let expected = 0;\n'
        '  for (let i = 0; i < totalTasks; i++) expected = (expected + cpuTask(i + 1)) >>> 0;\n'
        '  const t0 = performance.now();\n'
        '  const vals = await Promise.all(buckets.map((seeds) => new Promise((resolve, reject) => {\n'
        '    const w = new Worker(fileURLToPath(import.meta.url), { workerData: { seeds } });\n'
        '    w.on("message", resolve);\n'
        '    w.on("error", reject);\n'
        '  })));\n'
        '  const s = (performance.now() - t0) / 1000;\n'
        '  let got = 0;\n'
        '  for (const v of vals) got = (got + v) >>> 0;\n'
        '  console.log("RESULT " + JSON.stringify({valid: got === expected, operations: totalTasks, elapsed_seconds: s, primary_value: totalTasks / s}));\n'
        '}\n'
    )
    argv = run_js_argv(rt, script, "WORKERS", extra_rw=str(workdir))
    env = base_env()
    env["WORKERS"] = str(workers)
    r = subprocess.run(argv, cwd=workdir, env=env, capture_output=True, text=True, timeout=120)
    (outdir / "stdout.txt").write_text(r.stdout)
    (outdir / "stderr.txt").write_text(r.stderr)
    res = None
    for line in r.stdout.splitlines():
        if line.startswith("RESULT "):
            res = json.loads(line[7:])
    if r.returncode != 0 or not res or not res.get("valid"):
        low = (r.stdout + "\n" + r.stderr).lower()
        st = (
            "UNSUPPORTED"
            if ("not implemented" in low or "unsupported" in low or "not supported" in low)
            else ("FAILED_RUNTIME" if r.returncode != 0 else "FAILED_CORRECTNESS")
        )
        return {"status": st, "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": (r.stderr or r.stdout).strip()[:240], "metrics": {}}
    return {"status": "PASS", "primary_value": res["primary_value"], "elapsed_seconds": res["elapsed_seconds"], "valid_operations": res["operations"], "failed_operations": 0, "argv": argv, "reason": "", "metrics": {}}


def run_a06(rt: str, mode: str, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    # 1 MiB ArrayBuffer round trips (transfer vs clone)
    script = workdir / "a06.mjs"
    script.write_text(
        'import process from "node:process";\n'
        'import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";\n'
        'import { fileURLToPath } from "node:url";\n'
        'import { performance } from "node:perf_hooks";\n'
        'if (!isMainThread) {\n'
        '  const mode = workerData.mode;\n'
        '  parentPort.on("message", (ab) => {\n'
        '    if (ab === null) { parentPort.close?.(); return; }\n'
        '    if (mode === "transfer") parentPort.postMessage(ab, [ab]);\n'
        '    else parentPort.postMessage(ab);\n'
        '  });\n'
        '} else {\n'
        '  const mode = process.env.MODE || "transfer";\n'
        '  const rounds = 1000;\n'
        '  const size = 1048576;\n'
        '  const w = new Worker(fileURLToPath(import.meta.url), { workerData: { mode } });\n'
        '  let ab = new ArrayBuffer(size);\n'
        '  const view = new Uint8Array(ab);\n'
        '  for (let i = 0; i < size; i += 4096) view[i] = (i >> 12) & 255;\n'
        '  let detachedOk = true;\n'
        '  const t0 = performance.now();\n'
        '  for (let r = 0; r < rounds; r++) {\n'
        '    ab = await new Promise((resolve, reject) => {\n'
        '      w.once("message", resolve);\n'
        '      w.once("error", reject);\n'
        '      if (mode === "transfer") {\n'
        '        const prev = ab;\n'
        '        w.postMessage(prev, [prev]);\n'
        '        if (prev.byteLength !== 0) detachedOk = false;\n'
        '      } else {\n'
        '        w.postMessage(ab);\n'
        '      }\n'
        '    });\n'
        '  }\n'
        '  const s = (performance.now() - t0) / 1000;\n'
        '  const check = new Uint8Array(ab);\n'
        '  let bytesOk = ab.byteLength === size && check[0] === 0 && check[4096] === 1 && check[4096 * 255] === 255;\n'
        '  await w.terminate();\n'
        '  console.log("RESULT " + JSON.stringify({valid: bytesOk && (mode !== "transfer" || detachedOk), detachedOk, elapsed_seconds: s, operations: rounds, primary_value: (rounds * 2) / s}));\n'
        '}\n'
    )
    argv = run_js_argv(rt, script, "MODE", extra_rw=str(workdir))
    env = base_env()
    env["MODE"] = mode
    r = subprocess.run(argv, cwd=workdir, env=env, capture_output=True, text=True, timeout=120)
    (outdir / "stdout.txt").write_text(r.stdout)
    (outdir / "stderr.txt").write_text(r.stderr)
    res = None
    for line in r.stdout.splitlines():
        if line.startswith("RESULT "):
            res = json.loads(line[7:])
    if r.returncode != 0 or not res:
        low = (r.stdout + "\n" + r.stderr).lower()
        st = (
            "UNSUPPORTED"
            if ("not implemented" in low or "unsupported" in low or "not supported" in low)
            else "FAILED_RUNTIME"
        )
        return {"status": st, "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": (r.stderr or r.stdout).strip()[:240], "metrics": {}}
    if not res.get("valid"):
        return {"status": "FAILED_CORRECTNESS", "primary_value": None, "elapsed_seconds": res["elapsed_seconds"], "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": f"detachment/checksum failed (detachedOk={res.get('detachedOk')})", "metrics": {}}
    return {"status": "PASS", "primary_value": res["primary_value"], "elapsed_seconds": res["elapsed_seconds"], "valid_operations": res["operations"], "failed_operations": 0, "argv": argv, "reason": "", "metrics": {}}


def run_app04(rt: str, jsonl_path: pathlib.Path, expected_digest: str, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    script = workdir / "app04.mjs"
    out_summary = workdir / f"summary_{rt}.json"
    script.write_text(
        'import fs from "node:fs";\n'
        'import process from "node:process";\n'
        'import readline from "node:readline";\n'
        'import crypto from "node:crypto";\n'
        'import { performance } from "node:perf_hooks";\n'
        'const inFile = process.env.IN_FILE;\n'
        'const outFile = process.env.OUT_FILE;\n'
        'const t0 = performance.now();\n'
        'const groups = new Array(100).fill(0).map((_, c) => ({ category: c, count: 0, total: 0 }));\n'
        'let count = 0;\n'
        'const rl = readline.createInterface({ input: fs.createReadStream(inFile, { encoding: "utf8" }), crlfDelay: Infinity });\n'
        'for await (const line of rl) {\n'
        '  if (!line) continue;\n'
        '  const obj = JSON.parse(line);\n'
        '  if (typeof obj.id !== "number" || typeof obj.cat !== "number" || typeof obj.val !== "number") throw Error("invalid row");\n'
        '  const g = groups[obj.cat];\n'
        '  g.count++;\n'
        '  g.total += obj.val;\n'
        '  count++;\n'
        '}\n'
        'groups.sort((a, b) => b.total - a.total || a.category - b.category);\n'
        'const payload = JSON.stringify({ count, groups });\n'
        'fs.writeFileSync(outFile, payload);\n'
        'const s = (performance.now() - t0) / 1000;\n'
        'const digest = crypto.createHash("sha256").update(payload).digest("hex");\n'
        'console.log("RESULT " + JSON.stringify({ elapsed_seconds: s, operations: count, digest, primary_value: s }));\n'
    )
    argv = run_js_argv(rt, script, "IN_FILE,OUT_FILE", extra_rw=str(workdir))
    env = base_env()
    env.update({"IN_FILE": str(jsonl_path), "OUT_FILE": str(out_summary)})
    t0 = time.perf_counter()
    p = subprocess.Popen(argv, cwd=workdir, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    rss = []
    stop = threading.Event()
    def watch():
        while not stop.wait(0.05):
            v = proc_rss_mib(p.pid)
            if v is not None:
                rss.append(v)
    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    timed_out = False
    try:
        out, err = p.communicate(timeout=240)
    except subprocess.TimeoutExpired:
        timed_out = True
        p.kill()
        out, err = p.communicate()
    finally:
        stop.set()
        mon.join(timeout=1.0)
    wall = time.perf_counter() - t0
    (outdir / "stdout.txt").write_text(out)
    (outdir / "stderr.txt").write_text(err)
    if out_summary.exists():
        out_summary.unlink()
    if timed_out:
        return {
            "status": "FAILED_RUNTIME",
            "primary_value": None,
            "elapsed_seconds": wall,
            "valid_operations": 0,
            "failed_operations": 1,
            "argv": argv,
            "reason": "APP04 timed out after 240 seconds",
            "metrics": {"sampled_peak_rss_mib": {"value": max(rss), "unit": "MiB"}} if rss else {},
        }
    res = None
    for line in out.splitlines():
        if line.startswith("RESULT "):
            res = json.loads(line[7:])
    valid = bool(p.returncode == 0 and res and res.get("digest") == expected_digest)
    return {
        "status": "PASS" if valid else ("FAILED_CORRECTNESS" if p.returncode == 0 else "FAILED_RUNTIME"),
        "primary_value": res["primary_value"] if valid else None,
        "elapsed_seconds": res.get("elapsed_seconds", wall) if res else wall,
        "valid_operations": res.get("operations", 0) if valid else 0,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"rc={p.returncode} err={err[:200]}",
        "metrics": {"sampled_peak_rss_mib": {"value": max(rss), "unit": "MiB"}} if rss else {},
    }


def run_app06(rt: str, downstream_url: str, outdir: pathlib.Path) -> dict:
    port = free_port()
    srv_argv = run_js_argv(rt, DEPS / "server_v2.mjs", "CASE,TRACK,PORT,PRODUCTS_FILE,DOWNSTREAM_URL")
    env = base_env()
    env.update({
        "CASE": "APP06", "TRACK": "portable", "PORT": str(port),
        "PRODUCTS_FILE": str(FIXTURES / "products.json"), "DOWNSTREAM_URL": downstream_url,
    })
    srv = subprocess.Popen(srv_argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    t_dl = time.monotonic() + 20.0
    while time.monotonic() < t_dl and srv.poll() is None:
        if select.select([srv.stdout], [], [], 0.2)[0]:
            marker = srv.stdout.readline().strip()
            if marker:
                break
    if not marker.startswith("READY "):
        if srv.poll() is None:
            srv.terminate(); srv.wait(timeout=3)
        return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": srv_argv, "reason": "APP06 readiness failed", "metrics": {}}
    try:
        driver = str(SCRATCH / "bin/go_http_full")
        subprocess.run([driver, "--case", "APP06", "--concurrency", "16", "--duration", "3", "--url", f"http://127.0.0.1:{port}"], capture_output=True, text=True, timeout=30)
        m = subprocess.run([driver, "--case", "APP06", "--concurrency", "16", "--duration", "10", "--url", f"http://127.0.0.1:{port}"], capture_output=True, text=True, timeout=45)
        (outdir / "driver.json").write_text(m.stdout)
        data = json.loads(m.stdout) if m.stdout.strip() else {}
        valid = bool(m.returncode == 0 and data.get("valid") is True)
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": srv_argv,
            "reason": "" if valid else "; ".join(data.get("errors", []))[:220],
            "metrics": {"p99_ms": {"value": data.get("p99_ms"), "unit": "ms"}},
        }
    finally:
        if srv.poll() is None:
            srv.terminate(); srv.wait(timeout=3)


def run_t03(rt: str, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    # 500-file TS graph with 10 intentional type errors
    t03_dir = workdir / "t03_graph"
    if not t03_dir.exists():
        t03_dir.mkdir(parents=True)
        imps = []
        for i in range(499):
            err_line = f'export const bad{i:03d}: number = "err_{i}";\n' if i < 10 else f'export const ok{i:03d}: number = {i};\n'
            (t03_dir / f"m{i:03d}.ts").write_text(err_line)
            imps.append(f'import "./m{i:03d}.ts";')
        (t03_dir / "entry.ts").write_text("\n".join(imps) + "\n")
    if rt == "node":
        argv = [str(DEPS / "node_modules/.bin/tsc"), "--noEmit", "--allowImportingTsExtensions", "--target", "es2024", "--module", "nodenext", "--moduleResolution", "nodenext", str(t03_dir / "entry.ts")]
    elif rt == "deno":
        argv = [str(runtime_bin("deno")), "check", str(t03_dir / "entry.ts")]
    else:
        return {"status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 0, "argv": [str(runtime_bin(rt)), "--help"], "reason": f"{rt} strips TypeScript types at load time without built-in static type checking (workflow requires external tsc).", "metrics": {}}
    t0 = time.perf_counter()
    r = subprocess.run(argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=180)
    wall = time.perf_counter() - t0
    (outdir / "stdout.txt").write_text(r.stdout)
    (outdir / "stderr.txt").write_text(r.stderr)
    comb = r.stdout + "\n" + r.stderr
    err_count = comb.count("TS2322")
    valid = r.returncode != 0 and err_count >= 10
    return {
        "status": "PASS" if valid else "FAILED_CORRECTNESS",
        "primary_value": wall * 1000.0 if valid else None,
        "elapsed_seconds": wall,
        "valid_operations": err_count,
        "failed_operations": 0 if valid else 1,
        "argv": argv,
        "reason": "" if valid else f"expected 10 TS2322 errors, saw {err_count}",
        "metrics": {},
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="A04,A05,A06,T03,APP04,APP06")
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    with tempfile.TemporaryDirectory(prefix="full_apps_workers_") as td:
        workdir = pathlib.Path(td)
        jsonl_path = workdir / "app04_100m.jsonl"
        expected_digest = ""
        if "APP04" in wanted:
            # Build 100 MiB JSONL outside timed trials and compute exact Python oracle digest
            groups = [{"category": c, "count": 0, "total": 0} for c in range(100)]
            count = 0
            target_bytes = 100 * 1024 * 1024
            written = 0
            with jsonl_path.open("wb") as jf:
                i = 0
                while written < target_bytes:
                    cat = i % 100
                    val = (i * 37 + 13) % 10000
                    line = f'{{"id":{i},"cat":{cat},"val":{val},"tag":"row-{cat:02d}"}}\n'.encode()
                    jf.write(line)
                    written += len(line)
                    groups[cat]["count"] += 1
                    groups[cat]["total"] += val
                    count += 1
                    i += 1
            groups.sort(key=lambda g: (-g["total"], g["category"]))
            expected_digest = hashlib.sha256(json.dumps({"count": count, "groups": groups}, separators=(",", ":")).encode()).hexdigest()

        fixture_srv = None
        downstream_url = ""
        if "APP06" in wanted:
            port = free_port()
            fixture_srv = subprocess.Popen(
                [str(SCRATCH / "bin/go_net_bench"), "--mode", "fixture-server", "--addr", f"127.0.0.1:{port}"],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
            )
            line = fixture_srv.stdout.readline().strip()
            if not line.startswith("READY "):
                raise RuntimeError(f"fixture server failed: {line}")
            downstream_url = f"http://127.0.0.1:{port}"

        specs = {
            "A04": ("Async", "full", ["native", "portable"], ["default"], "milliseconds", "milliseconds", "lower", 1),
            "A05": ("Async", "full", ["portable"], ["w1", "w2", "w4"], "tasks/s", "tasks/s", "higher", args.trials),
            "A06": ("Async", "full", ["portable"], ["transfer", "clone"], "MiB/s", "MiB/s", "higher", args.trials),
            "T03": ("TypeScript", "full", ["workflow"], ["default"], "milliseconds", "milliseconds", "lower", args.trials),
            "APP04": ("Applications", "full", ["portable"], ["default"], "seconds", "seconds", "lower", 3),
            "APP06": ("Applications", "full", ["portable"], ["default"], "valid requests/s", "requests/s", "higher", args.trials),
        }

        records = []
        try:
            for cid in wanted:
                cat, tier, tracks, variants, pmetric, unit, direction, n_trials = specs[cid]
                for tr in tracks:
                    for var in variants:
                        rng = random.Random(SEED + sum(map(ord, f"{cid}:{tr}:{var}")))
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
                                if cid == "A04":
                                    res = run_a04(rt, tr, workdir, outdir)
                                elif cid == "A05":
                                    res = run_a05(rt, int(var[1:]), workdir, outdir)
                                elif cid == "A06":
                                    res = run_a06(rt, var, workdir, outdir)
                                elif cid == "T03":
                                    res = run_t03(rt, workdir, outdir)
                                elif cid == "APP04":
                                    res = run_app04(rt, jsonl_path, expected_digest, workdir, outdir)
                                elif cid == "APP06":
                                    res = run_app06(rt, downstream_url, outdir)
                                else:
                                    raise RuntimeError(cid)
                                sample = {
                                    "trial": trial, "status": res["status"],
                                    "primary_value": res["primary_value"] if res["status"] == "PASS" else None,
                                    "raw_path": str(outdir.relative_to(run_dir).as_posix()),
                                    "valid_operations": res["valid_operations"],
                                    "failed_operations": res["failed_operations"],
                                    "elapsed_seconds": res["elapsed_seconds"],
                                    "metrics": res["metrics"],
                                    "reason": res["reason"], "argv": res["argv"],
                                }
                                save_json(outdir / "metadata.json", sample)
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
        finally:
            if fixture_srv is not None and fixture_srv.poll() is None:
                fixture_srv.terminate(); fixture_srv.wait(timeout=3)

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "runner": "run_workers_and_apps.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
