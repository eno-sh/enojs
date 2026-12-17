import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const ENO_BIN = "/home/amanm/Project/runtime/eno/target/release/eno";
const ENO_ENV = {
  ...process.env,
  LD_LIBRARY_PATH: "/home/amanm/Project/runtime/eno/target/debug",
};
const BUN_BIN = "/home/amanm/.bun/bin/bun";
const DENO_BIN = "/home/amanm/.vfox/cache/deno/v-2.9.9/deno-2.9.9/deno";
const NODE_BIN = "/usr/bin/node";

const RUNTIMES = [
  { name: "Eno", bin: ENO_BIN, env: ENO_ENV },
  { name: "Bun", bin: BUN_BIN, env: process.env },
  { name: "Deno", bin: DENO_BIN, env: process.env },
  { name: "Node.js", bin: NODE_BIN, env: process.env },
];

function stats(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  const median =
    sorted.length % 2 === 0 ? (sorted[mid - 1] + sorted[mid]) / 2 : sorted[mid];
  const min = sorted[0];
  const p95 = sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))];
  return { min, median, p95 };
}

function measureCmd(bin, args, env, runs = 15, warmup = 2) {
  for (let i = 0; i < warmup; i++) {
    execFileSync(bin, args, { env, stdio: "ignore" });
  }
  const times = [];
  for (let i = 0; i < runs; i++) {
    const t0 = process.hrtime.bigint();
    execFileSync(bin, args, { env, stdio: "ignore" });
    const t1 = process.hrtime.bigint();
    times.push(Number(t1 - t0) / 1e6);
  }
  return stats(times);
}

function runJsonScript(bin, args, env) {
  const out = execFileSync(bin, args, { env, encoding: "utf8" });
  const lines = out.trim().split("\n");
  return JSON.parse(lines[lines.length - 1]);
}

async function benchHttp(rt, serverFile, totalReqs = 1000, concurrency = 16) {
  const port = 18000 + Math.floor(Math.random() * 10000);
  let args;
  if (rt.name === "Deno") {
    args = ["run", "--allow-net", serverFile, String(port)];
  } else {
    args = [serverFile, String(port)];
  }
  const child = spawn(rt.bin, args, { env: rt.env, stdio: ["ignore", "pipe", "pipe"] });

  try {
    await new Promise((resolve, reject) => {
      let buf = "";
      const timer = setTimeout(() => reject(new Error(`${rt.name} HTTP server timeout`)), 8000);
      child.stdout.on("data", (d) => {
        buf += d.toString();
        if (buf.includes("READY")) {
          clearTimeout(timer);
          resolve();
        }
      });
      child.stderr.on("data", (d) => {
        buf += d.toString();
      });
      child.on("exit", (code) => {
        clearTimeout(timer);
        reject(new Error(`${rt.name} exited early (${code}): ${buf}`));
      });
    });

    const url = `http://127.0.0.1:${port}/`;
    // Warmup
    for (let i = 0; i < 20; i++) {
      const r = await fetch(url);
      await r.text();
    }

    const t0 = process.hrtime.bigint();
    let completed = 0;
    async function worker() {
      while (completed < totalReqs) {
        const idx = completed++;
        if (idx >= totalReqs) break;
        const r = await fetch(url);
        await r.text();
      }
    }
    await Promise.all(Array.from({ length: concurrency }, () => worker()));
    const elapsedMs = Number(process.hrtime.bigint() - t0) / 1e6;
    const rps = (totalReqs / elapsedMs) * 1000;
    return { totalReqs, concurrency, elapsedMs, rps };
  } finally {
    child.kill("SIGKILL");
  }
}

async function main() {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "eno-bench-"));
  const results = { meta: {}, startup: {}, ts: {}, compute: {}, json: {}, crypto: {}, io: {}, http: {}, router: {} };

  try {
    // Metadata
    results.meta = {
      arch: os.arch(),
      platform: os.platform(),
      cpus: os.cpus().length,
      cpuModel: os.cpus()[0]?.model || "ARM64",
      totalMemGb: (os.totalmem() / 1024 ** 3).toFixed(2),
      versions: {
        Eno: execFileSync(ENO_BIN, ["--version"], { env: ENO_ENV, encoding: "utf8" }).trim(),
        Bun: execFileSync(BUN_BIN, ["--version"], { encoding: "utf8" }).trim(),
        Deno: execFileSync(DENO_BIN, ["--version"], { encoding: "utf8" }).split("\n")[0].trim(),
        "Node.js": execFileSync(NODE_BIN, ["--version"], { encoding: "utf8" }).trim(),
      },
    };

    // 1. Cold Startup
    console.error("[1/8] Cold startup...");
    results.startup.Eno = measureCmd(ENO_BIN, ["-e", "1+1"], ENO_ENV);
    results.startup.Bun = measureCmd(BUN_BIN, ["-e", "1+1"], process.env);
    results.startup.Deno = measureCmd(DENO_BIN, ["eval", "1+1"], process.env);
    results.startup["Node.js"] = measureCmd(NODE_BIN, ["-e", "1+1"], process.env);

    // 2. TypeScript Cold Execution
    console.error("[2/8] TypeScript cold execution...");
    const tsFile = path.join(tmpDir, "sample.ts");
    fs.writeFileSync(
      tsFile,
      `interface User { id: number; name: string; roles: string[]; }\n` +
        `function greet<T extends User>(u: T): string { return u.name + ":" + u.roles.length; }\n` +
        `const users: User[] = Array.from({ length: 100 }, (_, i) => ({ id: i, name: "u" + i, roles: ["a", "b"] }));\n` +
        `let sum = 0; for (const u of users) sum += greet(u).length;\n` +
        `if (sum === 0) throw new Error("bad");\n`
    );
    results.ts.Eno = measureCmd(ENO_BIN, [tsFile], ENO_ENV, 10, 2);
    results.ts.Bun = measureCmd(BUN_BIN, [tsFile], process.env, 10, 2);
    results.ts.Deno = measureCmd(DENO_BIN, ["run", tsFile], process.env, 10, 2);

    // 3. CPU Compute + 4. JSON + 5. Crypto
    console.error("[3-5/8] CPU compute, JSON, Crypto...");
    const benchCoreFile = path.join(tmpDir, "core_bench.mjs");
    fs.writeFileSync(
      benchCoreFile,
      `
import crypto from "node:crypto";

function bench(name, warmup, iters, fn) {
  for (let i = 0; i < warmup; i++) fn();
  const samples = [];
  for (let i = 0; i < iters; i++) {
    const t0 = performance.now();
    fn();
    samples.push(performance.now() - t0);
  }
  samples.sort((a, b) => a - b);
  return { medianMs: samples[Math.floor(samples.length / 2)], minMs: samples[0] };
}

function fib(n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); }
function sieve(limit) {
  const isPrime = new Uint8Array(limit + 1);
  isPrime.fill(1);
  let count = 0;
  for (let i = 2; i <= limit; i++) {
    if (isPrime[i]) {
      count++;
      for (let j = i * i; j <= limit; j += i) isPrime[j] = 0;
    }
  }
  return count;
}

const arrA = new Int32Array(1_000_000);
const arrB = new Int32Array(1_000_000);
for (let i = 0; i < arrA.length; i++) { arrA[i] = i & 255; arrB[i] = (i * 3) & 255; }

const records = Array.from({ length: 5000 }, (_, i) => ({
  id: i, name: "item_" + i, active: i % 2 === 0, tags: ["fast", "bench", "eno"], score: i * 1.25
}));
const jsonStr = JSON.stringify(records);

const buf1m = crypto.randomBytes(1024 * 1024);
const key = Buffer.from("eno-benchmark-secret-key-2026");

const out = {
  fib35: bench("fib35", 1, 5, () => fib(35)),
  sieve1m: bench("sieve1m", 1, 5, () => sieve(1_000_000)),
  typedDot: bench("typedDot", 2, 10, () => {
    let acc = 0;
    for (let i = 0; i < arrA.length; i++) acc += arrA[i] * arrB[i];
    return acc;
  }),
  jsonRoundtrip: bench("json", 2, 10, () => JSON.parse(JSON.stringify(JSON.parse(jsonStr)))),
  sha256_1mb: bench("sha256", 5, 40, () => crypto.createHash("sha256").update(buf1m).digest()),
  hmac_64k: bench("hmac", 5, 100, () => crypto.createHmac("sha256", key).update(buf1m.subarray(0, 65536)).digest()),
};
console.log(JSON.stringify(out));
`
    );

    for (const rt of RUNTIMES) {
      const args = rt.name === "Deno" ? ["run", benchCoreFile] : [benchCoreFile];
      const data = runJsonScript(rt.bin, args, rt.env);
      results.compute[rt.name] = { fib35: data.fib35, sieve1m: data.sieve1m, typedDot: data.typedDot };
      results.json[rt.name] = data.jsonRoundtrip;
      results.crypto[rt.name] = { sha256_1mb: data.sha256_1mb, hmac_64k: data.hmac_64k };
    }

    // 6. File I/O
    console.error("[6/8] File I/O...");
    const ioBenchFile = path.join(tmpDir, "io_bench.mjs");
    const payload1m = Buffer.alloc(1024 * 1024, 65);
    const dataPath = path.join(tmpDir, "data1m.bin");
    fs.writeFileSync(dataPath, payload1m);
    const smallPath = path.join(tmpDir, "small.json");
    fs.writeFileSync(smallPath, JSON.stringify({ hello: "world", n: 42 }));

    fs.writeFileSync(
      ioBenchFile,
      `
import fs from "node:fs";
const dataPath = ${JSON.stringify(dataPath)};
const smallPath = ${JSON.stringify(smallPath)};

function benchSync(warmup, iters, fn) {
  for (let i = 0; i < warmup; i++) fn();
  const samples = [];
  for (let i = 0; i < iters; i++) {
    const t0 = performance.now();
    fn();
    samples.push(performance.now() - t0);
  }
  samples.sort((a, b) => a - b);
  return { medianMs: samples[Math.floor(samples.length / 2)] };
}

async function benchAsync(warmup, iters, fn) {
  for (let i = 0; i < warmup; i++) await fn();
  const samples = [];
  for (let i = 0; i < iters; i++) {
    const t0 = performance.now();
    await fn();
    samples.push(performance.now() - t0);
  }
  samples.sort((a, b) => a - b);
  return { medianMs: samples[Math.floor(samples.length / 2)] };
}

const sync1m = benchSync(3, 30, () => fs.readFileSync(dataPath));
const syncSmall100 = benchSync(2, 10, () => {
  for (let i = 0; i < 100; i++) fs.readFileSync(smallPath, "utf8");
});
const async1m = await benchAsync(3, 30, () => fs.promises.readFile(dataPath));
console.log(JSON.stringify({ sync1m, syncSmall100, async1m }));
`
    );

    for (const rt of RUNTIMES) {
      const args = rt.name === "Deno" ? ["run", "--allow-read", ioBenchFile] : [ioBenchFile];
      results.io[rt.name] = runJsonScript(rt.bin, args, rt.env);
    }

    // 7. HTTP Server Throughput
    console.error("[7/8] HTTP throughput...");
    const nodeHttpServer = path.join(tmpDir, "http_node.mjs");
    fs.writeFileSync(
      nodeHttpServer,
      `import http from "node:http";
const port = Number(process.argv[2]);
const s = http.createServer((req, res) => { res.writeHead(200, { "content-type": "text/plain" }); res.end("Hello, World!"); });
s.listen(port, "127.0.0.1", () => console.log("READY"));`
    );
    const bunHttpServer = path.join(tmpDir, "http_bun.mjs");
    fs.writeFileSync(
      bunHttpServer,
      `const port = Number(Bun.argv[2]);
Bun.serve({ port, hostname: "127.0.0.1", fetch() { return new Response("Hello, World!"); } });
console.log("READY");`
    );
    const denoHttpServer = path.join(tmpDir, "http_deno.mjs");
    fs.writeFileSync(
      denoHttpServer,
      `const port = Number(Deno.args[0]);
Deno.serve({ port, hostname: "127.0.0.1", onListen() { console.log("READY"); } }, () => new Response("Hello, World!"));`
    );

    const enoHttpServer = path.join(tmpDir, "http_eno.mjs");
    fs.writeFileSync(
      enoHttpServer,
      `const port = Number(process.argv[2]);
eno.http.serve({ port, hostname: "127.0.0.1", fetch() { return { status: 200, headers: { "content-type": "text/plain" }, body: "Hello, World!" }; } });
console.log("READY");`
    );

    results.http.Eno = await benchHttp(RUNTIMES[0], enoHttpServer, 800, 16);
    results.http["Eno (node:http)"] = await benchHttp(RUNTIMES[0], nodeHttpServer, 800, 16);
    results.http.Bun = await benchHttp(RUNTIMES[1], bunHttpServer, 800, 16);
    results.http.Deno = await benchHttp(RUNTIMES[2], denoHttpServer, 800, 16);
    results.http["Node.js"] = await benchHttp(RUNTIMES[3], nodeHttpServer, 800, 16);

    // 8. FileSystemRouter (Eno vs Bun)
    console.error("[8/8] FileSystemRouter...");
    const pagesDir = path.join(tmpDir, "pages");
    fs.mkdirSync(path.join(pagesDir, "blog"), { recursive: true });
    fs.writeFileSync(path.join(pagesDir, "index.tsx"), "export default 1;");
    fs.writeFileSync(path.join(pagesDir, "about.tsx"), "export default 2;");
    fs.writeFileSync(path.join(pagesDir, "blog/[slug].tsx"), "export default 3;");
    fs.writeFileSync(path.join(pagesDir, "[[...all]].tsx"), "export default 4;");

    const routerScript = (useEno) => `
const Router = ${useEno ? "eno.FileSystemRouter" : "Bun.FileSystemRouter"};
const r = new Router({ style: "nextjs", dir: ${JSON.stringify(pagesDir)}, origin: "https://example.com", assetPrefix: "_next/static/" });
const paths = ["/", "/about?v=1", "/blog/hello-world", "/a/b/c"];
for (let i = 0; i < 500; i++) r.match(paths[i & 3]);
const iters = 20000;
const t0 = performance.now();
for (let i = 0; i < iters; i++) r.match(paths[i & 3]);
const ms = performance.now() - t0;
console.log(JSON.stringify({ iters, ms, opsPerSec: (iters / ms) * 1000 }));
`;
    const rEnoFile = path.join(tmpDir, "router_eno.mjs");
    fs.writeFileSync(rEnoFile, routerScript(true));
    const rBunFile = path.join(tmpDir, "router_bun.mjs");
    fs.writeFileSync(rBunFile, routerScript(false));

    results.router.Eno = runJsonScript(ENO_BIN, [rEnoFile], ENO_ENV);
    results.router.Bun = runJsonScript(BUN_BIN, [rBunFile], process.env);

    console.log(JSON.stringify(results, null, 2));
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
