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
    percentile,
    sha256_file,
    summarize_group_records,
    validate_results_against_schema,
    write_results_csv,
)

BASE = pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH = BASE / "scratch"
DEPS = BASE / "deps"
FIXTURES = SCRATCH / "fixtures"
RUN_DEFAULT = BASE / "runs/full-wave2-20261229"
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
        tmp_root = os.environ.get("TMPDIR", "/tmp")
        rw = f"{BASE},{tmp_root},/tmp" + (f",{extra_rw}" if extra_rw else "")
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


def ensure_local_tls_ca(cert_dir: pathlib.Path) -> tuple[pathlib.Path, pathlib.Path, pathlib.Path]:
    cert_dir.mkdir(parents=True, exist_ok=True)
    ca_key = cert_dir / "ca.key"
    ca_cert = cert_dir / "ca.pem"
    srv_key = cert_dir / "srv.key"
    srv_csr = cert_dir / "srv.csr"
    srv_cert = cert_dir / "srv.pem"
    ext = cert_dir / "ext.cnf"
    if ca_cert.exists() and srv_cert.exists() and srv_key.exists():
        return ca_cert, srv_key, srv_cert
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
         "-keyout", str(ca_key), "-out", str(ca_cert), "-days", "2",
         "-subj", "/CN=EnoBenchLocalCA"],
        check=True, capture_output=True,
    )
    subprocess.run(
        ["openssl", "req", "-newkey", "rsa:2048", "-nodes",
         "-keyout", str(srv_key), "-out", str(srv_csr),
         "-subj", "/CN=127.0.0.1"],
        check=True, capture_output=True,
    )
    ext.write_text("subjectAltName=IP:127.0.0.1,DNS:localhost\nextendedKeyUsage=serverAuth\n")
    subprocess.run(
        ["openssl", "x509", "-req", "-in", str(srv_csr), "-CA", str(ca_cert),
         "-CAkey", str(ca_key), "-CAcreateserial", "-out", str(srv_cert),
         "-days", "2", "-extfile", str(ext)],
        check=True, capture_output=True,
    )
    return ca_cert, srv_key, srv_cert


def run_wave2_server_trial(
    rt: str,
    server_case: str,
    driver_case: str,
    track: str,
    conc: int,
    warmup_s: int,
    measure_s: int,
    outdir: pathlib.Path,
    ca_cert: pathlib.Path | None = None,
    srv_key: pathlib.Path | None = None,
    srv_cert: pathlib.Path | None = None,
    streams: int = 10,
) -> dict:
    port = free_port()
    srv_argv = run_js_argv(rt, DEPS / "server_wave2.mjs", "")
    env = base_env()
    env.update({
        "CASE": server_case,
        "TRACK": track,
        "PORT": str(port),
        "WORK_DIR": os.environ.get("TMPDIR", "/tmp"),
        "TLS_KEY": str(srv_key) if srv_key else "",
        "TLS_CERT": str(srv_cert) if srv_cert else "",
    })
    srv = subprocess.Popen(srv_argv, cwd=DEPS, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    marker = ""
    t_dl = time.monotonic() + 25.0
    while time.monotonic() < t_dl and srv.poll() is None:
        if select.select([srv.stdout], [], [], 0.2)[0]:
            marker = srv.stdout.readline().strip()
            if marker:
                break
    if not marker.startswith("READY "):
        if srv.poll() is None:
            srv.terminate()
            srv.wait(timeout=3)
        so, se = srv.communicate()
        (outdir / "server-stdout.txt").write_text(marker + "\n" + so)
        (outdir / "server-stderr.txt").write_text(se)
        if srv.returncode == 42 or "UNSUPPORTED_" in se:
            return {
                "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
                "valid_operations": 0, "failed_operations": 0, "argv": srv_argv,
                "reason": se.strip()[:240], "metrics": {},
            }
        return {
            "status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 1, "argv": srv_argv,
            "reason": f"server readiness failed rc={srv.returncode} err={se[:220]}", "metrics": {},
        }

    rss: list[float] = []
    stop = threading.Event()

    def watch(pid: int = srv.pid, ev: threading.Event = stop) -> None:
        while not ev.wait(0.1):
            v = proc_rss_mib(pid)
            if v is not None:
                rss.append(v)

    mon = threading.Thread(target=watch, daemon=True)
    mon.start()
    try:
        driver = str(SCRATCH / "bin/go_full_wave2")
        scheme = "https" if server_case in ("S09", "S10") else "http"
        base_url = f"{scheme}://127.0.0.1:{port}"
        common = ["--case", driver_case, "--url", base_url, "--addr", f"127.0.0.1:{port}", "--concurrency", str(conc), "--streams", str(streams)]
        if ca_cert:
            common.extend(["--ca", str(ca_cert)])
        w_ok = True
        if warmup_s > 0:
            w_res = subprocess.run([driver, *common, "--duration", str(warmup_s)], capture_output=True, text=True, timeout=warmup_s + 60)
            w_data = json.loads(w_res.stdout) if w_res.stdout.strip() else {}
            w_ok = bool(w_res.returncode == 0 and w_data.get("valid") is True)
        m_res = subprocess.run([driver, *common, "--duration", str(measure_s)], capture_output=True, text=True, timeout=measure_s + 90)
        (outdir / "driver.json").write_text(m_res.stdout)
        (outdir / "driver-stderr.txt").write_text(m_res.stderr)
        data = json.loads(m_res.stdout) if m_res.stdout.strip() else {}
        valid = bool(w_ok and m_res.returncode == 0 and data.get("valid") is True)
        status = "PASS" if valid else ("FAILED_CORRECTNESS" if m_res.returncode == 0 else "FAILED_RUNTIME")
        metrics = {"server_sampled_peak_rss_mib": {"value": max(rss) if rss else None, "unit": "MiB"}}
        for mk in ("p50_ms", "p95_ms", "p99_ms", "client_cpu_percent_of_4_cores", "total_mib"):
            if mk in data and isinstance(data[mk], (int, float)):
                unit = "MiB" if mk == "total_mib" else ("percent" if "cpu" in mk else "ms")
                metrics[mk] = {"value": float(data[mk]), "unit": unit}
        return {
            "status": status,
            "primary_value": data.get("primary_value") if valid else None,
            "elapsed_seconds": data.get("elapsed_seconds", 0.0),
            "valid_operations": data.get("valid_operations", 0),
            "failed_operations": data.get("failed_operations", 0),
            "argv": srv_argv,
            "reason": "" if valid else ("; ".join(data.get("errors", []))[:220] or m_res.stderr[:220]),
            "metrics": metrics,
        }
    except subprocess.TimeoutExpired as exc:
        return {
            "status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 1, "argv": srv_argv,
            "reason": f"driver timed out after {exc.timeout}s", "metrics": {},
        }
    finally:
        stop.set()
        mon.join(timeout=1.0)
        if srv.poll() is None:
            srv.terminate()
            try:
                srv.wait(timeout=3)
            except subprocess.TimeoutExpired:
                srv.kill()
                srv.wait()
        so, se = srv.communicate()
        (outdir / "server-stdout.txt").write_text(marker + "\n" + so)
        (outdir / "server-stderr.txt").write_text(se)


def run_i05_trial(rt: str, track: str, workdir: pathlib.Path, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"i05_{rt}_{track}_", dir=workdir) as td:
        d = pathlib.Path(td)
        target = d / "watched.txt"
        target.write_text("init\n")
        script = d / "watch.mjs"
        if track == "native" and rt == "deno":
            script.write_text(
                f'const target = {json.dumps(str(target))};\n'
                'const w = Deno.watchFs(target);\n'
                'let last = "";\n'
                'console.log("READY");\n'
                'for await (const ev of w) {\n'
                '  try {\n'
                '    const txt = Deno.readTextFileSync(target).trim();\n'
                '    if (txt && txt !== last) { last = txt; console.log("EVT " + txt); }\n'
                '    if (txt === "99") { w.close(); break; }\n'
                '  } catch {}\n'
                '}\n'
            )
        else:
            script.write_text(
                'import fs from "node:fs";\n'
                f'const target = {json.dumps(str(target))};\n'
                'let last = "";\n'
                'const w = fs.watch(target, () => {\n'
                '  try {\n'
                '    const txt = fs.readFileSync(target, "utf8").trim();\n'
                '    if (txt && txt !== last) { last = txt; console.log("EVT " + txt); }\n'
                '    if (txt === "99") { w.close(); process.exit(0); }\n'
                '  } catch {}\n'
                '});\n'
                'console.log("READY");\n'
                'setTimeout(() => { try { w.close(); } catch {} process.exit(0); }, 15000);\n'
            )
        argv = run_js_argv(rt, script, extra_rw=str(d))
        p = subprocess.Popen(argv, cwd=d, env=base_env(), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        ready = ""
        dl = time.monotonic() + 10.0
        while time.monotonic() < dl and p.poll() is None:
            if select.select([p.stdout], [], [], 0.1)[0]:
                ready = p.stdout.readline().strip()
                if ready == "READY":
                    break
        if ready != "READY":
            p.kill()
            so, se = p.communicate()
            return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 0.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": f"watch READY failed: {se[:200]}", "metrics": {}}

        write_times: dict[str, float] = {}
        delays_ms: list[float] = []
        observed: list[str] = []
        stop_read = threading.Event()

        def reader():
            while not stop_read.is_set():
                if select.select([p.stdout], [], [], 0.05)[0]:
                    line = p.stdout.readline()
                    if not line:
                        break
                    line = line.strip()
                    if line.startswith("EVT "):
                        val = line[4:].strip()
                        now_t = time.perf_counter()
                        observed.append(val)
                        if val in write_times:
                            delays_ms.append((now_t - write_times[val]) * 1000.0)

        rt_th = threading.Thread(target=reader, daemon=True)
        rt_th.start()
        t_start = time.perf_counter()
        for i in range(100):
            key = str(i)
            write_times[key] = time.perf_counter()
            target.write_text(key + "\n")
            time.sleep(0.1)
        # Allow up to 1.2s for final event delivery (e.g. EnoJS 250ms poller)
        wait_end = time.monotonic() + 1.2
        while time.monotonic() < wait_end and "99" not in observed:
            time.sleep(0.02)
        stop_read.set()
        rt_th.join(timeout=1.0)
        wall = time.perf_counter() - t_start
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=2)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        so, se = p.communicate()
        (outdir / "stdout.txt").write_text("\n".join(observed) + "\n" + so)
        (outdir / "stderr.txt").write_text(se)
        final_ok = ("99" in observed) and len(delays_ms) > 0
        p95 = percentile(delays_ms, 0.95) if delays_ms else None
        return {
            "status": "PASS" if final_ok else "FAILED_CORRECTNESS",
            "primary_value": p95 if final_ok else None,
            "elapsed_seconds": wall,
            "valid_operations": len(set(observed)),
            "failed_operations": 0 if final_ok else 1,
            "argv": argv,
            "reason": "" if final_ok else f"final edit '99' not observed; seen={len(observed)} err={se[:160]}",
            "metrics": {
                "observed_events": {"value": len(observed), "unit": "events"},
                "distinct_edits_seen": {"value": len(set(observed)), "unit": "edits"},
                "p50_ms": {"value": percentile(delays_ms, 0.50) if delays_ms else None, "unit": "ms"},
            },
        }


def run_n02_trial(rt: str, fixture_url: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"n02_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        s = pathlib.Path(td) / "n02.mjs"
        # First compute expected SHA-256 of 16 MiB deterministic payload inside test verification
        s.write_text(
            'import crypto from "node:crypto";\n'
            'import process from "node:process";\n'
            'import { performance } from "node:perf_hooks";\n'
            'const getEnv = (k, d = "") => (globalThis.Deno && !process?.versions?.eno ? Deno.env.get(k) : process.env[k]) ?? d;\n'
            'const base = getEnv("TARGET_URL");\n'
            'const exp = new Uint8Array(16 * 1024 * 1024);\n'
            'for (let i = 0; i < exp.length; i++) exp[i] = (i * 31 + 7) & 255;\n'
            'const expectedHash = crypto.createHash("sha256").update(exp).digest("hex");\n'
            '// Cancel validation check\n'
            'const ac = new AbortController();\n'
            'const rCancel = await fetch(`${base}/stream16m`, { signal: ac.signal });\n'
            'const rdCancel = rCancel.body.getReader();\n'
            'await rdCancel.read();\n'
            'ac.abort();\n'
            'try { await rdCancel.cancel(); } catch {}\n'
            '// 8 concurrent streams: 4 fast + 4 slow (~1 MiB/s paced consumer backpressure)\n'
            'let totalBytes = 0;\n'
            'let validCount = 0;\n'
            'const t0 = performance.now();\n'
            'await Promise.all(Array.from({ length: 8 }, async (_, idx) => {\n'
            '  const slow = idx % 2 === 1;\n'
            '  const resp = await fetch(`${base}/stream16m`);\n'
            '  if (resp.status !== 200) throw Error("bad status " + resp.status);\n'
            '  const reader = resp.body.getReader();\n'
            '  const h = crypto.createHash("sha256");\n'
            '  let got = 0;\n'
            '  const s0 = performance.now();\n'
            '  for (;;) {\n'
            '    const { value, done } = await reader.read();\n'
            '    if (done) break;\n'
            '    h.update(value);\n'
            '    got += value.byteLength;\n'
            '    if (slow) {\n'
            '      const targetMs = (got / (1024 * 1024)) * 1000;\n'
            '      const lag = targetMs - (performance.now() - s0);\n'
            '      if (lag > 2) await new Promise((r) => setTimeout(r, lag));\n'
            '    }\n'
            '  }\n'
            '  if (got === 16777216 && h.digest("hex") === expectedHash) {\n'
            '    totalBytes += got;\n'
            '    validCount++;\n'
            '  }\n'
            '}));\n'
            'const s = (performance.now() - t0) / 1000;\n'
            'const mib = totalBytes / 1048576;\n'
            'console.log("RESULT " + JSON.stringify({ valid: validCount === 8, operations: validCount, elapsed_seconds: s, primary_value: mib / s }));\n'
        )
        argv = run_js_argv(rt, s, "TARGET_URL", extra_rw=td)
        env = base_env()
        env["TARGET_URL"] = fixture_url
        try:
            r = subprocess.run(argv, cwd=DEPS, env=env, capture_output=True, text=True, timeout=90)
        except subprocess.TimeoutExpired:
            return {"status": "FAILED_RUNTIME", "primary_value": None, "elapsed_seconds": 90.0, "valid_operations": 0, "failed_operations": 1, "argv": argv, "reason": "N02 timed out after 90s", "metrics": {}}
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        res = None
        for line in r.stdout.splitlines():
            if line.startswith("RESULT "):
                res = json.loads(line[7:])
        valid = bool(r.returncode == 0 and res and res.get("valid") is True)
        return {
            "status": "PASS" if valid else ("FAILED_CORRECTNESS" if r.returncode == 0 else "FAILED_RUNTIME"),
            "primary_value": res.get("primary_value") if valid else None,
            "elapsed_seconds": res.get("elapsed_seconds", 0.0) if res else 0.0,
            "valid_operations": res.get("operations", 0) if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else (r.stderr or r.stdout).strip()[:220],
            "metrics": {},
        }


def run_web_worker_trial(cid: str, rt: str, var: str, outdir: pathlib.Path) -> dict:
    if rt in ("node", "enojs"):
        return {
            "status": "UNSUPPORTED", "primary_value": None, "elapsed_seconds": 0.0,
            "valid_operations": 0, "failed_operations": 0,
            "argv": [str(runtime_bin(rt)), "--help"],
            "reason": f"{rt} does not expose browser Web Worker global `new Worker(url, {{type:'module'}})` natively (uses `node:worker_threads` on portable track).",
            "metrics": {},
        }
    with tempfile.TemporaryDirectory(prefix=f"{cid}_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        d = pathlib.Path(td)
        if cid == "A05":
            workers = int(var[1:])
            (d / "worker.mjs").write_text(
                'function cpuTask(seed) {\n'
                '  let x = (seed * 2654435761) >>> 0;\n'
                '  for (let i = 0; i < 200000; i++) x = (Math.imul(x ^ (x >>> 13), 1597334677) + i) >>> 0;\n'
                '  return x;\n'
                '}\n'
                'self.onmessage = (e) => {\n'
                '  let acc = 0;\n'
                '  for (const s of e.data.seeds) acc = (acc + cpuTask(s)) >>> 0;\n'
                '  self.postMessage(acc);\n'
                '};\n'
            )
            main_s = d / "main.mjs"
            main_s.write_text(
                'import { performance } from "node:perf_hooks";\n'
                'function cpuTask(seed) {\n'
                '  let x = (seed * 2654435761) >>> 0;\n'
                '  for (let i = 0; i < 200000; i++) x = (Math.imul(x ^ (x >>> 13), 1597334677) + i) >>> 0;\n'
                '  return x;\n'
                '}\n'
                f'const workers = {workers};\n'
                'const totalTasks = 64;\n'
                'const buckets = Array.from({ length: workers }, () => []);\n'
                'for (let i = 0; i < totalTasks; i++) buckets[i % workers].push(i + 1);\n'
                'let expected = 0;\n'
                'for (let i = 0; i < totalTasks; i++) expected = (expected + cpuTask(i + 1)) >>> 0;\n'
                'const t0 = performance.now();\n'
                'const vals = await Promise.all(buckets.map((seeds) => new Promise((resolve, reject) => {\n'
                '  const w = new Worker(new URL("./worker.mjs", import.meta.url).href, { type: "module" });\n'
                '  w.onmessage = (e) => { w.terminate(); resolve(e.data); };\n'
                '  w.onerror = (e) => reject(new Error(String(e?.message || e)));\n'
                '  w.postMessage({ seeds });\n'
                '})));\n'
                'const s = (performance.now() - t0) / 1000;\n'
                'let got = 0; for (const v of vals) got = (got + v) >>> 0;\n'
                'console.log("RESULT " + JSON.stringify({ valid: got === expected, operations: totalTasks, elapsed_seconds: s, primary_value: totalTasks / s }));\n'
            )
            ops = 64
        else:
            mode = var
            (d / "worker.mjs").write_text(
                f'const mode = {json.dumps(mode)};\n'
                'self.onmessage = (e) => {\n'
                '  if (mode === "transfer") self.postMessage(e.data, [e.data]);\n'
                '  else self.postMessage(e.data);\n'
                '};\n'
            )
            main_s = d / "main.mjs"
            main_s.write_text(
                'import { performance } from "node:perf_hooks";\n'
                f'const mode = {json.dumps(mode)};\n'
                'const rounds = 1000; const size = 1048576;\n'
                'const w = new Worker(new URL("./worker.mjs", import.meta.url).href, { type: "module" });\n'
                'let ab = new ArrayBuffer(size);\n'
                'const v = new Uint8Array(ab);\n'
                'for (let i = 0; i < size; i += 4096) v[i] = (i >> 12) & 255;\n'
                'let detachedOk = true;\n'
                'const t0 = performance.now();\n'
                'for (let r = 0; r < rounds; r++) {\n'
                '  ab = await new Promise((resolve, reject) => {\n'
                '    w.onmessage = (e) => resolve(e.data);\n'
                '    w.onerror = (e) => reject(new Error(String(e?.message || e)));\n'
                '    if (mode === "transfer") { const prev = ab; w.postMessage(prev, [prev]); if (prev.byteLength !== 0) detachedOk = false; }\n'
                '    else w.postMessage(ab);\n'
                '  });\n'
                '}\n'
                'const s = (performance.now() - t0) / 1000;\n'
                'w.terminate();\n'
                'const check = new Uint8Array(ab);\n'
                'const bytesOk = ab.byteLength === size && check[0] === 0 && check[4096] === 1 && check[4096 * 255] === 255;\n'
                'console.log("RESULT " + JSON.stringify({ valid: bytesOk && (mode !== "transfer" || detachedOk), operations: rounds, elapsed_seconds: s, primary_value: (rounds * 2) / s }));\n'
            )
            ops = 1000
        argv = run_js_argv(rt, main_s, extra_rw=td)
        r = subprocess.run(argv, cwd=d, env=base_env(), capture_output=True, text=True, timeout=120)
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        res = None
        for line in r.stdout.splitlines():
            if line.startswith("RESULT "):
                res = json.loads(line[7:])
        valid = bool(r.returncode == 0 and res and res.get("valid") is True)
        return {
            "status": "PASS" if valid else ("FAILED_CORRECTNESS" if r.returncode == 0 else "FAILED_RUNTIME"),
            "primary_value": res.get("primary_value") if valid else None,
            "elapsed_seconds": res.get("elapsed_seconds", 0.0) if res else 0.0,
            "valid_operations": ops if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else (r.stderr or r.stdout).strip()[:220],
            "metrics": {},
        }


def run_a03_cpu_load_trial(rt: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"a03_cpu_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        s = pathlib.Path(td) / "a03_cpu.mjs"
        s.write_text(
            'import { performance } from "node:perf_hooks";\n'
            'const count = 10000; const lateness = []; let fired = 0;\n'
            'let cpuAcc = 0; const t0 = performance.now();\n'
            'const cpuTimer = setInterval(() => { for (let k = 0; k < 40000; k++) cpuAcc = (cpuAcc + ((k * 31) ^ (cpuAcc >>> 3))) | 0; }, 5);\n'
            'await new Promise((resolve) => {\n'
            '  for (let i = 0; i < count; i++) {\n'
            '    const delay = Math.floor((i * 1000) / count);\n'
            '    const target = t0 + delay;\n'
            '    setTimeout(() => {\n'
            '      lateness.push(Math.max(0, performance.now() - target));\n'
            '      fired++;\n'
            '      if (fired === count) resolve();\n'
            '    }, delay);\n'
            '  }\n'
            '});\n'
            'clearInterval(cpuTimer);\n'
            'const s = (performance.now() - t0) / 1000;\n'
            'lateness.sort((a, b) => a - b);\n'
            'const p99 = lateness[Math.min(lateness.length - 1, Math.ceil(lateness.length * 0.99) - 1)];\n'
            'console.log("RESULT " + JSON.stringify({ valid: fired === count && cpuAcc !== 0, operations: fired, elapsed_seconds: s, primary_value: p99 }));\n'
        )
        argv = run_js_argv(rt, s, extra_rw=td)
        r = subprocess.run(argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=120)
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        res = None
        for line in r.stdout.splitlines():
            if line.startswith("RESULT "):
                res = json.loads(line[7:])
        valid = bool(r.returncode == 0 and res and res.get("valid") is True)
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": res.get("primary_value") if valid else None,
            "elapsed_seconds": res.get("elapsed_seconds", 0.0) if res else 0.0,
            "valid_operations": 10000 if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else (r.stderr or r.stdout).strip()[:220],
            "metrics": {},
        }


def run_native_cpu_trial(cid: str, rt: str, var: str, outdir: pathlib.Path) -> dict:
    with tempfile.TemporaryDirectory(prefix=f"{cid}_nat_{rt}_", dir=os.environ.get("TMPDIR", "/tmp")) as td:
        s = pathlib.Path(td) / "cpu_nat.mjs"
        if cid == "C07":
            s.write_text(
                'import fs from "node:fs"; import path from "node:path"; import crypto from "node:crypto";\n'
                'import { performance } from "node:perf_hooks";\n'
                f'const root = {json.dumps(str(FIXTURES))}; const variant = {json.dumps(var)};\n'
                'const data = fs.readFileSync(path.join(root, "i01.bin"));\n'
                'const expected = fs.readFileSync(path.join(root, "i01.sha256"), "utf8").trim();\n'
                'const isBun = typeof Bun !== "undefined" && Bun.revision !== "eno";\n'
                'async function once() {\n'
                '  if (variant === "webcrypto") {\n'
                '    const ab = await globalThis.crypto.subtle.digest("SHA-256", data);\n'
                '    return Buffer.from(ab).toString("hex");\n'
                '  }\n'
                '  if (isBun && typeof Bun.CryptoHasher === "function") {\n'
                '    const h = new Bun.CryptoHasher("sha256");\n'
                '    if (variant === "streaming") { for (let o = 0; o < data.length; o += 65536) h.update(data.subarray(o, o + 65536)); }\n'
                '    else h.update(data);\n'
                '    return h.digest("hex");\n'
                '  }\n'
                '  const h = crypto.createHash("sha256");\n'
                '  if (variant === "streaming") { for (let o = 0; o < data.length; o += 65536) h.update(data.subarray(o, o + 65536)); }\n'
                '  else h.update(data);\n'
                '  return h.digest("hex");\n'
                '}\n'
                'for (let w = 0; w < 2; w++) await once();\n'
                'const t0 = performance.now();\n'
                'const dig = await once();\n'
                'const s = (performance.now() - t0) / 1000;\n'
                'console.log("RESULT " + JSON.stringify({ valid: dig === expected, operations: data.length, elapsed_seconds: s, primary_value: (data.length / 1048576) / s }));\n'
            )
        else:
            # C08 native: Bun.gzipSync/gunzipSync for Bun, CompressionStream/DecompressionStream for Deno, node:zlib level 6 for Node/Eno
            s.write_text(
                'import fs from "node:fs"; import path from "node:path"; import zlib from "node:zlib";\n'
                'import process from "node:process";\n'
                'import { performance } from "node:perf_hooks";\n'
                f'const root = {json.dumps(str(FIXTURES))};\n'
                'const data = fs.readFileSync(path.join(root, "c08.log"));\n'
                'const isEno = Boolean(process?.versions?.eno);\n'
                'const isBun = !isEno && typeof Bun !== "undefined" && Bun.revision !== "eno";\n'
                'const isDeno = !isEno && typeof Deno !== "undefined";\n'
                'async function once() {\n'
                '  if (isBun) {\n'
                '    const packed = Bun.gzipSync(data, { level: 6 });\n'
                '    const unpacked = Bun.gunzipSync(packed);\n'
                '    return { ok: unpacked.length === data.length && unpacked[0] === data[0] && unpacked[data.length-1] === data[data.length-1], bytes: packed.length };\n'
                '  }\n'
                '  if (isDeno) {\n'
                '    const packed = await new Response(new Blob([data]).stream().pipeThrough(new CompressionStream("gzip"))).arrayBuffer();\n'
                '    const unpacked = new Uint8Array(await new Response(new Blob([packed]).stream().pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());\n'
                '    return { ok: unpacked.length === data.length && unpacked[0] === data[0] && unpacked[data.length-1] === data[data.length-1], bytes: packed.byteLength };\n'
                '  }\n'
                '  const packed = zlib.gzipSync(data, { level: 6 });\n'
                '  const unpacked = zlib.gunzipSync(packed);\n'
                '  return { ok: unpacked.equals(data), bytes: packed.length };\n'
                '}\n'
                'for (let w = 0; w < 2; w++) await once();\n'
                'const t0 = performance.now();\n'
                'const res = await once();\n'
                'const s = (performance.now() - t0) / 1000;\n'
                'console.log("RESULT " + JSON.stringify({ valid: res.ok, operations: data.length * 2, elapsed_seconds: s, primary_value: ((data.length * 2) / 1048576) / s, compressed_bytes: res.bytes }));\n'
            )
        argv = run_js_argv(rt, s, extra_rw=td)
        r = subprocess.run(argv, cwd=DEPS, env=base_env(), capture_output=True, text=True, timeout=120)
        (outdir / "stdout.txt").write_text(r.stdout)
        (outdir / "stderr.txt").write_text(r.stderr)
        res = None
        for line in r.stdout.splitlines():
            if line.startswith("RESULT "):
                res = json.loads(line[7:])
        valid = bool(r.returncode == 0 and res and res.get("valid") is True)
        return {
            "status": "PASS" if valid else "FAILED_RUNTIME",
            "primary_value": res.get("primary_value") if valid else None,
            "elapsed_seconds": res.get("elapsed_seconds", 0.0) if res else 0.0,
            "valid_operations": res.get("operations", 0) if valid else 0,
            "failed_operations": 0 if valid else 1,
            "argv": argv,
            "reason": "" if valid else (r.stderr or r.stdout).strip()[:220],
            "metrics": {"compressed_bytes": {"value": res["compressed_bytes"], "unit": "bytes"}} if res and "compressed_bytes" in res else {},
        }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--run-dir", type=pathlib.Path, default=RUN_DEFAULT)
    ap.add_argument("--cases", default="S06,S07,S09,S10,N02,I05,W02,APP03,A05_NAT,A06_NAT,A03_CPU,C07_NAT,C08_NAT")
    ap.add_argument("--trials", type=int, default=5)
    ap.add_argument("--resume", action="store_true")
    ap.add_argument("--lock-sha256", default="PENDING_LOCK_SHA256")
    args = ap.parse_args()

    run_dir = args.run_dir
    run_dir.mkdir(parents=True, exist_ok=True)
    (run_dir / "raw").mkdir(exist_ok=True)
    wanted = [x.strip() for x in args.cases.split(",") if x.strip()]

    ca_cert, srv_key, srv_cert = ensure_local_tls_ca(SCRATCH / "tls_ca")

    fixture_srv = None
    fixture_url = ""
    if "N02" in wanted:
        port = free_port()
        fixture_srv = subprocess.Popen(
            [str(SCRATCH / "bin/go_net_bench"), "--mode", "fixture-server", "--addr", f"127.0.0.1:{port}"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1,
        )
        line = fixture_srv.stdout.readline().strip()
        if not line.startswith("READY "):
            raise RuntimeError(f"fixture server failed: {line}")
        fixture_url = f"http://127.0.0.1:{port}"

    specs = {
        "S06": ("S06", "HTTP", "full", ["native", "portable"], ["default"], "MiB/s", "MiB/s", "higher", args.trials),
        "S07": ("S07", "HTTP", "full", ["native", "portable"], ["default"], "MiB/s", "MiB/s", "higher", args.trials),
        "S09": ("S09", "HTTP", "full", ["native"], ["persistent", "new_conn"], "valid requests/s", "requests/s", "higher", args.trials),
        "S10": ("S10", "HTTP", "full", ["native"], ["c4", "c16"], "valid requests/s", "requests/s", "higher", args.trials),
        "N02": ("N02", "Networking", "full", ["portable"], ["default"], "MiB/s", "MiB/s", "higher", args.trials),
        "I05": ("I05", "Filesystem", "full", ["native", "portable"], ["default"], "p95 notification ms", "ms", "lower", args.trials),
        "W02": ("W02", "WebSocket", "full", ["native", "portable"], ["default"], "valid delivered messages/s", "messages/s", "higher", args.trials),
        "APP03": ("APP03", "Applications", "full", ["native", "portable"], ["default"], "p99 delivery latency ms", "ms", "lower", args.trials),
        "A05_NAT": ("A05", "Async", "full", ["native"], ["w1", "w2", "w4"], "tasks/s", "tasks/s", "higher", args.trials),
        "A06_NAT": ("A06", "Async", "full", ["native"], ["transfer", "clone"], "MiB/s", "MiB/s", "higher", args.trials),
        "A03_CPU": ("A03", "Async", "full", ["portable"], ["cpu_load"], "p99 lateness ms", "ms", "lower", args.trials),
        "C07_NAT": ("C07", "CPU", "full", ["native"], ["oneshot", "streaming", "webcrypto"], "MiB/s", "MiB/s", "higher", 7),
        "C08_NAT": ("C08", "CPU", "full", ["native"], ["default"], "MiB/s", "MiB/s", "higher", 7),
    }

    records = []
    try:
        for key in wanted:
            manifest_cid, cat, tier, tracks, variants, pmetric, unit, direction, n_trials = specs[key]
            for tr in tracks:
                for var in variants:
                    rng = random.Random(SEED + sum(map(ord, f"{key}:{tr}:{var}")))
                    by_rt = {rt: [] for rt in RUNTIMES}
                    for trial in range(1, n_trials + 1):
                        order = list(RUNTIMES)
                        rng.shuffle(order)
                        for rt in order:
                            outdir = run_dir / "raw" / manifest_cid / tr / var / rt / f"trial-{trial:02d}"
                            meta_path = outdir / "metadata.json"
                            if args.resume and meta_path.exists():
                                by_rt[rt].append(json.loads(meta_path.read_text()))
                                continue
                            outdir.mkdir(parents=True, exist_ok=True)
                            if key in ("S06", "S07"):
                                res = run_wave2_server_trial(rt, key, key, tr, 8, 0, 10, outdir)
                            elif key == "S09":
                                drv = "S09_PERSIST" if var == "persistent" else "S09_NEW"
                                res = run_wave2_server_trial(rt, "S09", drv, tr, 16, 3, 10, outdir, ca_cert=ca_cert, srv_key=srv_key, srv_cert=srv_cert)
                            elif key == "S10":
                                c = int(var[1:])
                                res = run_wave2_server_trial(rt, "S10", "S10", tr, c, 3, 10, outdir, ca_cert=ca_cert, srv_key=srv_key, srv_cert=srv_cert, streams=10)
                            elif key == "W02":
                                res = run_wave2_server_trial(rt, "W02", "W02", tr, 1000, 0, 5, outdir)
                            elif key == "APP03":
                                res = run_wave2_server_trial(rt, "APP03", "APP03", tr, 1000, 0, 10, outdir)
                            elif key == "I05":
                                res = run_i05_trial(rt, tr, pathlib.Path(os.environ.get("TMPDIR", "/tmp")), outdir)
                            elif key == "N02":
                                res = run_n02_trial(rt, fixture_url, outdir)
                            elif key in ("A05_NAT", "A06_NAT"):
                                res = run_web_worker_trial(manifest_cid, rt, var, outdir)
                            elif key == "A03_CPU":
                                res = run_a03_cpu_load_trial(rt, outdir)
                            else:
                                res = run_native_cpu_trial(manifest_cid, rt, var, outdir)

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
                            print(f"[{manifest_cid}/{tr}/{var}] {rt} trial {trial}/{n_trials}: {sample['status']}", flush=True)

                    group_recs = []
                    for rt in RUNTIMES:
                        samples = sorted(by_rt[rt], key=lambda x: x["trial"])
                        st = "PASS" if len(samples) == n_trials and all(s["status"] == "PASS" for s in samples) else next((s["status"] for s in samples if s["status"] != "PASS"), "INCOMPLETE")
                        group_recs.append({
                            "case_id": manifest_cid, "category": cat, "tier": tier, "track": tr,
                            "variant": var, "runtime": rt, "status": st,
                            "primary_metric": pmetric, "unit": unit, "direction": direction,
                            "samples": samples,
                            "evidence_path": str(pathlib.Path("raw") / manifest_cid / tr / var / rt),
                            "reason": next((s.get("reason", "") for s in samples if s.get("reason")), ""),
                            "summary": {},
                        })
                    summarize_group_records(group_recs, seed=SEED, expected_trials=n_trials)
                    records.extend(group_recs)
                    save_json(run_dir / "progress.json", {"completed_records": len(records), "last": [manifest_cid, tr, var]})
    finally:
        if fixture_srv is not None and fixture_srv.poll() is None:
            fixture_srv.terminate()
            fixture_srv.wait(timeout=3)

    results = {
        "schema_version": "1.0", "run_id": run_dir.name,
        "lock_sha256": args.lock_sha256 if len(args.lock_sha256) == 64 else ("0" * 64),
        "manifest_sha256": sha256_file(MANIFEST_PATH),
        "environment_path": "../../environment.json", "capabilities_path": "../../capabilities.json",
        "measurement_config": {"seed": SEED, "cases": wanted, "trials": args.trials, "runner": "run_full_wave2.py"},
        "records": records,
    }
    save_json(run_dir / "results.json", results)
    write_results_csv(records, run_dir / "results.csv")
    errs = validate_results_against_schema(results, run_dir=run_dir, require_raw_paths=True)
    print(json.dumps({"run_id": run_dir.name, "records": len(records), "schema_errors": errs}, sort_keys=True))
    return 1 if errs else 0


if __name__ == "__main__":
    raise SystemExit(main())
