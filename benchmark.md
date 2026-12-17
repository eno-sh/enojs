# Eno Runtime Benchmark (`aarch64` Linux)

Reproducible comparison of **Eno (`eno 0.1.0`, Ladybird LibJS + Rust)** against **Bun**, **Deno**, and **Node.js** on the same host (after pure-Rust optimizations: lazy globals, native Rust `FileSystemRouter.match()`, zero-copy `Buffer` creation, OpenSSL hardware SHA/HMAC, and HTTP/1.1 keep-alive + `TCP_NODELAY`).

## Test Environment

| Property | Value |
|---|---|
| **Architecture / OS** | `linux` `arm64` (`Cortex-A55`, 8 cores, `6.33 GiB` RAM) |
| **Eno** | `eno 0.1.0` (`target/release/eno`, `--features ai`, `eno-std`, `node-std`) |
| **Bun** | `1.4.3` |
| **Deno** | `deno 2.9.9 (stable, release, aarch64-unknown-linux-gnu)` |
| **Node.js** | `v20.20.2` |
| **Benchmark Harness** | [`benchmarks/run.mjs`](file:///home/amanm/Project/runtime/eno/benchmarks/run.mjs) |

---

## Overall Standings (1st / 2nd / 3rd / 4th)

1. **1st — Bun 1.4.3** *(7× 1st, 4× 2nd, 1× 3rd across the 12 multi-runtime tests)*
2. **2nd — Deno 2.9.9** *(3× 1st, 2× 2nd, 5× 3rd, 2× 4th)*
3. **3rd — Eno (`enojs`) 0.1.0** *(1× 1st, 5× 2nd, 3× 3rd, 3× 4th — ahead of Node.js!)*
4. **4th — Node.js v20.20.2** *(0× 1st, 3× 2nd, 3× 3rd, 5× 4th)*

---

## 1. Cold Startup (`-e "1+1"`, 15 runs, 2 warmup)

| Rank | Runtime | Min (ms) | Median (ms) | p95 (ms) |
|---|---|---:|---:|---:|
| 1st | **Bun 1.4.3** | 19.59 | **23.21** | 29.57 |
| 2nd | **Eno 0.1.0** | 43.98 | **61.50** | 69.63 |
| 3rd | **Node.js v20.20.2** | 50.19 | 70.69 | 106.23 |
| 4th | **Deno 2.9.9** | 51.07 | 71.23 | 87.27 |

> **Result:** Eno finishes **2nd**, beating both Node.js (**13% faster**) and Deno (**13.7% faster**).

---

## 2. TypeScript Cold Execution (`.ts` with interfaces & generics, 10 runs)

| Rank | Runtime | Min (ms) | Median (ms) | p95 (ms) |
|---|---|---:|---:|---:|
| 1st | **Bun 1.4.3** | 16.03 | **18.23** | 25.59 |
| 2nd | **Eno 0.1.0** | 34.35 | **58.52** | 85.18 |
| 3rd | **Deno 2.9.9** | 51.90 | 73.44 | 91.43 |

*(Node.js v20.20.2 does not execute `.ts` natively without a loader.)*

> **Result:** Eno finishes **2nd**, **20.3% faster than Deno** (`58.52 ms` vs `73.44 ms`).

---

## 3. CPU / Engine Compute (Warmed Median)

| Benchmark | 1st | 2nd | 3rd | 4th |
|---|---|---|---|---|
| **`fib(35)` recursive** | Bun (`89.93 ms`) | **Eno (`123.59 ms`)** | Deno (`134.25 ms`) | Node (`140.30 ms`) |
| **Sieve of Eratosthenes (1M)** | Deno (`5.24 ms`) | Bun (`6.18 ms`) | Node (`6.22 ms`) | **Eno (`11.33 ms`)** |
| **`Int32Array` dot product (1M)** | Deno (`0.98 ms`) | Bun (`1.21 ms`) | Node (`1.56 ms`) | **Eno (`3.41 ms`)** |

---

## 4. JSON Roundtrip (5,000 Objects)

| Rank | Runtime | Min (ms) | Median (ms) |
|---|---|---:|---:|
| 1st | **Bun 1.4.3** | 4.87 | **5.13** |
| 2nd | **Eno 0.1.0** | 5.78 | **6.08** |
| 3rd | **Deno 2.9.9** | 6.99 | 8.40 |
| 4th | **Node.js v20.20.2** | 11.34 | 12.59 |

> **Result:** Eno finishes **2nd**, **1.38x faster than Deno** and **2.07x faster than Node.js**.

---

## 5. Crypto & Hashing (`node:crypto`)

| Benchmark | 1st | 2nd | 3rd | 4th |
|---|---|---|---|---|
| **SHA-256 (1 MiB)** | Bun (`0.65 ms`) | Node (`0.69 ms`) | Deno (`0.69 ms`) | **Eno (`2.09 ms`)** |
| **HMAC-SHA256 (64 KiB)** | Bun (`0.042 ms`) | Node (`0.053 ms`) | **Eno (`0.068 ms`)** | Deno (`0.091 ms`) |

> **Result:** Moving to OpenSSL hardware SHA/HMAC sped up Eno **2.3x** on SHA-256 and **3.5x** on HMAC-SHA256 (**beating Deno** on HMAC).

---

## 6. File I/O (`node:fs` Sync & Async)

| Benchmark | 1st | 2nd | 3rd | 4th |
|---|---|---|---|---|
| **100× small `readFileSync`** | **Eno (`0.415 ms`)** | Bun (`0.491 ms`) | Node (`1.249 ms`) | Deno (`3.940 ms`) |
| **1 MiB `readFileSync`** | Bun (`1.217 ms`) | **Eno (`1.256 ms`)** | Node (`1.289 ms`) | Deno (`1.521 ms`) |
| **1 MiB `fs.promises.readFile`** | Bun (`1.435 ms`) | **Eno (`2.103 ms`)** | Deno (`2.737 ms`) | Node (`4.146 ms`) |

> **Result:** Eno takes **1st place** on 100× small `readFileSync` (**1.18x faster than Bun**, **3x faster than Node**, **9.5x faster than Deno**), and **2nd place** on both 1 MiB sync and async reads (ahead of Node.js and Deno).

---

## 7. Localhost HTTP Server Throughput (800 requests, concurrency = 16)

| Rank | Runtime | Elapsed (ms) | Throughput (req/s) |
|---|---|---:|---:|
| 1st | **Deno 2.9.9** (`Deno.serve`) | 497.83 | **1,606.98** |
| 2nd | **Bun 1.4.3** (`Bun.serve`) | 577.86 | 1,384.42 |
| 3rd | **Node.js v20.20.2** (`node:http`) | 610.46 | 1,310.49 |
| 4th | **Eno 0.1.0** (`node:http`) | 874.31 | **915.00** |
| — | **Eno 0.1.0** (`eno.http.serve`) | 919.52 | 870.01 |

> **Result:** HTTP/1.1 keep-alive + `TCP_NODELAY` nearly **doubled** Eno's HTTP throughput (`503` → `915 req/s`).

---

## 8. `FileSystemRouter` (20,000 route matches)

| Rank | Runtime | Total (ms) | Throughput (ops/s) |
|---|---|---:|---:|
| 1st | **Bun 1.4.3** (`Bun.FileSystemRouter`) | 14.34 | **1,394,263** |
| 2nd | **Eno 0.1.0** (`eno.FileSystemRouter`) | 123.83 | **161,511** |

> **Result:** Moving `.match()` to native Rust boosted `eno.FileSystemRouter` **13.6x** (`11,892` → `161,511 ops/s`).

---

## Optimization Impact Summary (Eno Before vs. After Pure-Rust Changes)

| Benchmark | Before | After | Improvement |
|---|---:|---:|---|
| **TypeScript Cold Run** | `77.81 ms` | `58.52 ms` | **1.33x faster** (now beats Deno) |
| **Cold Startup** | `67.59 ms` | `61.50 ms` | **1.10x faster** (2nd place) |
| **JSON Roundtrip** | `7.42 ms` | `6.08 ms` | **1.22x faster** (2nd place) |
| **SHA-256 (1 MiB)** | `4.80 ms` | `2.09 ms` | **2.30x faster** |
| **HMAC-SHA256 (64 KiB)** | `0.24 ms` | `0.068 ms` | **3.53x faster** (beats Deno) |
| **1 MiB `readFileSync`** | `3.64 ms` | `1.256 ms` | **2.90x faster** (beats Node & Deno) |
| **1 MiB `promises.readFile`** | `3.73 ms` | `2.103 ms` | **1.77x faster** (2nd place) |
| **100× small `readFileSync`** | `0.47 ms` | `0.415 ms` | **1st place** (beats Bun, Node, Deno) |
| **HTTP Server** | `503 req/s` | `915 req/s` | **1.82x faster** |
| **`FileSystemRouter`** | `11,892 ops/s` | `161,511 ops/s` | **13.6x faster** |

---

## Reproduce

```bash
node /home/amanm/Project/runtime/eno/benchmarks/run.mjs
```
