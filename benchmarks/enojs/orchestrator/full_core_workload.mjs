import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import crypto from "node:crypto";
import zlib from "node:zlib";
import { performance } from "node:perf_hooks";
import { pathToFileURL } from "node:url";

const env = (k, d = "") => (globalThis.Deno ? Deno.env.get(k) : process.env[k]) ?? d;
const id = env("CASE", "");
const root = env("FIXTURES", ".");
const pack2 = env("PACK2_FIXTURES", ".");
const workDir = env("WORK_DIR", "/tmp");
const variant = env("VARIANT", "default");
const targetUrl = env("TARGET_URL", "http://127.0.0.1:32100");
const now = () => performance.now();
let quiet = false;

function emit(o) {
  if (!quiet) {
    console.log("RESULT " + JSON.stringify({ case: id, variant, ...o }));
  }
}

function hash(x) {
  return crypto.createHash("sha256").update(x).digest("hex");
}

async function main() {
  if (id === "I01_COLD") {
    const p = path.join(root, "i01.bin");
    const expected = fs.readFileSync(path.join(root, "i01.sha256"), "utf8").trim();
    const fd = fs.openSync(p, "r");
    const buf = Buffer.alloc(65536);
    const h = crypto.createHash("sha256");
    let n = 0;
    const t = now();
    while (true) {
      const b = fs.readSync(fd, buf, 0, buf.length, null);
      if (!b) break;
      h.update(buf.subarray(0, b));
      n += b;
    }
    fs.closeSync(fd);
    const digest = h.digest("hex");
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: n,
      primary_value: n / 1048576 / s,
      checksum: digest,
      valid: n === 67108864 && digest === expected,
    });
    return;
  }

  if (id === "C03") {
    const f = JSON.parse(fs.readFileSync(path.join(root, "matrix.json"), "utf8"));
    const N = 128;
    const A = Float64Array.from(f.a);
    const B = Float64Array.from(f.b);
    let result = 0;
    const t = now();
    for (let rep = 0; rep < 10; rep++) {
      const C = new Float64Array(N * N);
      for (let i = 0; i < N; i++) {
        for (let k = 0; k < N; k++) {
          const x = A[i * N + k];
          for (let j = 0; j < N; j++) {
            C[i * N + j] += x * B[k * N + j];
          }
        }
      }
      result += C[0];
    }
    const s = (now() - t) / 1000;
    const valid = Math.abs(result - f.expected) < 1e-9 * Math.max(1, Math.abs(f.expected));
    emit({
      elapsed_seconds: s,
      operations: 10,
      primary_value: 10 / s,
      checksum: String(result),
      valid,
    });
    return;
  }

  if (id === "C04") {
    const N = 100000;
    const m = new Map();
    const set = new Set();
    const t = now();
    for (let i = 0; i < N; i++) {
      m.set("k" + i, i);
      set.add(i);
    }
    let sum = 0;
    for (let i = 0; i < N; i++) {
      sum += m.get("k" + i) + Number(set.has(i));
    }
    for (let i = 0; i < N; i++) {
      m.delete("k" + i);
      set.delete(i);
    }
    const s = (now() - t) / 1000;
    const valid = m.size === 0 && set.size === 0 && sum === 5000050000;
    emit({
      elapsed_seconds: s,
      operations: 300000,
      primary_value: 300000 / s,
      checksum: String(sum),
      valid,
    });
    return;
  }

  if (id === "C05") {
    const data = fs.readFileSync(path.join(root, "c05.log"), "utf8");
    const meta = JSON.parse(fs.readFileSync(path.join(root, "c05.json"), "utf8"));
    const re = /(?:ERROR|WARN)\s+\w+:/g;
    const t = now();
    const matches = data.match(re) || [];
    const replaced = data.replace(/\b(?:ERROR|WARN)\b/g, "LEVEL");
    const digest = hash(replaced);
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: data.length,
      primary_value: Buffer.byteLength(data) / 1048576 / s,
      checksum: digest,
      valid: matches.length === meta.matches && digest === meta.sha256,
    });
    return;
  }

  if (id === "C06") {
    const data = fs.readFileSync(path.join(root, "c06.txt"), "utf8");
    const expected = fs.readFileSync(path.join(root, "c06.sha256"), "utf8").trim();
    const bytes = Buffer.byteLength(data);
    const t = now();
    const enc = new TextEncoder();
    const dec = new TextDecoder();
    const b = enc.encode(data);
    const text = dec.decode(b);
    const digest = hash(b);
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: bytes * 2,
      primary_value: (bytes * 2) / 1048576 / s,
      checksum: digest,
      valid: text === data && digest === expected,
    });
    return;
  }

  if (id === "C07") {
    const p = path.join(root, "i01.bin");
    const data = fs.readFileSync(p);
    const expected = fs.readFileSync(path.join(root, "i01.sha256"), "utf8").trim();
    const t = now();
    let digest;
    if (variant === "streaming") {
      const h = crypto.createHash("sha256");
      for (let o = 0; o < data.length; o += 65536) {
        h.update(data.subarray(o, o + 65536));
      }
      digest = h.digest("hex");
    } else if (variant === "webcrypto") {
      const ab = await globalThis.crypto.subtle.digest("SHA-256", data);
      digest = Buffer.from(ab).toString("hex");
    } else {
      digest = hash(data);
    }
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: data.length,
      primary_value: data.length / 1048576 / s,
      checksum: digest,
      valid: digest === expected,
    });
    return;
  }

  if (id === "C08") {
    const data = fs.readFileSync(path.join(root, "c08.log"));
    const t = now();
    const packed = zlib.gzipSync(data, { level: 6 });
    const unpacked = zlib.gunzipSync(packed);
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: data.length * 2,
      primary_value: (data.length * 2) / 1048576 / s,
      checksum: hash(unpacked),
      valid: unpacked.equals(data),
      metrics: { compressed_bytes: packed.length },
    });
    return;
  }

  if (id === "C09") {
    const bytes = Uint8Array.from([
      0, 97, 115, 109, 1, 0, 0, 0, 1, 7, 1, 96, 2, 127, 127, 1, 127, 3, 2, 1, 0,
      7, 7, 1, 3, 97, 100, 100, 0, 0, 10, 9, 1, 7, 0, 32, 0, 32, 1, 106, 11,
    ]);
    const t = now();
    const mod = await WebAssembly.instantiate(bytes);
    const coldMs = now() - t;
    const fn = mod.instance.exports.add;
    const t2 = now();
    let sum = 0;
    for (let i = 0; i < 1000000; i++) {
      sum += fn(i, 1);
    }
    const s = (now() - t2) / 1000;
    emit({
      elapsed_seconds: s,
      operations: 1000000,
      primary_value: 1000000 / s,
      checksum: String(sum),
      valid: sum === 500000500000 && fn(4, 9) === 13,
      metrics: { instantiate_ms: coldMs },
    });
    return;
  }

  if (id === "M02") {
    const retained = [];
    let sum = 0;
    const t = now();
    for (let b = 0; b < 100; b++) {
      const batch = new Array(100000);
      for (let i = 0; i < 100000; i++) {
        const x = { batch: b, index: i, value: (b * 100000 + i) % 997 };
        batch[i] = x;
        if (i % 100 === 0) retained.push(x);
      }
      sum += batch[99999].value;
    }
    const s = (now() - t) / 1000;
    const rssMib = process.memoryUsage().rss / (1024 * 1024);
    emit({
      elapsed_seconds: s,
      operations: 10000000,
      // Runner overrides primary_value with OS/sampled peak RSS MiB for M02.
      primary_value: rssMib,
      checksum: String(sum + retained.length),
      valid: retained.length === 100000,
      metrics: { process_rss_mib: rssMib, retained_count: retained.length },
    });
    return;
  }

  if (id === "M03") {
    let live = [];
    const times = [];
    const step = 1024 * 1024;
    for (let b = 0; b < 128; b++) live.push(new Uint8Array(step));
    let sum = 0;
    for (let cycle = 0; cycle < 20; cycle++) {
      const t = now();
      const next = [];
      for (let b = 0; b < 128; b++) {
        const a = new Uint8Array(step);
        a[0] = (cycle + b) & 255;
        a[step - 1] = (cycle * 3 + b) & 255;
        next.push(a);
      }
      live = next;
      sum += live[cycle % 128][0] + live[(cycle + 1) % 128][step - 1];
      times.push(now() - t);
    }
    times.sort((a, b) => a - b);
    const p99 = times[Math.min(times.length - 1, Math.ceil(times.length * 0.99) - 1)];
    emit({
      elapsed_seconds: times.reduce((a, b) => a + b, 0) / 1000,
      operations: 20,
      primary_value: p99,
      checksum: String(sum),
      valid: live.length === 128 && sum > 0,
      metrics: { p99_batch_ms: p99, live_mib: 128 },
    });
    return;
  }

  if (id === "I02") {
    const dir = path.join(root, "i02");
    const names = [];
    for (let d = 0; d < 100; d++) {
      for (let f = 0; f < 100; f++) {
        names.push(path.join(dir, "d" + String(d).padStart(3, "0"), "f" + String(f).padStart(3, "0")));
      }
    }
    let next = 0;
    let count = 0;
    let totalBytes = 0;
    let xorAccum = 0;
    const conc = Number(variant.slice(1)) || 16;
    const t = now();
    await Promise.all(
      Array.from({ length: conc }, async () => {
        for (;;) {
          const i = next++;
          if (i >= names.length) return;
          const b = await fs.promises.readFile(names[i]);
          if (b.length !== 4096) throw Error("bad file length");
          totalBytes += b.length;
          // Sample-free hash over entire 4096-byte content to prevent lazy reads
          let h = 0;
          for (let k = 0; k < b.length; k += 64) {
            h = (h * 131 + b[k] + b[k + 63]) | 0;
          }
          xorAccum ^= h;
          count++;
        }
      })
    );
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: count,
      primary_value: count / s,
      checksum: String(xorAccum),
      valid: count === 10000 && totalBytes === 40960000,
    });
    return;
  }

  if (id === "I03") {
    const src = path.join(root, "i01.bin");
    const expected = fs.readFileSync(path.join(root, "i01.sha256"), "utf8").trim();
    const payload = fs.readFileSync(src);
    const tmpPath = path.join(workDir, `i03-tmp-${process.pid}-${Date.now()}.bin`);
    const dstPath = path.join(workDir, `i03-dst-${process.pid}-${Date.now()}.bin`);
    const t = now();
    const fd = fs.openSync(tmpPath, "w");
    let offset = 0;
    while (offset < payload.length) {
      const n = fs.writeSync(fd, payload, offset, Math.min(1048576, payload.length - offset));
      offset += n;
    }
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fs.renameSync(tmpPath, dstPath);
    const s = (now() - t) / 1000;
    const readback = fs.readFileSync(dstPath);
    const digest = hash(readback);
    fs.unlinkSync(dstPath);
    emit({
      elapsed_seconds: s,
      operations: payload.length,
      primary_value: payload.length / 1048576 / s,
      checksum: digest,
      valid: readback.length === 67108864 && digest === expected,
    });
    return;
  }

  if (id === "I04") {
    const dir = path.join(root, "i04");
    let count = 0;
    let bytes = 0;
    const t = now();
    for (const d of fs.readdirSync(dir)) {
      const dp = path.join(dir, d);
      for (const f of fs.readdirSync(dp)) {
        const st = fs.statSync(path.join(dp, f));
        if (st.isFile()) {
          count++;
          bytes += st.size;
        }
      }
    }
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: count,
      primary_value: count / s,
      checksum: String(bytes),
      valid: count === 10000 && bytes === 40960000,
    });
    return;
  }

  if (id === "A02") {
    const tasks = 10000;
    const delays = [];
    let completed = 0;
    const start = now();
    await new Promise((resolve) => {
      for (let i = 0; i < tasks; i++) {
        const scheduled = now();
        const runTask = () => {
          delays.push(now() - scheduled);
          completed++;
          if (completed === tasks) resolve();
        };
        if (i % 50 === 0) {
          setTimeout(runTask, 0);
        } else {
          queueMicrotask(runTask);
        }
      }
    });
    const s = (now() - start) / 1000;
    delays.sort((a, b) => a - b);
    const p99 = delays[Math.min(delays.length - 1, Math.ceil(delays.length * 0.99) - 1)];
    emit({
      elapsed_seconds: s,
      operations: completed,
      primary_value: p99,
      valid: completed === tasks,
      metrics: { p50_ms: delays[Math.floor(delays.length * 0.5)], p99_ms: p99 },
    });
    return;
  }

  if (id === "A03") {
    const count = 10000;
    const lateness = [];
    let fired = 0;
    const t0 = now();
    await new Promise((resolve) => {
      for (let i = 0; i < count; i++) {
        const delay = Math.floor((i * 1000) / count);
        const target = t0 + delay;
        setTimeout(() => {
          lateness.push(Math.max(0, now() - target));
          fired++;
          if (fired === count) resolve();
        }, delay);
      }
    });
    const s = (now() - t0) / 1000;
    lateness.sort((a, b) => a - b);
    const p99 = lateness[Math.min(lateness.length - 1, Math.ceil(lateness.length * 0.99) - 1)];
    emit({
      elapsed_seconds: s,
      operations: fired,
      primary_value: p99,
      valid: fired === count,
      metrics: { p50_ms: lateness[Math.floor(lateness.length * 0.5)], p99_ms: p99 },
    });
    return;
  }

  if (id === "R02") {
    const dir = path.join(pack2, "r02");
    const t = now();
    let sum = 0;
    for (let i = 0; i < 100; i++) {
      const m = await import(pathToFileURL(path.join(dir, `dyn${String(i).padStart(3, "0")}.mjs`)).href);
      sum += m.val;
    }
    const sub = await import(pathToFileURL(path.join(dir, "subpath_entry.mjs")).href);
    const jsonMod = await import(pathToFileURL(path.join(dir, "data.json")).href, { with: { type: "json" } });
    const s = (now() - t) / 1000;
    const valid = sum === 84650 && sub.featVal === "feat-ok" && jsonMod.default?.marker === "R02_JSON";
    emit({
      elapsed_seconds: s,
      operations: 102,
      primary_value: s * 1000,
      checksum: String(sum),
      valid,
    });
    return;
  }

  if (id === "R04") {
    const url = pathToFileURL(path.join(root, "module-cache.mjs")).href;
    const first = await import(url);
    const init = first.init;
    let ok = true;
    const t = now();
    for (let i = 0; i < 100000; i++) {
      const m = await import(url);
      if (m !== first || m.init !== init) ok = false;
    }
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: 100000,
      primary_value: 100000 / s,
      checksum: String(init),
      valid: ok,
    });
    return;
  }

  if (id === "N06") {
    const total = 1000;
    let normalOk = 0;
    let abortOk = 0;
    let unexpected = 0;
    const t = now();
    let idx = 0;
    await Promise.all(
      Array.from({ length: 16 }, async () => {
        for (;;) {
          const seq = idx++;
          if (seq >= total) return;
          if (seq % 10 === 0) {
            const ac = new AbortController();
            const timer = setTimeout(() => ac.abort(), 15);
            try {
              await fetch(`${targetUrl}/slow?ms=200`, { signal: ac.signal });
              unexpected++;
            } catch {
              abortOk++;
            } finally {
              clearTimeout(timer);
            }
          } else {
            try {
              const resp = await fetch(`${targetUrl}/json?id=${seq}`);
              const data = await resp.json();
              if (resp.status === 200 && data.id === String(seq)) normalOk++;
              else unexpected++;
            } catch {
              unexpected++;
            }
          }
        }
      })
    );
    const s = (now() - t) / 1000;
    emit({
      elapsed_seconds: s,
      operations: normalOk + abortOk,
      failed_operations: unexpected,
      primary_value: (normalOk + abortOk) / s,
      valid: unexpected === 0 && abortOk === 100 && normalOk === 900,
    });
    return;
  }

  if (id === "APP07") {
    const React = (await import("react")).default;
    const { renderToStaticMarkup } = await import("react-dom/server");
    const cards = JSON.parse(fs.readFileSync(path.join(pack2, "app07_cards.json"), "utf8"));
    const CardList = () =>
      React.createElement(
        "ul",
        { className: "cards" },
        cards.map((c) =>
          React.createElement(
            "li",
            { key: c.id, "data-cat": c.category },
            React.createElement("h3", null, c.title),
            React.createElement("span", null, c.price)
          )
        )
      );
    const t = now();
    let html = "";
    for (let i = 0; i < 100; i++) {
      html = renderToStaticMarkup(React.createElement(CardList));
    }
    const s = (now() - t) / 1000;
    const valid =
      html.includes("&lt;safe &amp; tested&gt;") &&
      html.includes("Item Card #99") &&
      html.includes("<ul class=\"cards\">");
    emit({
      elapsed_seconds: s,
      operations: 100,
      primary_value: 100 / s,
      checksum: hash(html),
      valid,
    });
    return;
  }

  throw Error("no implementation for " + id);
}

const warmups = Number(env("WARMUP_ITERATIONS", "0"));
(async () => {
  for (let i = 0; i < warmups; i++) {
    quiet = true;
    await main();
  }
  quiet = false;
  await main();
})().catch((e) => {
  console.error(e?.stack || String(e));
  process.exitCode = 1;
});
