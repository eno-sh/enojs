# EnoJS benchmark result — master-20261229

> Measured on one Linux x86_64 server host (AMD EPYC, 4 vCPU, 7.8 GiB RAM, KVM); all results are self-contained and no external benchmark data is mixed in.

## Environment & provenance
- Date: 2026-12-29
- Host: Linux eno-bench-host 6.18.60-generic #1 SMP PREEMPT_DYNAMIC 2026-10-30 00:00:00 UTC x86_64 GNU/Linux
- Manifest SHA-256: `8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3`
- Primary Lock SHA-256: `60f97a668401fc9cef30697e57947526d0c3b95f5253eb9c0bccc25b2d0fae60`
- Runtimes:
  - **enojs**: version `0.1.0`, SHA-256 `c4506a9ee9941e175db978febd5a3180eb6095d722a78136fafa08a47b39fc8a`, engine `Ladybird LibJS/LibWasm 3b15a9f2d; Eno TypeScript loader`
  - **node**: version `v26.15.1`, SHA-256 `6ed25b3b5f44fc7cc4802bd4e71535b0a55a0b693f4d60c7f134b0ee06042a33`, engine `14.6.202.34-node.59`
  - **bun**: version `1.5.0`, SHA-256 `323303f7f3d43ff465f76d452a6a3a4a95c1493f76a4441b3f819f9a4e197f63`, engine `JavaScriptCore/WebKit 98ba5155977261a0fdb17431816ab17b7fff031b`
  - **deno**: version `2.9.10`, SHA-256 `33a65bff89cc744cdd766078f37b5076e0b1f3b1b3b0c18d1ef1c0025c0638c2`, engine `V8 15.8.62.23-rusty; TypeScript 6.0.3`
- Eno source commit: `3c7b5f9717d27d7cffa7d1f9cb89f513f2262574`, tracked diff SHA-256 `9d425feedb358fd3ba5d49fe331c218f5e2208e83dd117e4435fc74d7283c2cb`
- Sub-runs merged:
  - `quick-http-v2-20261229` (records=20, lock=`83ea379aac9bc93a734ed258d22bfac74cc4d95826faca1d3c40525d4840c2e4`)
  - `quick-http-v3-20261229` (records=40, lock=`1d01af61581f94e94d7b3fdb2c25add1b5b2f4c4db9dfc642626610ec0504971`)
  - `quick-startup-20261229` (records=12, lock=`1a1186056977e3d465ba9d62e73ea585012dbb2967b717ec3c86a02f4d450ffd`)
  - `quick-pack2-20261229` (records=48, lock=`8716a50065f5c7af1d9060cf61885db7f6a2d24107295ff48eef3b2ff129ace7`)
  - `quick-pk01-20261229` (records=4, lock=`28340928d59d47bebeadae1fa38e96d3d9b6616f0990e349b33db3876f8044e2`)
  - `quick-x01-20261229` (records=4, lock=`28340928d59d47bebeadae1fa38e96d3d9b6616f0990e349b33db3876f8044e2`)
  - `quick-core-20261229` (records=16, lock=`b6411260836c2c6384460557f9e9f29d0c4fc1fdaf13a30aa6ef12020215628b`, **exploratory pre-lock**)
  - `full-core-20261229` (records=124, lock=`946de778cf8b305d9e51da9644ed862a2ab4a4f14ad9b68485bb39d92773b421`)
  - `full-extra-20261229` (records=88, lock=`c7150b92f3cac9f14a25301f67c4015e47fcc6b87991bc3319f450b9ba082d8a`)
  - `full-apps-workers-20261229` (records=40, lock=`710107f6e3070359949e0c3f1547a293b8c1bc791db2c20ce483eca696d062a5`)
  - `conformance-20261229` (records=16, lock=`474dd8537866623496061c82ca737bc1b3bd4a18478359dd410134be40470e5f`)
  - `full-packages-20261229` (records=8, lock=`474dd8537866623496061c82ca737bc1b3bd4a18478359dd410134be40470e5f`)
  - `full-wave2-20261229` (records=100, lock=`2366c579b3f411f32e73a574058111021495741c9c5088941e0d4ce88907a9d8`)
  - `full-wave2-workflows-20261229` (records=48, lock=`2366c579b3f411f32e73a574058111021495741c9c5088941e0d4ce88907a9d8`)
  - `full-wave2-conformance-20261229` (records=8, lock=`2366c579b3f411f32e73a574058111021495741c9c5088941e0d4ce88907a9d8`)
  - `full-wave3-soak-20261229` (records=48, lock=`2366c579b3f411f32e73a574058111021495741c9c5088941e0d4ce88907a9d8`)
- Excluded failed-harness block: `quick-http-20261229` (13 raw samples invalidated due to RSS monitor thread lifecycle bug & invalid JSON sidecars; preserved untouched, excluded from rankings).

## Coverage
| Runtime | PASS | Unsupported | Correctness failure | Runtime failure | Harness failure | Environment skip | Not applicable | Incomplete |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| enojs | 114 | 23 | 11 | 7 | 0 | 8 | 0 | 0 |
| node | 136 | 16 | 1 | 2 | 0 | 8 | 0 | 0 |
| bun | 146 | 4 | 1 | 4 | 0 | 8 | 0 | 0 |
| deno | 151 | 2 | 0 | 2 | 0 | 8 | 0 | 0 |

## Per-case ranking (measured and classified variants)

### A01 — Async / portable / default (valid steps/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 16456178.431 steps/s | 15652580.336–16928376.547 | — | — | 137.4 | leader | PASS | `../quick-core-20261229/raw/A01/portable/deno/default` |
| 2 | bun | 16243720.787 steps/s | 6361967.851–30724401.504 | — | — | 55.2 | inconclusive | PASS | `../quick-core-20261229/raw/A01/portable/bun/default` |
| 3 | node | 14336892.897 steps/s | 11857049.983–15044469.194 | — | — | 150.8 | inconclusive | PASS | `../quick-core-20261229/raw/A01/portable/node/default` |
| 4 | enojs | 3338525.965 steps/s | 3156026.004–4764427.186 | — | — | 95.9 | inconclusive | PASS | `../quick-core-20261229/raw/A01/portable/enojs/default` |
- EnoJS gap to observed leader: **79.71% below leader** (inference: `inconclusive`)
- Notes / failure reason: Exploratory: measured before lock finalization.

### A02 — Async / portable / default (p99 scheduling delay ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1.028 ms | 1.027–1.030 | — | — | 21.4 | leader | PASS | `../full-core-20261229/raw/A02/portable/default/bun` |
| 2 | node | 1.361 ms | 1.223–1.465 | — | — | 67.0 | clear_difference | PASS | `../full-core-20261229/raw/A02/portable/default/node` |
| 3 | deno | 2.114 ms | 1.851–2.120 | — | — | 57.0 | clear_difference | PASS | `../full-core-20261229/raw/A02/portable/default/deno` |
| 4 | enojs | 4.897 ms | 4.803–4.907 | — | — | 46.8 | clear_difference | PASS | `../full-core-20261229/raw/A02/portable/default/enojs` |
- EnoJS gap to observed leader: **376.30% more than leader** (inference: `clear_difference`)

### A03 — Async / portable / cpu_load (p99 lateness ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3.127 ms | 2.229–4.026 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A03/portable/cpu_load/bun` |
| 2 | node | 12.071 ms | 11.525–12.729 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A03/portable/cpu_load/node` |
| 3 | deno | 29.149 ms | 24.812–34.084 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A03/portable/cpu_load/deno` |
| 4 | enojs | 120.075 ms | 116.137–123.088 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A03/portable/cpu_load/enojs` |
- EnoJS gap to observed leader: **3740.09% more than leader** (inference: `clear_difference`)

### A03 — Async / portable / idle (p99 lateness ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2.137 ms | 1.434–3.221 | — | — | 30.7 | leader | PASS | `../full-core-20261229/raw/A03/portable/idle/bun` |
| 2 | node | 9.510 ms | 7.973–10.460 | — | — | 68.4 | clear_difference | PASS | `../full-core-20261229/raw/A03/portable/idle/node` |
| 3 | deno | 23.998 ms | 20.805–26.426 | — | — | 63.8 | clear_difference | PASS | `../full-core-20261229/raw/A03/portable/idle/deno` |
| 4 | enojs | 111.716 ms | 107.277–114.634 | — | — | 49.8 | clear_difference | PASS | `../full-core-20261229/raw/A03/portable/idle/enojs` |
- EnoJS gap to observed leader: **5127.43% more than leader** (inference: `clear_difference`)

### A04 — Async / native / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1.742 milliseconds | 1.742–1.742 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A04/native/default/bun` |
| 2 | deno | 9.504 milliseconds | 9.504–9.504 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A04/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-apps-workers-20261229/raw/A04/native/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-apps-workers-20261229/raw/A04/native/default/node` |
- Notes / failure reason: Web Worker unavailable

### A04 — Async / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 13.264 milliseconds | 13.264–13.264 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A04/portable/default/bun` |
| 2 | node | 14.391 milliseconds | 14.391–14.391 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A04/portable/default/node` |
| 3 | deno | 31.586 milliseconds | 31.586–31.586 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A04/portable/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-apps-workers-20261229/raw/A04/portable/default/enojs` |

### A05 — Async / native / w1 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2068.160 tasks/s | 1868.484–2168.661 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A05/native/w1/bun` |
| 2 | deno | 1991.408 tasks/s | 1969.609–2081.524 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/A05/native/w1/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w1/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w1/node` |
- Notes / failure reason: enojs does not expose browser Web Worker global `new Worker(url, {type:'module'})` natively (uses `node:worker_threads` on portable track).

### A05 — Async / native / w2 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3260.550 tasks/s | 2877.550–3378.002 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A05/native/w2/bun` |
| 2 | deno | 2161.051 tasks/s | 1918.273–2316.851 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A05/native/w2/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w2/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w2/node` |
- Notes / failure reason: enojs does not expose browser Web Worker global `new Worker(url, {type:'module'})` natively (uses `node:worker_threads` on portable track).

### A05 — Async / native / w4 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2944.827 tasks/s | 2499.630–3468.134 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A05/native/w4/bun` |
| 2 | deno | 1428.572 tasks/s | 1199.059–1523.479 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A05/native/w4/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w4/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A05/native/w4/node` |
- Notes / failure reason: enojs does not expose browser Web Worker global `new Worker(url, {type:'module'})` natively (uses `node:worker_threads` on portable track).

### A05 — Async / portable / w1 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 1817.683 tasks/s | 1571.212–1904.381 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A05/portable/w1/node` |
| 2 | bun | 1618.373 tasks/s | 1587.370–1808.249 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A05/portable/w1/bun` |
| 3 | deno | 1282.050 tasks/s | 1087.593–1344.679 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w1/deno` |
| 4 | enojs | 387.435 tasks/s | 381.835–393.471 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w1/enojs` |
- EnoJS gap to observed leader: **78.69% below leader** (inference: `clear_difference`)

### A05 — Async / portable / w2 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2688.008 tasks/s | 2172.218–2871.246 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A05/portable/w2/bun` |
| 2 | node | 2517.712 tasks/s | 2178.910–2576.642 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A05/portable/w2/node` |
| 3 | deno | 1142.223 tasks/s | 1106.249–1268.377 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w2/deno` |
| 4 | enojs | 703.014 tasks/s | 686.731–741.729 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w2/enojs` |
- EnoJS gap to observed leader: **73.85% below leader** (inference: `clear_difference`)

### A05 — Async / portable / w4 (tasks/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2335.836 tasks/s | 2225.400–2515.717 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A05/portable/w4/bun` |
| 2 | node | 2271.823 tasks/s | 2040.792–2730.726 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A05/portable/w4/node` |
| 3 | enojs | 1137.534 tasks/s | 994.736–1201.069 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w4/enojs` |
| 4 | deno | 705.394 tasks/s | 677.255–734.304 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A05/portable/w4/deno` |
- EnoJS gap to observed leader: **51.30% below leader** (inference: `clear_difference`)

### A06 — Async / native / clone (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 8201.146 MiB/s | 8026.439–13581.004 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A06/native/clone/bun` |
| 2 | deno | 4422.085 MiB/s | 4314.133–4796.263 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/A06/native/clone/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A06/native/clone/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A06/native/clone/node` |
- Notes / failure reason: enojs does not expose browser Web Worker global `new Worker(url, {type:'module'})` natively (uses `node:worker_threads` on portable track).

### A06 — Async / native / transfer (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 27138.500 MiB/s | 25794.373–39771.196 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/A06/native/transfer/bun` |
| 2 | deno | 24743.358 MiB/s | 18167.458–47835.510 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/A06/native/transfer/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A06/native/transfer/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/A06/native/transfer/node` |
- Notes / failure reason: enojs does not expose browser Web Worker global `new Worker(url, {type:'module'})` natively (uses `node:worker_threads` on portable track).

### A06 — Async / portable / clone (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 5217.052 MiB/s | 4911.381–7170.056 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A06/portable/clone/node` |
| 2 | deno | 4093.194 MiB/s | 3355.477–4595.940 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A06/portable/clone/deno` |
| 3 | bun | 3731.500 MiB/s | 3558.213–4013.507 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/A06/portable/clone/bun` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-apps-workers-20261229/raw/A06/portable/clone/enojs` |

### A06 — Async / portable / transfer (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 31569.095 MiB/s | 22279.015–80990.448 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/A06/portable/transfer/node` |
| 2 | deno | 24450.702 MiB/s | 19837.859–38886.420 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A06/portable/transfer/deno` |
| 3 | bun | 16010.477 MiB/s | 14329.769–22684.191 | — | — | — | inconclusive | PASS | `../full-apps-workers-20261229/raw/A06/portable/transfer/bun` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-apps-workers-20261229/raw/A06/portable/transfer/enojs` |

### APP01 — Applications / portable / c1 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 20537.396 requests/s | 17672.340–29422.074 | 0.069 | 0.103 | 53.9 | leader | PASS | `../quick-http-v2-20261229/raw/APP01/portable/c1/bun` |
| 2 | deno | 17387.573 requests/s | 11626.510–25671.098 | 0.079 | 0.121 | 67.3 | inconclusive | PASS | `../quick-http-v2-20261229/raw/APP01/portable/c1/deno` |
| 3 | node | 16289.090 requests/s | 5484.839–20231.468 | 0.085 | 0.136 | 90.2 | clear_difference | PASS | `../quick-http-v2-20261229/raw/APP01/portable/c1/node` |
| 4 | enojs | 10706.548 requests/s | 7388.731–12844.029 | 0.134 | 0.307 | 72.7 | clear_difference | PASS | `../quick-http-v2-20261229/raw/APP01/portable/c1/enojs` |
- EnoJS gap to observed leader: **47.87% below leader** (inference: `clear_difference`)

### APP01 — Applications / portable / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 60169.690 requests/s | 59511.027–62566.257 | 0.504 | 0.894 | 55.2 | leader | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c16/bun` |
| 2 | deno | 51159.063 requests/s | 42296.628–52031.252 | 0.546 | 0.858 | 80.1 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c16/deno` |
| 3 | node | 41819.240 requests/s | 35466.237–44046.071 | 0.705 | 0.948 | 89.7 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c16/node` |
| 4 | enojs | 21457.075 requests/s | 20521.081–21868.011 | 1.145 | 2.031 | 74.1 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c16/enojs` |
- EnoJS gap to observed leader: **64.34% below leader** (inference: `clear_difference`)

### APP01 — Applications / portable / c64 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 59238.443 requests/s | 54131.449–63994.500 | 2.186 | 3.233 | 55.1 | leader | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c64/bun` |
| 2 | deno | 48077.828 requests/s | 45061.488–49008.374 | 2.494 | 3.562 | 81.5 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c64/deno` |
| 3 | node | 38418.251 requests/s | 31709.258–39773.412 | 3.096 | 4.448 | 99.4 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c64/node` |
| 4 | enojs | 20306.020 requests/s | 18686.926–22176.457 | 6.023 | 8.675 | 75.0 | clear_difference | PASS | `../quick-http-v3-20261229/raw/APP01/portable/c64/enojs` |
- EnoJS gap to observed leader: **65.72% below leader** (inference: `clear_difference`)

### APP03 — Applications / native / default (p99 delivery latency ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 7.767 ms | 7.350–14.814 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/APP03/native/default/bun` |
| 2 | deno | 10.496 ms | 8.826–12.267 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/APP03/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/APP03/native/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/APP03/native/default/node` |
- Notes / failure reason: UNSUPPORTED_NATIVE_WS_SERVER

### APP03 — Applications / portable / default (p99 delivery latency ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 8.640 ms | 7.997–9.995 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/APP03/portable/default/bun` |
| 2 | node | 12.195 ms | 11.422–12.325 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/APP03/portable/default/node` |
| 3 | deno | 15.538 ms | 12.898–18.963 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/APP03/portable/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/APP03/portable/default/enojs` |
- Notes / failure reason: bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HT

### APP04 — Applications / portable / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.673 seconds | 0.541–0.714 | — | — | 62.0 | leader | PASS | `../full-apps-workers-20261229/raw/APP04/portable/default/bun` |
| 2 | node | 0.699 seconds | 0.640–0.767 | — | — | 76.7 | inconclusive | PASS | `../full-apps-workers-20261229/raw/APP04/portable/default/node` |
| 3 | deno | 0.916 seconds | 0.858–1.130 | — | — | 64.3 | clear_difference | PASS | `../full-apps-workers-20261229/raw/APP04/portable/default/deno` |
| — | enojs | — | — | — | — | 465.3 | not_ranked | FAILED_RUNTIME | `../full-apps-workers-20261229/raw/APP04/portable/default/enojs` |
- Notes / failure reason: APP04 timed out after 240 seconds

### APP05 — Applications / workflow / default (total seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 0.687 seconds | 0.659–0.697 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/APP05/workflow/default/node` |
| 2 | deno | 0.830 seconds | 0.758–0.839 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/APP05/workflow/default/deno` |
| — | bun | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/APP05/workflow/default/bun` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/APP05/workflow/default/enojs` |
- Notes / failure reason: enojs lacks built-in static typecheck (and EnoJS also lacks browser ESM bundling/watch test); workflow phases cannot complete natively without external tsc.

### APP06 — Applications / portable / default (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 24098.178 requests/s | 22305.989–28787.824 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/APP06/portable/default/bun` |
| 2 | deno | 10832.418 requests/s | 10730.199–11882.468 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/APP06/portable/default/deno` |
| 3 | node | 6614.394 requests/s | 5959.222–7231.982 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/APP06/portable/default/node` |
| 4 | enojs | 5212.153 requests/s | 4559.755–5691.133 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/APP06/portable/default/enojs` |
- EnoJS gap to observed leader: **78.37% below leader** (inference: `clear_difference`)

### APP07 — Applications / portable / default (valid responses/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3687.381 responses/s | 3303.489–4194.689 | — | — | 91.5 | leader | PASS | `../full-core-20261229/raw/APP07/portable/default/bun` |
| 2 | node | 1861.703 responses/s | 1749.801–1908.961 | — | — | 89.2 | clear_difference | PASS | `../full-core-20261229/raw/APP07/portable/default/node` |
| 3 | deno | 1510.532 responses/s | 1443.036–1596.422 | — | — | 96.3 | clear_difference | PASS | `../full-core-20261229/raw/APP07/portable/default/deno` |
| 4 | enojs | 1260.567 responses/s | 1242.216–1322.120 | — | — | 81.0 | clear_difference | PASS | `../full-core-20261229/raw/APP07/portable/default/enojs` |
- EnoJS gap to observed leader: **65.81% below leader** (inference: `clear_difference`)

### B01 — Bundling / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.004 seconds | 0.004–0.005 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/B01/workflow/default/bun` |
| 2 | node | 0.026 seconds | 0.025–0.031 | — | — | 42.4 | clear_difference | PASS | `../quick-pack2-20261229/raw/B01/workflow/default/node` |
| 3 | deno | 0.026 seconds | 0.025–0.028 | — | — | 24.1 | clear_difference | PASS | `../quick-pack2-20261229/raw/B01/workflow/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../quick-pack2-20261229/raw/B01/workflow/default/enojs` |
- Notes / failure reason: EnoJS provides `eno compile` standalone executable builder, not a browser ESM bundler.

### B02 — Bundling / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.026 seconds | 0.024–0.029 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/B02/workflow/default/bun` |
| 2 | node | 0.086 seconds | 0.079–0.090 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B02/workflow/default/node` |
| 3 | deno | 0.168 seconds | 0.160–0.179 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B02/workflow/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/B02/workflow/default/enojs` |
- Notes / failure reason: EnoJS has no browser ESM bundler with sourcemap/minify output.

### B03 — Bundling / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.004 seconds | 0.004–0.007 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/B03/workflow/default/bun` |
| 2 | deno | 0.017 seconds | 0.016–0.028 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B03/workflow/default/deno` |
| 3 | node | 0.027 seconds | 0.026–0.040 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B03/workflow/default/node` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/B03/workflow/default/enojs` |
- Notes / failure reason: EnoJS has no JS/ESM multi-entry chunk-splitting bundler.

### B04 — Bundling / workflow / default (p95 milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 26.084 ms | 25.879–30.970 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/B04/workflow/default/bun` |
| 2 | node | 56.679 ms | 56.485–57.399 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B04/workflow/default/node` |
| 3 | deno | 209.873 ms | 209.224–210.139 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/B04/workflow/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/B04/workflow/default/enojs` |
- Notes / failure reason: EnoJS has no watch-mode JS/TS bundler.

### C01 — CPU / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 427.438 MiB/s | 395.011–459.474 | — | — | 59.3 | leader | PASS | `../quick-core-20261229/raw/C01/portable/bun/default` |
| 2 | enojs | 288.598 MiB/s | 278.469–302.199 | — | — | 72.5 | inconclusive | PASS | `../quick-core-20261229/raw/C01/portable/enojs/default` |
| 3 | deno | 269.035 MiB/s | 267.472–272.637 | — | — | 82.7 | inconclusive | PASS | `../quick-core-20261229/raw/C01/portable/deno/default` |
| 4 | node | 242.995 MiB/s | 236.954–250.288 | — | — | 95.6 | inconclusive | PASS | `../quick-core-20261229/raw/C01/portable/node/default` |
- EnoJS gap to observed leader: **32.48% below leader** (inference: `inconclusive`)
- Notes / failure reason: Exploratory: measured before lock finalization.

### C02 — CPU / portable / default (iterations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 64.526 iterations/s | 63.942–67.387 | — | — | 82.6 | leader | PASS | `../quick-core-20261229/raw/C02/portable/bun/default` |
| 2 | enojs | 60.836 iterations/s | 53.271–66.193 | — | — | 131.1 | inconclusive | PASS | `../quick-core-20261229/raw/C02/portable/enojs/default` |
| 3 | node | 59.731 iterations/s | 56.452–60.104 | — | — | 163.0 | inconclusive | PASS | `../quick-core-20261229/raw/C02/portable/node/default` |
| 4 | deno | 57.719 iterations/s | 57.612–58.356 | — | — | 112.0 | inconclusive | PASS | `../quick-core-20261229/raw/C02/portable/deno/default` |
- EnoJS gap to observed leader: **5.72% below leader** (inference: `inconclusive`)
- Notes / failure reason: Exploratory: measured before lock finalization.

### C03 — CPU / portable / default (iterations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 906.180 iterations/s | 902.264–907.396 | — | — | 45.2 | leader | PASS | `../full-core-20261229/raw/C03/portable/default/bun` |
| 2 | deno | 849.322 iterations/s | 847.292–852.790 | — | — | 60.7 | clear_difference | PASS | `../full-core-20261229/raw/C03/portable/default/deno` |
| 3 | node | 674.148 iterations/s | 656.641–697.020 | — | — | 71.5 | clear_difference | PASS | `../full-core-20261229/raw/C03/portable/default/node` |
| 4 | enojs | 596.253 iterations/s | 592.506–600.282 | — | — | 47.6 | clear_difference | PASS | `../full-core-20261229/raw/C03/portable/default/enojs` |
- EnoJS gap to observed leader: **34.20% below leader** (inference: `clear_difference`)

### C04 — CPU / portable / default (operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 8825448.168 operations/s | 8777945.027–9533357.408 | — | — | 71.2 | leader | PASS | `../full-core-20261229/raw/C04/portable/default/enojs` |
| 2 | deno | 5711493.392 operations/s | 5552123.623–7079644.180 | — | — | 164.8 | clear_difference | PASS | `../full-core-20261229/raw/C04/portable/default/deno` |
| 3 | node | 5678010.044 operations/s | 4811582.210–6700588.470 | — | — | 167.4 | clear_difference | PASS | `../full-core-20261229/raw/C04/portable/default/node` |
| 4 | bun | 3356635.845 operations/s | 2991182.890–3506091.513 | — | — | 112.6 | clear_difference | PASS | `../full-core-20261229/raw/C04/portable/default/bun` |
- EnoJS gap to observed leader: **0.00% below leader** (inference: `leader`)

### C05 — CPU / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 729.122 MiB/s | 634.072–744.739 | — | — | 55.8 | leader | PASS | `../full-core-20261229/raw/C05/portable/default/bun` |
| 2 | deno | 561.847 MiB/s | 532.289–610.408 | — | — | 98.0 | clear_difference | PASS | `../full-core-20261229/raw/C05/portable/default/deno` |
| 3 | node | 491.229 MiB/s | 481.204–502.274 | — | — | 114.4 | clear_difference | PASS | `../full-core-20261229/raw/C05/portable/default/node` |
| 4 | enojs | 297.230 MiB/s | 295.099–298.175 | — | — | 85.4 | clear_difference | PASS | `../full-core-20261229/raw/C05/portable/default/enojs` |
- EnoJS gap to observed leader: **59.23% below leader** (inference: `clear_difference`)

### C06 — CPU / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2065.096 MiB/s | 1728.967–2171.755 | — | — | 69.9 | leader | PASS | `../full-core-20261229/raw/C06/portable/default/bun` |
| 2 | deno | 988.317 MiB/s | 977.415–993.897 | — | — | 99.5 | clear_difference | PASS | `../full-core-20261229/raw/C06/portable/default/deno` |
| 3 | node | 956.633 MiB/s | 846.612–984.838 | — | — | 119.1 | clear_difference | PASS | `../full-core-20261229/raw/C06/portable/default/node` |
| 4 | enojs | 698.109 MiB/s | 687.551–727.166 | — | — | 74.8 | clear_difference | PASS | `../full-core-20261229/raw/C06/portable/default/enojs` |
- EnoJS gap to observed leader: **66.19% below leader** (inference: `clear_difference`)

### C07 — CPU / native / oneshot (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1971.357 MiB/s | 1951.996–1987.422 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/C07/native/oneshot/bun` |
| 1 | deno | 1966.268 MiB/s | 1952.449–1985.735 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/C07/native/oneshot/deno` |
| 1 | node | 1974.598 MiB/s | 1957.512–1996.538 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/C07/native/oneshot/node` |
| 4 | enojs | 860.667 MiB/s | 848.142–878.674 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C07/native/oneshot/enojs` |
- EnoJS gap to observed leader: **56.41% below leader** (inference: `clear_difference`)

### C07 — CPU / native / streaming (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1993.032 MiB/s | 1987.301–2004.007 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/C07/native/streaming/bun` |
| 1 | deno | 1986.953 MiB/s | 1948.401–1993.746 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/C07/native/streaming/deno` |
| 1 | node | 1980.250 MiB/s | 1962.901–1996.072 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/C07/native/streaming/node` |
| 4 | enojs | 1720.649 MiB/s | 1694.374–1754.384 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C07/native/streaming/enojs` |
- EnoJS gap to observed leader: **13.67% below leader** (inference: `clear_difference`)

### C07 — CPU / native / webcrypto (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1752.265 MiB/s | 1723.647–1785.475 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/C07/native/webcrypto/bun` |
| 2 | node | 1241.503 MiB/s | 1002.217–1298.496 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C07/native/webcrypto/node` |
| 3 | deno | 1115.343 MiB/s | 1074.840–1128.121 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C07/native/webcrypto/deno` |
| 4 | enojs | 868.456 MiB/s | 864.295–882.897 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C07/native/webcrypto/enojs` |
- EnoJS gap to observed leader: **50.44% below leader** (inference: `clear_difference`)

### C07 — CPU / portable / oneshot (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2047.632 MiB/s | 2044.184–2052.902 | — | — | 215.2 | confirmed_tie | PASS | `../full-core-20261229/raw/C07/portable/oneshot/bun` |
| 1 | deno | 2049.217 MiB/s | 2044.517–2050.632 | — | — | 283.9 | leader | PASS | `../full-core-20261229/raw/C07/portable/oneshot/deno` |
| 1 | node | 2046.782 MiB/s | 2043.286–2055.002 | — | — | 183.3 | confirmed_tie | PASS | `../full-core-20261229/raw/C07/portable/oneshot/node` |
| 4 | enojs | 913.117 MiB/s | 904.698–921.035 | — | — | 221.0 | clear_difference | PASS | `../full-core-20261229/raw/C07/portable/oneshot/enojs` |
- EnoJS gap to observed leader: **55.44% below leader** (inference: `clear_difference`)

### C07 — CPU / portable / streaming (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 2045.632 MiB/s | 2041.350–2050.001 | — | — | 219.0 | leader | PASS | `../full-core-20261229/raw/C07/portable/streaming/bun` |
| 1 | deno | 2033.845 MiB/s | 2025.037–2036.950 | — | — | 218.3 | confirmed_tie | PASS | `../full-core-20261229/raw/C07/portable/streaming/deno` |
| 1 | node | 2042.467 MiB/s | 2037.311–2043.218 | — | — | 183.7 | confirmed_tie | PASS | `../full-core-20261229/raw/C07/portable/streaming/node` |
| 4 | enojs | 1801.754 MiB/s | 1786.842–1803.651 | — | — | 217.8 | clear_difference | PASS | `../full-core-20261229/raw/C07/portable/streaming/enojs` |
- EnoJS gap to observed leader: **11.92% below leader** (inference: `clear_difference`)

### C07 — CPU / portable / webcrypto (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1879.169 MiB/s | 1875.207–1882.463 | — | — | 279.6 | leader | PASS | `../full-core-20261229/raw/C07/portable/webcrypto/bun` |
| 2 | node | 1388.301 MiB/s | 1381.749–1396.479 | — | — | 309.0 | clear_difference | PASS | `../full-core-20261229/raw/C07/portable/webcrypto/node` |
| 3 | deno | 1245.392 MiB/s | 1217.567–1261.613 | — | — | 236.5 | clear_difference | PASS | `../full-core-20261229/raw/C07/portable/webcrypto/deno` |
| 4 | enojs | 934.315 MiB/s | 924.648–945.683 | — | — | 219.0 | clear_difference | PASS | `../full-core-20261229/raw/C07/portable/webcrypto/enojs` |
- EnoJS gap to observed leader: **50.28% below leader** (inference: `clear_difference`)

### C08 — CPU / native / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1009.825 MiB/s | 873.107–1044.342 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/C08/native/default/bun` |
| 2 | deno | 174.992 MiB/s | 170.087–177.393 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C08/native/default/deno` |
| 3 | node | 166.801 MiB/s | 165.832–168.081 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C08/native/default/node` |
| 4 | enojs | 72.277 MiB/s | 71.980–72.980 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/C08/native/default/enojs` |
- EnoJS gap to observed leader: **92.84% below leader** (inference: `clear_difference`)

### C08 — CPU / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1118.593 MiB/s | 1109.024–1129.581 | — | — | 83.5 | leader | PASS | `../full-core-20261229/raw/C08/portable/default/bun` |
| 2 | deno | 201.166 MiB/s | 200.867–201.664 | — | — | 149.9 | clear_difference | PASS | `../full-core-20261229/raw/C08/portable/default/deno` |
| 3 | node | 173.825 MiB/s | 173.603–174.089 | — | — | 167.0 | clear_difference | PASS | `../full-core-20261229/raw/C08/portable/default/node` |
| 4 | enojs | 78.039 MiB/s | 77.935–78.161 | — | — | 112.3 | clear_difference | PASS | `../full-core-20261229/raw/C08/portable/default/enojs` |
- EnoJS gap to observed leader: **93.02% below leader** (inference: `clear_difference`)

### C09 — CPU / portable / default (operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 261613411.769 operations/s | 259650090.345–262943042.593 | — | — | 66.6 | leader | PASS | `../full-core-20261229/raw/C09/portable/default/node` |
| 2 | deno | 244529029.753 operations/s | 224675377.780–249623131.477 | — | — | 54.8 | clear_difference | PASS | `../full-core-20261229/raw/C09/portable/default/deno` |
| 3 | bun | 216075498.508 operations/s | 212090741.751–223365107.020 | — | — | 39.9 | clear_difference | PASS | `../full-core-20261229/raw/C09/portable/default/bun` |
| 4 | enojs | 4591963.581 operations/s | 4553710.713–4637589.128 | — | — | 33.9 | clear_difference | PASS | `../full-core-20261229/raw/C09/portable/default/enojs` |
- EnoJS gap to observed leader: **98.24% below leader** (inference: `clear_difference`)

### D01 — Database / portable / default (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | — | — | — | — | — | not_ranked | SKIPPED_ENVIRONMENT | `../quick-pack2-20261229/raw/D01/portable/default/bun` |
| — | deno | — | — | — | — | — | not_ranked | SKIPPED_ENVIRONMENT | `../quick-pack2-20261229/raw/D01/portable/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | SKIPPED_ENVIRONMENT | `../quick-pack2-20261229/raw/D01/portable/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | SKIPPED_ENVIRONMENT | `../quick-pack2-20261229/raw/D01/portable/default/node` |
- Notes / failure reason: PostgreSQL service not provisioned on buildz (which psql='', which postgres=''); system DB installation disallowed by spec.

### D04 — Database / native / default (valid operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 222219.259 operations/s | 209813.084–278563.109 | — | — | 43.7 | leader | PASS | `../full-core-20261229/raw/D04/native/default/bun` |
| 2 | node | 207700.203 operations/s | 161228.811–237502.173 | — | — | 64.1 | inconclusive | PASS | `../full-core-20261229/raw/D04/native/default/node` |
| 3 | enojs | 181963.309 operations/s | 177980.159–214783.386 | — | — | 46.9 | clear_difference | PASS | `../full-core-20261229/raw/D04/native/default/enojs` |
| 4 | deno | 179534.671 operations/s | 173133.917–202294.391 | — | — | 59.3 | clear_difference | PASS | `../full-core-20261229/raw/D04/native/default/deno` |
- EnoJS gap to observed leader: **18.12% below leader** (inference: `clear_difference`)

### D04 — Database / portable / default (valid operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 168823.876 operations/s | 124959.423–191104.579 | — | — | 43.2 | leader | PASS | `../full-core-20261229/raw/D04/portable/default/bun` |
| 2 | node | 151580.340 operations/s | 72036.152–173024.354 | — | — | 64.3 | clear_difference | PASS | `../full-core-20261229/raw/D04/portable/default/node` |
| 3 | enojs | 147726.246 operations/s | 120186.437–152678.040 | — | — | 47.1 | inconclusive | PASS | `../full-core-20261229/raw/D04/portable/default/enojs` |
| 4 | deno | 137606.768 operations/s | 69329.148–157939.035 | — | — | 59.4 | clear_difference | PASS | `../full-core-20261229/raw/D04/portable/default/deno` |
- EnoJS gap to observed leader: **12.50% below leader** (inference: `inconclusive`)

### I01 — Filesystem / portable / process_cold (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 1515.635 MiB/s | 1320.633–1708.113 | — | — | 46.8 | leader | PASS | `../quick-pack2-20261229/raw/I01/portable/process_cold/deno` |
| 2 | node | 1476.803 MiB/s | 1282.477–1646.931 | — | — | 55.6 | inconclusive | PASS | `../quick-pack2-20261229/raw/I01/portable/process_cold/node` |
| 3 | bun | 1357.649 MiB/s | 1118.913–1656.210 | — | — | 26.3 | inconclusive | PASS | `../quick-pack2-20261229/raw/I01/portable/process_cold/bun` |
| 4 | enojs | 1220.522 MiB/s | 1139.148–1524.940 | — | — | 33.1 | inconclusive | PASS | `../quick-pack2-20261229/raw/I01/portable/process_cold/enojs` |
- EnoJS gap to observed leader: **19.47% below leader** (inference: `inconclusive`)

### I01 — Filesystem / portable / warm (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1864.429 MiB/s | 1862.613–1871.456 | — | — | 27.9 | leader | PASS | `../quick-core-20261229/raw/I01/portable/bun/default` |
| 2 | node | 1858.784 MiB/s | 1854.744–1863.671 | — | — | 56.4 | inconclusive | PASS | `../quick-core-20261229/raw/I01/portable/node/default` |
| 3 | deno | 1841.739 MiB/s | 1828.281–1856.042 | — | — | 48.9 | inconclusive | PASS | `../quick-core-20261229/raw/I01/portable/deno/default` |
| 4 | enojs | 1594.227 MiB/s | 1572.465–1598.396 | — | — | 37.6 | inconclusive | PASS | `../quick-core-20261229/raw/I01/portable/enojs/default` |
- EnoJS gap to observed leader: **14.49% below leader** (inference: `inconclusive`)
- Notes / failure reason: Exploratory: measured before lock finalization.

### I02 — Filesystem / portable / c1 (valid files/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 75822.066 files/s | 43610.941–81465.271 | — | — | 63.7 | leader | PASS | `../full-core-20261229/raw/I02/portable/c1/enojs` |
| 2 | bun | 56961.521 files/s | 48054.173–69999.828 | — | — | 45.8 | inconclusive | PASS | `../full-core-20261229/raw/I02/portable/c1/bun` |
| 3 | node | 55821.355 files/s | 36666.992–71893.042 | — | — | 117.3 | inconclusive | PASS | `../full-core-20261229/raw/I02/portable/c1/node` |
| 4 | deno | 32716.133 files/s | 30415.605–38436.811 | — | — | 92.5 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c1/deno` |
- EnoJS gap to observed leader: **0.00% below leader** (inference: `leader`)

### I02 — Filesystem / portable / c16 (valid files/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 348058.954 files/s | 343350.976–469650.967 | — | — | 46.5 | leader | PASS | `../full-core-20261229/raw/I02/portable/c16/bun` |
| 2 | enojs | 125319.687 files/s | 123669.106–157262.945 | — | — | 64.2 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c16/enojs` |
| 3 | node | 122862.279 files/s | 119578.292–152300.241 | — | — | 124.4 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c16/node` |
| 4 | deno | 50320.635 files/s | 48108.742–57201.147 | — | — | 95.0 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c16/deno` |
- EnoJS gap to observed leader: **63.99% below leader** (inference: `clear_difference`)

### I02 — Filesystem / portable / c64 (valid files/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 476535.942 files/s | 463843.019–488666.218 | — | — | 48.8 | leader | PASS | `../full-core-20261229/raw/I02/portable/c64/bun` |
| 2 | node | 148548.735 files/s | 125795.295–228985.251 | — | — | 129.4 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c64/node` |
| 3 | enojs | 138919.636 files/s | 130947.870–164243.160 | — | — | 66.5 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c64/enojs` |
| 4 | deno | 51815.777 files/s | 48982.387–56576.525 | — | — | 98.6 | clear_difference | PASS | `../full-core-20261229/raw/I02/portable/c64/deno` |
- EnoJS gap to observed leader: **70.85% below leader** (inference: `clear_difference`)

### I03 — Filesystem / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3549.361 MiB/s | 3187.345–3778.351 | — | — | 151.5 | leader | PASS | `../full-core-20261229/raw/I03/portable/default/bun` |
| 2 | node | 3458.903 MiB/s | 3172.936–3871.438 | — | — | 183.0 | inconclusive | PASS | `../full-core-20261229/raw/I03/portable/default/node` |
| 3 | deno | 3448.531 MiB/s | 3173.735–3535.655 | — | — | 221.7 | inconclusive | PASS | `../full-core-20261229/raw/I03/portable/default/deno` |
| — | enojs | — | — | — | — | 139.8 | not_ranked | FAILED_CORRECTNESS | `../full-core-20261229/raw/I03/portable/default/enojs` |
- Notes / failure reason: rc=0 err=TypeError: undefined is not a function (evaluated from 'fs.writeSync')
    at main (/var/tmp/enojs-benchmark-pack-20261229/full_core_workload.mjs:341:29)
    at /var/tmp/enojs-benchmark-pack-20261229/

### I04 — Filesystem / portable / default (valid entries/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 687980.202 entries/s | 683024.605–703851.072 | — | — | 28.6 | leader | PASS | `../full-core-20261229/raw/I04/portable/default/bun` |
| 2 | node | 446005.245 entries/s | 442322.065–455925.063 | — | — | 64.7 | clear_difference | PASS | `../full-core-20261229/raw/I04/portable/default/node` |
| 3 | deno | 154747.690 entries/s | 154164.668–157374.136 | — | — | 55.0 | clear_difference | PASS | `../full-core-20261229/raw/I04/portable/default/deno` |
| 4 | enojs | 125967.404 entries/s | 123946.059–127559.888 | — | — | 58.9 | clear_difference | PASS | `../full-core-20261229/raw/I04/portable/default/enojs` |
- EnoJS gap to observed leader: **81.69% below leader** (inference: `clear_difference`)

### I05 — Filesystem / native / default (p95 notification ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 0.564 ms | 0.484–0.632 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/I05/native/default/node` |
| 2 | bun | 0.672 ms | 0.467–0.809 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/I05/native/default/bun` |
| 3 | deno | 0.755 ms | 0.634–0.823 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/I05/native/default/deno` |
| 4 | enojs | 95.775 ms | 95.375–96.061 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/I05/native/default/enojs` |
- EnoJS gap to observed leader: **16884.60% more than leader** (inference: `clear_difference`)

### I05 — Filesystem / portable / default (p95 notification ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 0.642 ms | 0.635–0.668 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/I05/portable/default/node` |
| 2 | deno | 0.843 ms | 0.822–1.048 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/I05/portable/default/deno` |
| 3 | enojs | 96.211 ms | 95.786–96.925 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/I05/portable/default/enojs` |
| — | bun | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/I05/portable/default/bun` |
- EnoJS gap to observed leader: **14895.72% more than leader** (inference: `clear_difference`)

### M01 — Memory / portable / default (steady RSS, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 13.211 MiB | 13.191–13.312 | — | — | 13.2 | leader | PASS | `../quick-startup-20261229/raw/M01/bun` |
| 2 | enojs | 26.945 MiB | 26.855–27.234 | — | — | 26.9 | clear_difference | PASS | `../quick-startup-20261229/raw/M01/enojs` |
| 3 | deno | 31.180 MiB | 30.762–31.566 | — | — | 31.2 | clear_difference | PASS | `../quick-startup-20261229/raw/M01/deno` |
| 4 | node | 46.629 MiB | 46.406–46.984 | — | — | 46.6 | clear_difference | PASS | `../quick-startup-20261229/raw/M01/node` |
- EnoJS gap to observed leader: **103.96% more than leader** (inference: `clear_difference`)

### M02 — Memory / portable / default (peak RSS MiB, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 111.004 MiB | 107.641–111.570 | — | — | 111.0 | leader | PASS | `../full-core-20261229/raw/M02/portable/default/bun` |
| 2 | enojs | 142.824 MiB | 137.340–143.852 | — | — | 142.8 | clear_difference | PASS | `../full-core-20261229/raw/M02/portable/default/enojs` |
| 3 | deno | 178.621 MiB | 173.941–185.418 | — | — | 178.6 | clear_difference | PASS | `../full-core-20261229/raw/M02/portable/default/deno` |
| 4 | node | 213.434 MiB | 165.465–224.633 | — | — | 213.4 | clear_difference | PASS | `../full-core-20261229/raw/M02/portable/default/node` |
- EnoJS gap to observed leader: **28.67% more than leader** (inference: `clear_difference`)

### M03 — Memory / portable / default (p99 batch time ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 2.562 ms | 2.450–2.580 | — | — | 35.8 | leader | PASS | `../full-core-20261229/raw/M03/portable/default/enojs` |
| 2 | bun | 3.826 ms | 2.876–4.537 | — | — | 31.2 | clear_difference | PASS | `../full-core-20261229/raw/M03/portable/default/bun` |
| 3 | deno | 21.105 ms | 19.515–22.420 | — | — | 442.2 | clear_difference | PASS | `../full-core-20261229/raw/M03/portable/default/deno` |
| 4 | node | 24.006 ms | 20.348–24.040 | — | — | 376.0 | clear_difference | PASS | `../full-core-20261229/raw/M03/portable/default/node` |
- EnoJS gap to observed leader: **0.00% more than leader** (inference: `leader`)

### M04 — Memory / native / default (RSS slope MiB/min, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | -0.111 MiB/min | -0.111–-0.111 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M04/native/default/node` |
| 2 | deno | 0.026 MiB/min | 0.026–0.026 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/native/default/deno` |
| 3 | bun | 0.060 MiB/min | 0.060–0.060 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/native/default/bun` |
| 4 | enojs | 0.083 MiB/min | 0.083–0.083 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/native/default/enojs` |

### M04 — Memory / portable / default (RSS slope MiB/min, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 0.025 MiB/min | 0.025–0.025 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M04/portable/default/deno` |
| 2 | bun | 0.030 MiB/min | 0.030–0.030 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/portable/default/bun` |
| 3 | node | 0.042 MiB/min | 0.042–0.042 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/portable/default/node` |
| 4 | enojs | 0.068 MiB/min | 0.068–0.068 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M04/portable/default/enojs` |
- EnoJS gap to observed leader: **168.72% more than leader** (inference: `inconclusive`)

### M05 — Memory / native / http (incremental RSS KiB/connection, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 16.944 KiB/connection | 16.900–16.964 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M05/native/http/enojs` |
| 2 | deno | 19.732 KiB/connection | 19.560–20.472 | — | — | — | clear_difference | PASS | `../full-wave3-soak-20261229/raw/M05/native/http/deno` |
| — | bun | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/native/http/bun` |
| — | node | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/native/http/node` |
- EnoJS gap to observed leader: **0.00% more than leader** (inference: `leader`)

### M05 — Memory / native / ws (incremental RSS KiB/connection, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3.888 KiB/connection | 3.860–4.176 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M05/native/ws/bun` |
| — | deno | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/native/ws/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave3-soak-20261229/raw/M05/native/ws/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave3-soak-20261229/raw/M05/native/ws/node` |
- Notes / failure reason: Runtime lacks native WebSocket server API.

### M05 — Memory / portable / http (incremental RSS KiB/connection, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 20.088 KiB/connection | 19.940–20.120 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M05/portable/http/deno` |
| 2 | enojs | 23.024 KiB/connection | 23.008–23.108 | — | — | — | clear_difference | PASS | `../full-wave3-soak-20261229/raw/M05/portable/http/enojs` |
| — | bun | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/portable/http/bun` |
| — | node | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/portable/http/node` |
- EnoJS gap to observed leader: **14.62% more than leader** (inference: `clear_difference`)

### M05 — Memory / portable / ws (incremental RSS KiB/connection, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 17.396 KiB/connection | 16.656–17.964 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/M05/portable/ws/node` |
| 2 | bun | 17.760 KiB/connection | 17.692–18.076 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M05/portable/ws/bun` |
| 3 | deno | 18.520 KiB/connection | 14.268–19.260 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/M05/portable/ws/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/M05/portable/ws/enojs` |
- Notes / failure reason: M05 failed: 

### N01 — Networking / portable / c1 (valid responses/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 25097.251 responses/s | 22157.583–41519.278 | — | — | 25.4 | leader | PASS | `../quick-pack2-20261229/raw/N01/portable/c1/bun` |
| 2 | deno | 20571.259 responses/s | 16975.936–22423.041 | — | — | 49.8 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c1/deno` |
| 3 | enojs | 12031.770 responses/s | 11210.803–13704.553 | — | — | 47.9 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c1/enojs` |
| 4 | node | 8316.803 responses/s | 5344.390–8698.493 | — | — | 143.4 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c1/node` |
- EnoJS gap to observed leader: **52.06% below leader** (inference: `clear_difference`)

### N01 — Networking / portable / c16 (valid responses/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 78597.386 responses/s | 50214.980–140986.971 | — | — | 25.4 | leader | PASS | `../quick-pack2-20261229/raw/N01/portable/c16/bun` |
| 2 | deno | 29353.705 responses/s | 21296.847–35528.252 | — | — | 56.2 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c16/deno` |
| 3 | enojs | 22842.382 responses/s | 21440.543–25039.481 | — | — | 48.6 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c16/enojs` |
| 4 | node | 11229.038 responses/s | 10404.541–13024.919 | — | — | 141.3 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c16/node` |
- EnoJS gap to observed leader: **70.94% below leader** (inference: `clear_difference`)

### N01 — Networking / portable / c64 (valid responses/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 100013.627 responses/s | 67453.341–114266.687 | — | — | 25.8 | leader | PASS | `../quick-pack2-20261229/raw/N01/portable/c64/bun` |
| 2 | deno | 28242.396 responses/s | 26636.587–31270.455 | — | — | 57.1 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c64/deno` |
| 3 | enojs | 23378.009 responses/s | 22266.486–24902.818 | — | — | 49.3 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c64/enojs` |
| 4 | node | 10533.196 responses/s | 10045.656–11566.639 | — | — | 134.9 | clear_difference | PASS | `../quick-pack2-20261229/raw/N01/portable/c64/node` |
- EnoJS gap to observed leader: **76.63% below leader** (inference: `clear_difference`)

### N02 — Networking / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 7.998 MiB/s | 7.997–7.999 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/N02/portable/default/bun` |
| 1 | deno | 7.998 MiB/s | 7.998–7.999 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/N02/portable/default/deno` |
| 1 | enojs | 7.909 MiB/s | 7.908–7.923 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/N02/portable/default/enojs` |
| 1 | node | 7.996 MiB/s | 7.994–7.997 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/N02/portable/default/node` |
- EnoJS gap to observed leader: **1.11% below leader** (inference: `confirmed_tie`)

### N03 — Networking / native / c64 (valid messages/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 180051.369 messages/s | 167619.139–201987.873 | — | — | — | leader | PASS | `../full-extra-20261229/raw/N03/native/c64/bun` |
| 2 | deno | 159935.721 messages/s | 146190.469–167705.602 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/N03/native/c64/deno` |
| 3 | node | 145138.862 messages/s | 125578.083–157281.511 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/N03/native/c64/node` |
| 4 | enojs | 102442.194 messages/s | 72963.866–112020.472 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/N03/native/c64/enojs` |
- EnoJS gap to observed leader: **43.10% below leader** (inference: `clear_difference`)

### N03 — Networking / portable / c64 (valid messages/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 165733.815 messages/s | 146702.168–221033.851 | — | — | — | leader | PASS | `../full-extra-20261229/raw/N03/portable/c64/bun` |
| 2 | deno | 142384.355 messages/s | 133256.708–165790.420 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/N03/portable/c64/deno` |
| 3 | node | 140292.359 messages/s | 128158.124–163278.676 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/N03/portable/c64/node` |
| 4 | enojs | 103998.627 messages/s | 90236.112–123758.731 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/N03/portable/c64/enojs` |
- EnoJS gap to observed leader: **37.25% below leader** (inference: `clear_difference`)

### N04 — Networking / native / pps5000 (p99 RTT ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.065 ms | 0.055–1.273 | — | — | — | leader | PASS | `../full-extra-20261229/raw/N04/native/pps5000/bun` |
| 2 | enojs | 0.173 ms | 0.098–0.190 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/N04/native/pps5000/enojs` |
| — | deno | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-extra-20261229/raw/N04/native/pps5000/deno` |
| — | node | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-extra-20261229/raw/N04/native/pps5000/node` |
- EnoJS gap to observed leader: **165.70% more than leader** (inference: `inconclusive`)

### N04 — Networking / portable / pps5000 (p99 RTT ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 0.182 ms | 0.110–0.706 | — | — | — | leader | PASS | `../full-extra-20261229/raw/N04/portable/pps5000/node` |
| 2 | deno | 0.192 ms | 0.144–0.906 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/N04/portable/pps5000/deno` |
| 3 | bun | 0.300 ms | 0.081–1.027 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/N04/portable/pps5000/bun` |
| 4 | enojs | 0.446 ms | 0.308–0.689 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/N04/portable/pps5000/enojs` |
- EnoJS gap to observed leader: **145.25% more than leader** (inference: `inconclusive`)

### N06 — Networking / portable / default (valid operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 7871.652 operations/s | 6928.100–7891.940 | — | — | 58.0 | leader | PASS | `../full-core-20261229/raw/N06/portable/default/deno` |
| 2 | bun | 7869.318 operations/s | 7496.166–8254.885 | — | — | 30.2 | inconclusive | PASS | `../full-core-20261229/raw/N06/portable/default/bun` |
| 3 | node | 3872.833 operations/s | 3762.855–4046.747 | — | — | 120.2 | clear_difference | PASS | `../full-core-20261229/raw/N06/portable/default/node` |
| — | enojs | — | — | — | — | 42.3 | not_ranked | FAILED_CORRECTNESS | `../full-core-20261229/raw/N06/portable/default/enojs` |
- Notes / failure reason: rc=0 err=

### P01 — Startup / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3.235 milliseconds | 3.135–3.388 | — | — | — | leader | PASS | `../quick-startup-20261229/raw/P01/bun` |
| 2 | enojs | 10.940 milliseconds | 10.720–11.169 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/P01/enojs` |
| 3 | deno | 12.485 milliseconds | 12.281–13.132 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/P01/deno` |
| 4 | node | 21.073 milliseconds | 20.361–21.715 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/P01/node` |
- EnoJS gap to observed leader: **238.17% more than leader** (inference: `clear_difference`)

### P02 — Startup / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 22.891 milliseconds | 22.341–23.275 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/P02/portable/default/enojs` |
| 2 | bun | 27.179 milliseconds | 26.580–28.856 | — | — | — | clear_difference | PASS | `../quick-pack2-20261229/raw/P02/portable/default/bun` |
| 3 | deno | 43.033 milliseconds | 42.156–44.000 | — | — | — | clear_difference | PASS | `../quick-pack2-20261229/raw/P02/portable/default/deno` |
| 4 | node | 59.113 milliseconds | 58.053–59.915 | — | — | — | clear_difference | PASS | `../quick-pack2-20261229/raw/P02/portable/default/node` |
- EnoJS gap to observed leader: **0.00% more than leader** (inference: `leader`)

### P03 — Startup / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 11.876 milliseconds | 10.468–14.408 | — | — | 17.8 | leader | PASS | `../full-core-20261229/raw/P03/portable/default/bun` |
| 2 | enojs | 19.867 milliseconds | 18.496–20.545 | — | — | 29.0 | clear_difference | PASS | `../full-core-20261229/raw/P03/portable/default/enojs` |
| 3 | deno | 34.953 milliseconds | 32.070–38.608 | — | — | 32.2 | clear_difference | PASS | `../full-core-20261229/raw/P03/portable/default/deno` |
| 4 | node | 58.170 milliseconds | 53.132–62.283 | — | — | 60.5 | clear_difference | PASS | `../full-core-20261229/raw/P03/portable/default/node` |
- EnoJS gap to observed leader: **67.28% more than leader** (inference: `clear_difference`)

### P04 — Startup / portable / c1 (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 67.172 milliseconds | 54.458–85.491 | — | — | — | leader | PASS | `../full-core-20261229/raw/P04/portable/c1/bun` |
| 2 | enojs | 261.335 milliseconds | 259.231–278.263 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c1/enojs` |
| 3 | deno | 350.068 milliseconds | 341.812–362.391 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c1/deno` |
| 4 | node | 525.096 milliseconds | 490.001–552.090 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c1/node` |
- EnoJS gap to observed leader: **289.06% more than leader** (inference: `clear_difference`)

### P04 — Startup / portable / c4 (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 21.030 milliseconds | 18.129–22.918 | — | — | — | leader | PASS | `../full-core-20261229/raw/P04/portable/c4/bun` |
| 2 | enojs | 68.477 milliseconds | 66.858–70.813 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c4/enojs` |
| 3 | deno | 89.768 milliseconds | 84.866–95.897 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c4/deno` |
| 4 | node | 141.696 milliseconds | 135.198–147.545 | — | — | — | clear_difference | PASS | `../full-core-20261229/raw/P04/portable/c4/node` |
- EnoJS gap to observed leader: **225.62% more than leader** (inference: `clear_difference`)

### P05 — Startup / native / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3.258 milliseconds | 2.695–3.700 | — | — | — | leader | PASS | `../full-core-20261229/raw/P05/native/default/bun` |
| 2 | enojs | 11.256 milliseconds | 10.702–11.752 | — | — | 20.8 | clear_difference | PASS | `../full-core-20261229/raw/P05/native/default/enojs` |
| 3 | deno | 14.628 milliseconds | 14.361–15.396 | — | — | 32.9 | clear_difference | PASS | `../full-core-20261229/raw/P05/native/default/deno` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-core-20261229/raw/P05/native/default/node` |
- EnoJS gap to observed leader: **245.52% more than leader** (inference: `clear_difference`)

### PK01 — Packages / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.020 seconds | 0.019–0.021 | — | — | — | leader | PASS | `../quick-pk01-20261229/raw/PK01/workflow/default/bun` |
| 2 | deno | 0.028 seconds | 0.027–0.031 | — | — | — | clear_difference | PASS | `../quick-pk01-20261229/raw/PK01/workflow/default/deno` |
| 3 | enojs | 0.040 seconds | 0.038–0.041 | — | — | — | clear_difference | PASS | `../quick-pk01-20261229/raw/PK01/workflow/default/enojs` |
| 4 | node | 0.346 seconds | 0.313–0.362 | — | — | — | clear_difference | PASS | `../quick-pk01-20261229/raw/PK01/workflow/default/node` |
- EnoJS gap to observed leader: **99.45% more than leader** (inference: `clear_difference`)

### PK02 — Packages / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 0.716 seconds | 0.662–0.907 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/PK02/workflow/default/node` |
| 2 | enojs | 1.025 seconds | 1.017–1.048 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK02/workflow/default/enojs` |
| 3 | bun | 1.233 seconds | 1.227–1.265 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK02/workflow/default/bun` |
| — | deno | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave2-workflows-20261229/raw/PK02/workflow/default/deno` |
- EnoJS gap to observed leader: **43.23% more than leader** (inference: `clear_difference`)

### PK03 — Packages / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.008 seconds | 0.006–0.008 | — | — | — | leader | PASS | `../full-packages-20261229/raw/PK03/workflow/default/bun` |
| 2 | deno | 0.014 seconds | 0.013–0.015 | — | — | — | clear_difference | PASS | `../full-packages-20261229/raw/PK03/workflow/default/deno` |
| 3 | enojs | 0.038 seconds | 0.038–0.039 | — | — | — | clear_difference | PASS | `../full-packages-20261229/raw/PK03/workflow/default/enojs` |
| 4 | node | 0.363 seconds | 0.297–0.373 | — | — | — | clear_difference | PASS | `../full-packages-20261229/raw/PK03/workflow/default/node` |
- EnoJS gap to observed leader: **395.89% more than leader** (inference: `clear_difference`)

### PK04 — Packages / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 0.013 seconds | 0.011–0.017 | — | — | — | leader | PASS | `../full-packages-20261229/raw/PK04/workflow/default/deno` |
| 2 | enojs | 0.038 seconds | 0.037–0.042 | — | — | — | clear_difference | PASS | `../full-packages-20261229/raw/PK04/workflow/default/enojs` |
| 3 | node | 0.308 seconds | 0.272–0.411 | — | — | — | clear_difference | PASS | `../full-packages-20261229/raw/PK04/workflow/default/node` |
| — | bun | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-packages-20261229/raw/PK04/workflow/default/bun` |
- EnoJS gap to observed leader: **199.10% more than leader** (inference: `clear_difference`)

### PK05 — Packages / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.013 seconds | 0.013–0.014 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/PK05/workflow/default/bun` |
| 2 | deno | 0.019 seconds | 0.019–0.020 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK05/workflow/default/deno` |
| 3 | node | 0.235 seconds | 0.223–0.245 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK05/workflow/default/node` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-workflows-20261229/raw/PK05/workflow/default/enojs` |
- Notes / failure reason: init_rc=0 upd_rc=0 verify=1: error: Error: Cannot find module 'hono' imported from '/var/tmp/enojs-benchmark-pack-20261229/work_tmp/pk05_enojs_axgbooq4/mono/packages/ws0 has_lodash=False

### PK06 — Packages / workflow / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | enojs | 17.582 ms | 14.763–19.058 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/PK06/workflow/default/enojs` |
| 2 | bun | 23.524 ms | 20.565–24.019 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK06/workflow/default/bun` |
| 3 | deno | 35.364 ms | 30.583–36.496 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK06/workflow/default/deno` |
| 4 | node | 87.137 ms | 80.030–87.814 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/PK06/workflow/default/node` |
- EnoJS gap to observed leader: **0.00% more than leader** (inference: `leader`)

### Q01 — Testing / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.012 seconds | 0.010–0.013 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/Q01/workflow/default/bun` |
| 2 | node | 0.333 seconds | 0.315–0.386 | — | — | 70.1 | clear_difference | PASS | `../quick-pack2-20261229/raw/Q01/workflow/default/node` |
| 3 | deno | 0.940 seconds | 0.907–1.008 | — | — | 122.1 | clear_difference | PASS | `../quick-pack2-20261229/raw/Q01/workflow/default/deno` |
| — | enojs | — | — | — | — | 35.2 | not_ranked | FAILED_CORRECTNESS | `../quick-pack2-20261229/raw/Q01/workflow/default/enojs` |
- Notes / failure reason: rc=0 tail=')\n✔ f19_t40 (0.00ms)\n✔ f19_t41 (0.00ms)\n✔ f19_t42 (0.00ms)\n✔ f19_t43 (0.00ms)\n✔ f19_t44 (0.00ms)\n✔ f19_t45 (0.00ms)\n✔ f19_t46 (0.00ms)\n✔ f19_t47 (0.00ms)\n✔ f19_t48 (0.00ms)\n✔ f19_t49 (0.00ms)\n\n# tests 1000\n# pass 1000\n# fail 0\n# skipped 0\n\n'

### Q02 — Testing / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.025 seconds | 0.022–0.026 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/Q02/workflow/default/bun` |
| 2 | enojs | 0.033 seconds | 0.029–0.034 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q02/workflow/default/enojs` |
| 3 | node | 0.368 seconds | 0.364–0.377 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q02/workflow/default/node` |
| 4 | deno | 0.706 seconds | 0.694–0.715 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q02/workflow/default/deno` |
- EnoJS gap to observed leader: **31.69% more than leader** (inference: `clear_difference`)

### Q03 — Testing / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.013 seconds | 0.012–0.014 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/Q03/workflow/default/bun` |
| 2 | node | 0.445 seconds | 0.422–0.450 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q03/workflow/default/node` |
| 3 | deno | 1.188 seconds | 1.139–1.198 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q03/workflow/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/Q03/workflow/default/enojs` |
- Notes / failure reason: eno test does not support --coverage reporting.

### Q04 — Testing / workflow / default (p95 milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 233.700 ms | 229.786–234.192 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/Q04/workflow/default/node` |
| 2 | deno | 250.387 ms | 249.494–254.029 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/Q04/workflow/default/deno` |
| — | bun | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave2-workflows-20261229/raw/Q04/workflow/default/bun` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/Q04/workflow/default/enojs` |
- Notes / failure reason: eno test does not support --watch mode.

### Q05 — Testing / workflow / default (seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 0.047 seconds | 0.044–0.109 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/Q05/workflow/default/deno` |
| — | bun | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/Q05/workflow/default/bun` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/Q05/workflow/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/Q05/workflow/default/node` |
- Notes / failure reason: enojs has no built-in fmt/lint subcommands (only external npm tools; Deno exposes native `deno fmt` + `deno lint`).

### R01 — Modules / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 74.935 milliseconds | 73.352–76.672 | — | — | 48.2 | leader | PASS | `../quick-pack2-20261229/raw/R01/portable/default/bun` |
| 2 | enojs | 96.456 milliseconds | 95.101–98.160 | — | — | 54.1 | clear_difference | PASS | `../quick-pack2-20261229/raw/R01/portable/default/enojs` |
| 3 | deno | 99.151 milliseconds | 97.352–101.121 | — | — | 65.8 | clear_difference | PASS | `../quick-pack2-20261229/raw/R01/portable/default/deno` |
| 4 | node | 154.697 milliseconds | 151.682–158.783 | — | — | 81.5 | clear_difference | PASS | `../quick-pack2-20261229/raw/R01/portable/default/node` |
- EnoJS gap to observed leader: **28.72% more than leader** (inference: `clear_difference`)

### R02 — Modules / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.248 milliseconds | 0.230–0.285 | — | — | 21.6 | leader | PASS | `../full-core-20261229/raw/R02/portable/default/bun` |
| 2 | enojs | 0.719 milliseconds | 0.683–0.779 | — | — | 28.8 | clear_difference | PASS | `../full-core-20261229/raw/R02/portable/default/enojs` |
| 3 | deno | 0.762 milliseconds | 0.736–0.797 | — | — | 45.7 | clear_difference | PASS | `../full-core-20261229/raw/R02/portable/default/deno` |
| 4 | node | 0.986 milliseconds | 0.867–1.185 | — | — | 64.0 | clear_difference | PASS | `../full-core-20261229/raw/R02/portable/default/node` |
- EnoJS gap to observed leader: **190.42% more than leader** (inference: `clear_difference`)

### R03 — Modules / portable / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/R03/portable/default/bun` |
| — | deno | 83.333 percent | 83.333–83.333 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/R03/portable/default/deno` |
| — | enojs | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/R03/portable/default/enojs` |
| — | node | 83.333 percent | 83.333–83.333 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/R03/portable/default/node` |

### R04 — Modules / portable / default (operations/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 731781.213 operations/s | 727399.374–735112.134 | — | — | 42.6 | leader | PASS | `../full-core-20261229/raw/R04/portable/default/bun` |
| 2 | deno | 515100.557 operations/s | 513232.099–526780.149 | — | — | 49.6 | clear_difference | PASS | `../full-core-20261229/raw/R04/portable/default/deno` |
| 3 | node | 449052.600 operations/s | 444956.587–455065.578 | — | — | 65.9 | clear_difference | PASS | `../full-core-20261229/raw/R04/portable/default/node` |
| 4 | enojs | 245970.433 operations/s | 242104.127–246965.521 | — | — | 64.2 | clear_difference | PASS | `../full-core-20261229/raw/R04/portable/default/enojs` |
- EnoJS gap to observed leader: **66.39% below leader** (inference: `clear_difference`)

### S01 — HTTP / native / c1 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 35711.161 requests/s | 22808.970–37443.851 | 0.053 | 0.087 | 46.3 | leader | PASS | `../quick-http-v2-20261229/raw/S01/native/c1/bun` |
| 2 | node | 27610.595 requests/s | 18127.230–30495.509 | 0.065 | 0.140 | 89.5 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S01/native/c1/node` |
| 3 | deno | 23020.102 requests/s | 13356.995–29378.182 | 0.070 | 0.208 | 59.8 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S01/native/c1/deno` |
| 4 | enojs | 14272.120 requests/s | 8879.299–17478.090 | 0.134 | 0.293 | 74.9 | clear_difference | PASS | `../quick-http-v2-20261229/raw/S01/native/c1/enojs` |
- EnoJS gap to observed leader: **60.03% below leader** (inference: `clear_difference`)

### S01 — HTTP / native / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 101516.032 requests/s | 89749.103–114733.379 | 0.347 | 0.877 | 46.3 | leader | PASS | `../quick-http-v3-20261229/raw/S01/native/c16/bun` |
| 2 | deno | 99681.279 requests/s | 83253.997–110132.520 | 0.351 | 0.945 | 60.1 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/native/c16/deno` |
| 3 | node | 92857.000 requests/s | 80435.392–97956.693 | 0.360 | 0.859 | 87.7 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/native/c16/node` |
| 4 | enojs | 30355.999 requests/s | 24969.483–35388.970 | 1.036 | 2.932 | 74.3 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/native/c16/enojs` |
- EnoJS gap to observed leader: **70.10% below leader** (inference: `clear_difference`)

### S01 — HTTP / native / c16_enoh (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 113323.606 requests/s | 110251.534–118664.156 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S01_ENOH/native/c16_enoh/deno` |
| 2 | bun | 101560.446 requests/s | 92235.751–131957.041 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S01_ENOH/native/c16_enoh/bun` |
| 3 | node | 91493.986 requests/s | 88838.232–102756.378 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S01_ENOH/native/c16_enoh/node` |
| 4 | enojs | 77292.602 requests/s | 74180.258–81450.926 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S01_ENOH/native/c16_enoh/enojs` |
- EnoJS gap to observed leader: **31.79% below leader** (inference: `clear_difference`)

### S01 — HTTP / native / c64 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 109987.429 requests/s | 95513.338–114033.329 | 1.456 | 3.194 | 46.2 | leader | PASS | `../quick-http-v3-20261229/raw/S01/native/c64/bun` |
| 2 | deno | 109210.134 requests/s | 99640.758–114494.023 | 1.442 | 3.158 | 61.1 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/native/c64/deno` |
| 3 | node | 97267.848 requests/s | 89801.329–111162.368 | 1.583 | 3.250 | 95.7 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/native/c64/node` |
| 4 | enojs | 34769.312 requests/s | 32224.935–35667.394 | 3.710 | 6.427 | 75.2 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/native/c64/enojs` |
- EnoJS gap to observed leader: **68.39% below leader** (inference: `clear_difference`)

### S01 — HTTP / portable / c1 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 28248.084 requests/s | 24435.561–35463.150 | 0.050 | 0.064 | 59.0 | leader | PASS | `../quick-http-v2-20261229/raw/S01/portable/c1/deno` |
| 2 | node | 28118.013 requests/s | 24850.798–31432.622 | 0.053 | 0.078 | 92.2 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S01/portable/c1/node` |
| 3 | bun | 25587.734 requests/s | 24466.508–41631.620 | 0.052 | 0.074 | 51.3 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S01/portable/c1/bun` |
| 4 | enojs | 16532.946 requests/s | 14729.375–17213.576 | 0.086 | 0.181 | 74.6 | clear_difference | PASS | `../quick-http-v2-20261229/raw/S01/portable/c1/enojs` |
- EnoJS gap to observed leader: **41.47% below leader** (inference: `clear_difference`)

### S01 — HTTP / portable / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 110002.916 requests/s | 102607.120–118009.906 | 0.303 | 0.716 | 60.0 | leader | PASS | `../quick-http-v3-20261229/raw/S01/portable/c16/deno` |
| 2 | bun | 102329.148 requests/s | 94927.524–121167.648 | 0.341 | 0.860 | 51.2 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/portable/c16/bun` |
| 3 | node | 85054.707 requests/s | 84251.675–96473.049 | 0.396 | 0.998 | 96.8 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/portable/c16/node` |
| 4 | enojs | 35439.210 requests/s | 28794.872–36494.199 | 0.705 | 2.050 | 74.3 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/portable/c16/enojs` |
- EnoJS gap to observed leader: **67.78% below leader** (inference: `clear_difference`)

### S01 — HTTP / portable / c16_enoh (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 106865.350 requests/s | 102074.018–128731.159 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S01_ENOH/portable/c16_enoh/deno` |
| 2 | bun | 103360.421 requests/s | 97591.051–107832.931 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S01_ENOH/portable/c16_enoh/bun` |
| 3 | node | 92049.836 requests/s | 85066.585–97194.968 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S01_ENOH/portable/c16_enoh/node` |
| 4 | enojs | 80696.432 requests/s | 75451.576–82875.504 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S01_ENOH/portable/c16_enoh/enojs` |
- EnoJS gap to observed leader: **24.49% below leader** (inference: `clear_difference`)

### S01 — HTTP / portable / c64 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 113746.198 requests/s | 98009.265–125425.288 | 1.485 | 3.650 | 60.5 | leader | PASS | `../quick-http-v3-20261229/raw/S01/portable/c64/deno` |
| 2 | bun | 110013.056 requests/s | 100606.172–116247.036 | 1.500 | 3.260 | 51.9 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S01/portable/c64/bun` |
| 3 | node | 85064.246 requests/s | 80149.089–89775.677 | 1.925 | 3.795 | 99.5 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/portable/c64/node` |
| 4 | enojs | 37129.418 requests/s | 28123.212–39059.721 | 3.418 | 5.655 | 74.9 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S01/portable/c64/enojs` |
- EnoJS gap to observed leader: **67.36% below leader** (inference: `clear_difference`)

### S02 — HTTP / native / c1 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 28948.993 requests/s | 24192.682–34617.869 | 0.053 | 0.113 | 90.0 | leader | PASS | `../quick-http-v2-20261229/raw/S02/native/c1/node` |
| 2 | bun | 28883.004 requests/s | 23331.829–39322.695 | 0.051 | 0.082 | 47.5 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S02/native/c1/bun` |
| 3 | deno | 24659.835 requests/s | 21472.573–34953.746 | 0.059 | 0.089 | 58.3 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S02/native/c1/deno` |
| 4 | enojs | 11758.071 requests/s | 9623.379–12807.978 | 0.125 | 0.283 | 78.6 | clear_difference | PASS | `../quick-http-v2-20261229/raw/S02/native/c1/enojs` |
- EnoJS gap to observed leader: **59.38% below leader** (inference: `clear_difference`)

### S02 — HTTP / native / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 108221.470 requests/s | 93779.917–112406.202 | 0.317 | 0.719 | 47.2 | leader | PASS | `../quick-http-v3-20261229/raw/S02/native/c16/bun` |
| 2 | deno | 104711.985 requests/s | 96188.412–109689.595 | 0.322 | 0.779 | 59.1 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S02/native/c16/deno` |
| 3 | node | 91475.213 requests/s | 79316.649–91697.060 | 0.361 | 0.863 | 89.2 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/native/c16/node` |
| 4 | enojs | 20311.016 requests/s | 16673.983–22654.492 | 1.166 | 4.861 | 79.7 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/native/c16/enojs` |
- EnoJS gap to observed leader: **81.23% below leader** (inference: `clear_difference`)

### S02 — HTTP / native / c16_enoh (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 99387.338 requests/s | 97324.945–103605.581 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S02_ENOH/native/c16_enoh/deno` |
| 2 | bun | 97275.141 requests/s | 92934.169–100128.664 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S02_ENOH/native/c16_enoh/bun` |
| 3 | node | 86231.416 requests/s | 82889.927–86759.835 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S02_ENOH/native/c16_enoh/node` |
| 4 | enojs | 34564.637 requests/s | 33058.765–34935.611 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S02_ENOH/native/c16_enoh/enojs` |
- EnoJS gap to observed leader: **65.22% below leader** (inference: `clear_difference`)

### S02 — HTTP / native / c64 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 108873.784 requests/s | 106320.162–114598.217 | 1.453 | 3.231 | 59.5 | leader | PASS | `../quick-http-v3-20261229/raw/S02/native/c64/deno` |
| 2 | bun | 104378.502 requests/s | 99273.446–110880.981 | 1.574 | 3.243 | 47.1 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S02/native/c64/bun` |
| 3 | node | 88289.675 requests/s | 83510.618–93661.307 | 1.807 | 3.576 | 95.9 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/native/c64/node` |
| 4 | enojs | 21673.364 requests/s | 19586.573–22716.771 | 4.783 | 20.793 | 80.5 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/native/c64/enojs` |
- EnoJS gap to observed leader: **80.09% below leader** (inference: `clear_difference`)

### S02 — HTTP / portable / c1 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 30655.147 requests/s | 26364.289–38787.099 | 0.059 | 0.122 | 53.1 | leader | PASS | `../quick-http-v2-20261229/raw/S02/portable/c1/bun` |
| 2 | deno | 25001.247 requests/s | 17141.468–31507.433 | 0.054 | 0.106 | 58.6 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S02/portable/c1/deno` |
| 3 | node | 22835.170 requests/s | 19627.046–29724.534 | 0.080 | 0.208 | 93.5 | inconclusive | PASS | `../quick-http-v2-20261229/raw/S02/portable/c1/node` |
| 4 | enojs | 12873.128 requests/s | 8639.086–15602.335 | 0.180 | 0.384 | 74.6 | clear_difference | PASS | `../quick-http-v2-20261229/raw/S02/portable/c1/enojs` |
- EnoJS gap to observed leader: **58.01% below leader** (inference: `clear_difference`)

### S02 — HTTP / portable / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 108574.063 requests/s | 104532.686–110391.160 | 0.320 | 0.762 | 60.1 | leader | PASS | `../quick-http-v3-20261229/raw/S02/portable/c16/deno` |
| 2 | bun | 104716.723 requests/s | 101480.881–108404.852 | 0.334 | 0.786 | 53.7 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S02/portable/c16/bun` |
| 3 | node | 87894.478 requests/s | 84321.461–94622.735 | 0.368 | 0.895 | 100.2 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/portable/c16/node` |
| 4 | enojs | 33372.360 requests/s | 28438.545–35690.860 | 0.787 | 2.050 | 74.9 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/portable/c16/enojs` |
- EnoJS gap to observed leader: **69.26% below leader** (inference: `clear_difference`)

### S02 — HTTP / portable / c16_enoh (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 109459.841 requests/s | 100788.899–124186.194 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S02_ENOH/portable/c16_enoh/deno` |
| 2 | bun | 95713.571 requests/s | 93216.375–143074.416 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S02_ENOH/portable/c16_enoh/bun` |
| 3 | node | 84730.915 requests/s | 80338.863–86277.636 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S02_ENOH/portable/c16_enoh/node` |
| 4 | enojs | 74503.345 requests/s | 71667.733–78401.295 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S02_ENOH/portable/c16_enoh/enojs` |
- EnoJS gap to observed leader: **31.94% below leader** (inference: `clear_difference`)

### S02 — HTTP / portable / c64 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 113533.005 requests/s | 106545.089–124897.238 | 1.426 | 3.484 | 60.5 | leader | PASS | `../quick-http-v3-20261229/raw/S02/portable/c64/deno` |
| 2 | bun | 105812.920 requests/s | 104874.751–129964.498 | 1.497 | 3.061 | 53.5 | inconclusive | PASS | `../quick-http-v3-20261229/raw/S02/portable/c64/bun` |
| 3 | node | 87987.133 requests/s | 87042.900–91530.608 | 1.755 | 3.483 | 100.6 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/portable/c64/node` |
| 4 | enojs | 34316.806 requests/s | 31284.721–35419.373 | 3.487 | 6.208 | 75.7 | clear_difference | PASS | `../quick-http-v3-20261229/raw/S02/portable/c64/enojs` |
- EnoJS gap to observed leader: **69.77% below leader** (inference: `clear_difference`)

### S03 — HTTP / native / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 91558.539 requests/s | 90913.650–114673.017 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S03/native/c16/deno` |
| 2 | bun | 88469.033 requests/s | 86673.490–94127.223 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S03/native/c16/bun` |
| 3 | node | 82885.601 requests/s | 81561.102–83642.300 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S03/native/c16/node` |
| 4 | enojs | 33061.582 requests/s | 32607.030–33095.339 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S03/native/c16/enojs` |
- EnoJS gap to observed leader: **63.89% below leader** (inference: `clear_difference`)

### S03 — HTTP / portable / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 93576.076 requests/s | 72365.660–116165.039 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S03/portable/c16/deno` |
| 2 | bun | 89144.955 requests/s | 85903.767–94884.062 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S03/portable/c16/bun` |
| 3 | node | 80715.229 requests/s | 77186.300–87415.177 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S03/portable/c16/node` |
| 4 | enojs | 61429.339 requests/s | 59387.371–62157.789 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S03/portable/c16/enojs` |
- EnoJS gap to observed leader: **34.35% below leader** (inference: `clear_difference`)

### S04 — HTTP / native / 1k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 79515.930 requests/s | 76848.399–81746.400 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S04_1K/native/1k_c16/bun` |
| 2 | node | 72865.604 requests/s | 69853.577–88121.427 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S04_1K/native/1k_c16/node` |
| 3 | deno | 72837.027 requests/s | 69350.974–79099.196 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S04_1K/native/1k_c16/deno` |
| 4 | enojs | 31620.036 requests/s | 29777.185–32204.380 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_1K/native/1k_c16/enojs` |
- EnoJS gap to observed leader: **60.23% below leader** (inference: `clear_difference`)

### S04 — HTTP / native / 64k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 28452.463 requests/s | 23996.755–37001.315 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S04_64K/native/64k_c16/deno` |
| 2 | bun | 27958.640 requests/s | 26007.690–32458.595 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S04_64K/native/64k_c16/bun` |
| 3 | node | 23511.263 requests/s | 19241.736–27132.102 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_64K/native/64k_c16/node` |
| 4 | enojs | 8270.915 requests/s | 8200.499–9488.395 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_64K/native/64k_c16/enojs` |
- EnoJS gap to observed leader: **70.93% below leader** (inference: `clear_difference`)

### S04 — HTTP / portable / 1k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 71918.602 requests/s | 64898.963–76624.922 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S04_1K/portable/1k_c16/bun` |
| 2 | deno | 67049.908 requests/s | 60017.685–80445.660 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S04_1K/portable/1k_c16/deno` |
| 3 | node | 57900.097 requests/s | 54241.973–63074.894 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_1K/portable/1k_c16/node` |
| 4 | enojs | 25578.461 requests/s | 25192.829–30166.037 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_1K/portable/1k_c16/enojs` |
- EnoJS gap to observed leader: **64.43% below leader** (inference: `clear_difference`)

### S04 — HTTP / portable / 64k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 33942.247 requests/s | 30343.385–37415.526 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S04_64K/portable/64k_c16/bun` |
| 2 | deno | 30153.069 requests/s | 29966.628–31397.250 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S04_64K/portable/64k_c16/deno` |
| 3 | node | 23957.911 requests/s | 20684.390–24781.278 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_64K/portable/64k_c16/node` |
| 4 | enojs | 10156.837 requests/s | 9855.327–10236.278 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S04_64K/portable/64k_c16/enojs` |
- EnoJS gap to observed leader: **70.08% below leader** (inference: `clear_difference`)

### S05 — HTTP / portable / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 71212.699 requests/s | 66498.742–74772.987 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S05/portable/c16/bun` |
| 2 | deno | 49074.290 requests/s | 44898.255–51008.756 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S05/portable/c16/deno` |
| 3 | node | 38722.981 requests/s | 33609.535–44304.012 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S05/portable/c16/node` |
| 4 | enojs | 17726.026 requests/s | 16685.161–18317.440 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S05/portable/c16/enojs` |
- EnoJS gap to observed leader: **75.11% below leader** (inference: `clear_difference`)

### S06 — HTTP / native / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 7.994 MiB/s | 7.994–7.998 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/S06/native/default/bun` |
| 1 | deno | 7.998 MiB/s | 7.997–7.998 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S06/native/default/deno` |
| 1 | node | 7.994 MiB/s | 7.993–7.994 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/S06/native/default/node` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/S06/native/default/enojs` |
- Notes / failure reason: UNSUPPORTED_NATIVE_STREAMING: eno:http buffers whole request/response payloads without ReadableStream/drain backpressure

### S06 — HTTP / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 7.994 MiB/s | 7.991–7.994 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/S06/portable/default/bun` |
| 1 | deno | 7.995 MiB/s | 7.988–7.997 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S06/portable/default/deno` |
| 1 | enojs | 7.963 MiB/s | 7.958–7.975 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/S06/portable/default/enojs` |
| 1 | node | 7.993 MiB/s | 7.991–7.994 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/S06/portable/default/node` |
- EnoJS gap to observed leader: **0.40% below leader** (inference: `confirmed_tie`)

### S07 — HTTP / native / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1059.534 MiB/s | 1019.544–1109.282 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S07/native/default/bun` |
| 2 | node | 845.459 MiB/s | 739.936–908.680 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S07/native/default/node` |
| 3 | deno | 695.249 MiB/s | 364.593–733.074 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S07/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/S07/native/default/enojs` |
- Notes / failure reason: UNSUPPORTED_NATIVE_STREAMING: eno:http buffers whole request/response payloads without ReadableStream/drain backpressure

### S07 — HTTP / portable / default (MiB/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 889.568 MiB/s | 778.780–916.922 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S07/portable/default/node` |
| 2 | bun | 819.190 MiB/s | 756.995–872.876 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S07/portable/default/bun` |
| 3 | deno | 759.530 MiB/s | 687.142–782.345 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S07/portable/default/deno` |
| 4 | enojs | 346.244 MiB/s | 311.271–365.638 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S07/portable/default/enojs` |
- EnoJS gap to observed leader: **61.08% below leader** (inference: `clear_difference`)

### S08 — HTTP / native / 1m_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 2645.510 requests/s | 1995.081–3072.791 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_1M/native/1m_c16/node` |
| 2 | enojs | 2595.960 requests/s | 2299.340–2655.268 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_1M/native/1m_c16/enojs` |
| 3 | bun | 2440.821 requests/s | 2280.918–2623.428 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_1M/native/1m_c16/bun` |
| 4 | deno | 2180.367 requests/s | 1957.366–2412.918 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_1M/native/1m_c16/deno` |
- EnoJS gap to observed leader: **1.87% below leader** (inference: `inconclusive`)

### S08 — HTTP / native / 4k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 72762.303 requests/s | 69906.910–77957.842 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_4K/native/4k_c16/bun` |
| 2 | node | 67178.711 requests/s | 61417.203–67900.215 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_4K/native/4k_c16/node` |
| 3 | deno | 63252.876 requests/s | 62521.691–68706.099 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_4K/native/4k_c16/deno` |
| 4 | enojs | 35185.314 requests/s | 33546.782–37160.859 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_4K/native/4k_c16/enojs` |
- EnoJS gap to observed leader: **51.64% below leader** (inference: `clear_difference`)

### S08 — HTTP / native / range_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 67018.069 requests/s | 63578.788–83080.618 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_RANGE/native/range_c16/bun` |
| 2 | node | 63346.898 requests/s | 60316.866–69794.191 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_RANGE/native/range_c16/node` |
| 3 | deno | 57222.251 requests/s | 54753.540–60680.185 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_RANGE/native/range_c16/deno` |
| 4 | enojs | 32741.491 requests/s | 31915.001–34122.104 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_RANGE/native/range_c16/enojs` |
- EnoJS gap to observed leader: **51.15% below leader** (inference: `clear_difference`)

### S08 — HTTP / portable / 1m_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 2834.110 requests/s | 2616.000–3240.788 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_1M/portable/1m_c16/node` |
| 2 | bun | 2521.949 requests/s | 2312.537–2755.372 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_1M/portable/1m_c16/bun` |
| 3 | enojs | 2260.978 requests/s | 1994.006–2589.103 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_1M/portable/1m_c16/enojs` |
| 4 | deno | 2020.068 requests/s | 1914.393–2129.366 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_1M/portable/1m_c16/deno` |
- EnoJS gap to observed leader: **20.22% below leader** (inference: `clear_difference`)

### S08 — HTTP / portable / 4k_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 71096.124 requests/s | 69194.686–84362.293 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_4K/portable/4k_c16/bun` |
| 2 | node | 64513.953 requests/s | 63211.422–108712.902 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_4K/portable/4k_c16/node` |
| 3 | deno | 60175.966 requests/s | 49171.301–71023.651 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_4K/portable/4k_c16/deno` |
| 4 | enojs | 54553.023 requests/s | 49583.306–68400.360 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_4K/portable/4k_c16/enojs` |
- EnoJS gap to observed leader: **23.27% below leader** (inference: `inconclusive`)

### S08 — HTTP / portable / range_c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 69324.318 requests/s | 67117.643–70816.770 | — | — | — | leader | PASS | `../full-extra-20261229/raw/S08_RANGE/portable/range_c16/bun` |
| 2 | deno | 61711.989 requests/s | 52421.049–69408.276 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_RANGE/portable/range_c16/deno` |
| 3 | node | 60307.412 requests/s | 56679.879–70312.252 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/S08_RANGE/portable/range_c16/node` |
| 4 | enojs | 46192.265 requests/s | 45038.598–49527.865 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/S08_RANGE/portable/range_c16/enojs` |
- EnoJS gap to observed leader: **33.37% below leader** (inference: `clear_difference`)

### S09 — HTTP / native / new_conn (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 1994.570 requests/s | 1966.652–2020.870 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S09/native/new_conn/node` |
| 2 | bun | 1896.885 requests/s | 1869.411–1946.586 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S09/native/new_conn/bun` |
| 3 | deno | 1866.524 requests/s | 1788.237–1923.337 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S09/native/new_conn/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/S09/native/new_conn/enojs` |
- Notes / failure reason: Get "https://127.0.0.1:51847/plain": context deadline exceeded (Client.Timeout exceeded while awaiting headers); Get "https://127.0.0.1:51847/plain": context deadline exceeded (Client.Timeout exceeded while awaiting head

### S09 — HTTP / native / persistent (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | deno | 104880.506 requests/s | 94694.956–107542.854 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S09/native/persistent/deno` |
| 2 | bun | 96278.798 requests/s | 93470.667–116023.391 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S09/native/persistent/bun` |
| 3 | node | 78957.437 requests/s | 77629.413–82830.451 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S09/native/persistent/node` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/S09/native/persistent/enojs` |
- Notes / failure reason: Get "https://127.0.0.1:42309/plain": context deadline exceeded (Client.Timeout exceeded while awaiting headers); Get "https://127.0.0.1:42309/plain": context deadline exceeded (Client.Timeout exceeded while awaiting head

### S10 — HTTP / native / c16 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 73203.612 requests/s | 68693.472–75562.433 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S10/native/c16/bun` |
| 2 | node | 69804.941 requests/s | 66094.981–72801.514 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S10/native/c16/node` |
| 3 | deno | 52107.753 requests/s | 49975.376–54861.362 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S10/native/c16/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/S10/native/c16/enojs` |
- Notes / failure reason: validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation 

### S10 — HTTP / native / c4 (valid requests/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 71914.621 requests/s | 67913.911–86238.800 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/S10/native/c4/bun` |
| 2 | node | 70508.354 requests/s | 63191.328–71558.777 | — | — | — | inconclusive | PASS | `../full-wave2-20261229/raw/S10/native/c4/node` |
| 3 | deno | 47502.324 requests/s | 43528.389–48632.926 | — | — | — | clear_difference | PASS | `../full-wave2-20261229/raw/S10/native/c4/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/S10/native/c4/enojs` |
- Notes / failure reason: validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation failed; validation 

### S11 — HTTP / native / default (p99 latency ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 2.849 ms | 2.849–2.849 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/S11/native/default/node` |
| 2 | bun | 57.780 ms | 57.780–57.780 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/S11/native/default/bun` |
| 3 | deno | 67.551 ms | 67.551–67.551 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/S11/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/S11/native/default/enojs` |
- Notes / failure reason: S11 timed out

### S11 — HTTP / portable / default (p99 latency ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 66.453 ms | 66.453–66.453 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/S11/portable/default/bun` |
| 2 | deno | 67.679 ms | 67.679–67.679 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/S11/portable/default/deno` |
| 3 | node | 70.621 ms | 70.621–70.621 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/S11/portable/default/node` |
| 4 | enojs | 24617.547 ms | 24617.547–24617.547 | — | — | — | inconclusive | PASS | `../full-wave3-soak-20261229/raw/S11/portable/default/enojs` |
- EnoJS gap to observed leader: **36945.12% more than leader** (inference: `inconclusive`)

### S12 — HTTP / native / default (recovery seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.000 seconds | 0.000–0.000 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/S12/native/default/bun` |
| 1 | deno | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/native/default/deno` |
| 1 | enojs | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/native/default/enojs` |
| 1 | node | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/native/default/node` |

### S12 — HTTP / portable / default (recovery seconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 0.000 seconds | 0.000–0.000 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/S12/portable/default/bun` |
| 1 | deno | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/portable/default/deno` |
| 1 | enojs | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/portable/default/enojs` |
| 1 | node | 0.000 seconds | 0.000–0.000 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/S12/portable/default/node` |

### T01 — TypeScript / portable / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 6.809 milliseconds | 5.939–7.587 | — | — | — | leader | PASS | `../quick-startup-20261229/raw/T01/bun` |
| 2 | deno | 19.133 milliseconds | 16.794–23.011 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/T01/deno` |
| 3 | enojs | 20.114 milliseconds | 18.637–22.965 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/T01/enojs` |
| 4 | node | 67.733 milliseconds | 62.037–72.806 | — | — | — | clear_difference | PASS | `../quick-startup-20261229/raw/T01/node` |
- EnoJS gap to observed leader: **195.38% more than leader** (inference: `clear_difference`)

### T01 — TypeScript / portable / prebuilt_js (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 4.261 milliseconds | 4.192–4.866 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/T01/portable/prebuilt_js/bun` |
| 2 | enojs | 11.424 milliseconds | 10.669–11.833 | — | — | — | clear_difference | PASS | `../quick-pack2-20261229/raw/T01/portable/prebuilt_js/enojs` |
| 3 | deno | 14.173 milliseconds | 14.036–15.335 | — | — | — | clear_difference | PASS | `../quick-pack2-20261229/raw/T01/portable/prebuilt_js/deno` |
| 4 | node | 28.852 milliseconds | 27.918–29.664 | — | — | 48.5 | clear_difference | PASS | `../quick-pack2-20261229/raw/T01/portable/prebuilt_js/node` |
- EnoJS gap to observed leader: **168.12% more than leader** (inference: `clear_difference`)

### T02 — TypeScript / native / enum (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 4.396 milliseconds | 3.888–5.182 | — | — | — | leader | PASS | `../full-core-20261229/raw/T02/native/enum/bun` |
| 2 | enojs | 14.086 milliseconds | 13.293–15.470 | — | — | 31.5 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/enum/enojs` |
| 3 | deno | 16.921 milliseconds | 15.692–18.449 | — | — | 25.6 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/enum/deno` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-core-20261229/raw/T02/native/enum/node` |
- EnoJS gap to observed leader: **220.42% more than leader** (inference: `clear_difference`)

### T02 — TypeScript / native / param_prop (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 4.652 milliseconds | 4.135–5.418 | — | — | — | leader | PASS | `../full-core-20261229/raw/T02/native/param_prop/bun` |
| 2 | enojs | 13.849 milliseconds | 13.356–14.759 | — | — | 34.7 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/param_prop/enojs` |
| 3 | deno | 17.200 milliseconds | 16.169–18.617 | — | — | 23.7 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/param_prop/deno` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-core-20261229/raw/T02/native/param_prop/node` |
- EnoJS gap to observed leader: **197.69% more than leader** (inference: `clear_difference`)

### T02 — TypeScript / native / tsx (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 4.400 milliseconds | 3.807–5.404 | — | — | — | leader | PASS | `../full-core-20261229/raw/T02/native/tsx/bun` |
| 2 | enojs | 13.433 milliseconds | 12.982–15.099 | — | — | 33.7 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/tsx/enojs` |
| 3 | deno | 15.337 milliseconds | 14.191–15.547 | — | — | 26.6 | clear_difference | PASS | `../full-core-20261229/raw/T02/native/tsx/deno` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-core-20261229/raw/T02/native/tsx/node` |
- EnoJS gap to observed leader: **205.32% more than leader** (inference: `clear_difference`)

### T03 — TypeScript / workflow / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 163.608 milliseconds | 144.681–220.095 | — | — | — | leader | PASS | `../full-apps-workers-20261229/raw/T03/workflow/default/node` |
| 2 | deno | 405.951 milliseconds | 383.769–444.458 | — | — | — | clear_difference | PASS | `../full-apps-workers-20261229/raw/T03/workflow/default/deno` |
| — | bun | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-apps-workers-20261229/raw/T03/workflow/default/bun` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-apps-workers-20261229/raw/T03/workflow/default/enojs` |
- Notes / failure reason: enojs strips TypeScript types at load time without built-in static type checking (workflow requires external tsc).

### T04 — TypeScript / native / default (milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 14.422 milliseconds | 13.582–54.715 | — | — | — | leader | PASS | `../full-extra-20261229/raw/T04/native/default/bun` |
| 2 | enojs | 24.515 milliseconds | 23.999–37.668 | — | — | — | inconclusive | PASS | `../full-extra-20261229/raw/T04/native/default/enojs` |
| 3 | node | 76.262 milliseconds | 71.750–137.493 | — | — | — | clear_difference | PASS | `../full-extra-20261229/raw/T04/native/default/node` |
| — | deno | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-extra-20261229/raw/T04/native/default/deno` |
- EnoJS gap to observed leader: **69.98% more than leader** (inference: `inconclusive`)

### T05 — TypeScript / workflow / default (p95 milliseconds, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | node | 73.008 ms | 65.676–76.164 | — | — | — | leader | PASS | `../full-wave2-workflows-20261229/raw/T05/workflow/default/node` |
| 2 | deno | 416.480 ms | 400.469–432.909 | — | — | — | clear_difference | PASS | `../full-wave2-workflows-20261229/raw/T05/workflow/default/deno` |
| — | bun | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/T05/workflow/default/bun` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-workflows-20261229/raw/T05/workflow/default/enojs` |
- Notes / failure reason: enojs strips TypeScript types at load time without built-in static incremental type-checking.

### W01 — WebSocket / native / default (p99 RTT ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 3.761 ms | 0.949–9.902 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/W01/native/default/bun` |
| 2 | deno | 12.876 ms | 3.737–14.025 | — | — | — | inconclusive | PASS | `../quick-pack2-20261229/raw/W01/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../quick-pack2-20261229/raw/W01/native/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../quick-pack2-20261229/raw/W01/native/default/node` |
- Notes / failure reason: Runtime does not expose a native WebSocket server API.

### W01 — WebSocket / portable / default (p99 RTT ms, lower is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 1.991 ms | 0.731–3.323 | — | — | — | leader | PASS | `../quick-pack2-20261229/raw/W01/portable/default/bun` |
| 2 | node | 2.815 ms | 2.074–6.884 | — | — | — | inconclusive | PASS | `../quick-pack2-20261229/raw/W01/portable/default/node` |
| 3 | deno | 2.852 ms | 1.801–3.624 | — | — | — | inconclusive | PASS | `../quick-pack2-20261229/raw/W01/portable/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../quick-pack2-20261229/raw/W01/portable/default/enojs` |
- Notes / failure reason: bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" e

### W02 — WebSocket / native / default (valid delivered messages/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 10190.006 messages/s | 10187.583–10192.157 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/W02/native/default/bun` |
| 1 | deno | 10188.236 messages/s | 10184.483–10189.774 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/W02/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/W02/native/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave2-20261229/raw/W02/native/default/node` |
- Notes / failure reason: UNSUPPORTED_NATIVE_WS_SERVER

### W02 — WebSocket / portable / default (valid delivered messages/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 10188.374 messages/s | 10185.268–10188.933 | — | — | — | leader | PASS | `../full-wave2-20261229/raw/W02/portable/default/bun` |
| 1 | deno | 10186.174 messages/s | 10181.823–10186.970 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/W02/portable/default/deno` |
| 1 | node | 10186.331 messages/s | 10169.836–10188.892 | — | — | — | confirmed_tie | PASS | `../full-wave2-20261229/raw/W02/portable/default/node` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_CORRECTNESS | `../full-wave2-20261229/raw/W02/portable/default/enojs` |
- Notes / failure reason: bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HT

### W03 — WebSocket / native / default (successful sessions/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 100.014 sessions/s | 100.013–100.014 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/W03/native/default/bun` |
| 1 | deno | 100.013 sessions/s | 100.011–100.015 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/W03/native/default/deno` |
| — | enojs | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave3-soak-20261229/raw/W03/native/default/enojs` |
| — | node | — | — | — | — | — | not_ranked | UNSUPPORTED | `../full-wave3-soak-20261229/raw/W03/native/default/node` |
- Notes / failure reason: Runtime does not expose a native WebSocket server API.

### W03 — WebSocket / portable / default (successful sessions/s, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| 1 | bun | 100.014 sessions/s | 100.012–100.015 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/W03/portable/default/bun` |
| 1 | deno | 100.014 sessions/s | 100.012–100.015 | — | — | — | leader | PASS | `../full-wave3-soak-20261229/raw/W03/portable/default/deno` |
| 1 | node | 100.013 sessions/s | 100.012–100.015 | — | — | — | confirmed_tie | PASS | `../full-wave3-soak-20261229/raw/W03/portable/default/node` |
| — | enojs | — | — | — | — | — | not_ranked | FAILED_RUNTIME | `../full-wave3-soak-20261229/raw/W03/portable/default/enojs` |
- Notes / failure reason: bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; bad status line: "HTTP/1.1 426 OK\r\n" err=<nil>; 

### X01 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 78.788 pass percentage | 78.788–78.788 | — | — | — | not_ranked | PASS | `../quick-x01-20261229/raw/X01/conformance/default/bun` |
| — | deno | 93.939 pass percentage | 93.939–93.939 | — | — | — | not_ranked | PASS | `../quick-x01-20261229/raw/X01/conformance/default/deno` |
| — | enojs | 96.465 pass percentage | 96.465–96.465 | — | — | — | not_ranked | PASS | `../quick-x01-20261229/raw/X01/conformance/default/enojs` |
| — | node | 96.465 pass percentage | 96.465–96.465 | — | — | — | not_ranked | PASS | `../quick-x01-20261229/raw/X01/conformance/default/node` |
- Notes / failure reason: Seeded 200/20698 representative Test262 language tests (commit 3bdf15a6e251): eligible=198, pass=191, fail=7, skipped_host=2.

### X02 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 78.070 percent | 78.070–78.070 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X02/conformance/default/bun` |
| — | deno | 71.053 percent | 71.053–71.053 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X02/conformance/default/deno` |
| — | enojs | 6.140 percent | 6.140–6.140 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X02/conformance/default/enojs` |
| — | node | 85.088 percent | 85.088–85.088 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X02/conformance/default/node` |
- Notes / failure reason: WPT commit 268d47fe0e5c selected applicable tests: eligible=114, pass=7, fail=107, browser_nonapplicable_filtered=57.

### X03 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 0.000 percent | 0.000–0.000 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X03/conformance/default/bun` |
| — | deno | 0.000 percent | 0.000–0.000 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X03/conformance/default/deno` |
| — | enojs | 0.000 percent | 0.000–0.000 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X03/conformance/default/enojs` |
| — | node | 88.800 percent | 88.800–88.800 | — | — | — | not_ranked | PASS | `../full-wave2-conformance-20261229/raw/X03/conformance/default/node` |
- Notes / failure reason: Node core commit ff3476cae8c6 selected parallel tests (no --expose-internals): eligible=125, pass=0, fail=125, excluded_internal=133.

### X04 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 87.500 percent | 87.500–87.500 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X04/conformance/default/bun` |
| — | deno | 87.500 percent | 87.500–87.500 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X04/conformance/default/deno` |
| — | enojs | 75.000 percent | 75.000–75.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X04/conformance/default/enojs` |
| — | node | 87.500 percent | 87.500–87.500 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X04/conformance/default/node` |
- Notes / failure reason: Tested installed deps (hono,zod,pg,ws,react,typescript,lodash-es,esbuild); undici/commander not in package.json.

### X05 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X05/conformance/default/bun` |
| — | deno | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X05/conformance/default/deno` |
| — | enojs | 66.667 percent | 66.667–66.667 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X05/conformance/default/enojs` |
| — | node | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X05/conformance/default/node` |
- Notes / failure reason: {"default": {"read_allowed": true, "write_allowed": true, "env_allowed": true}, "explicit_enforcement": {"denied_read_blocked_with_compat_flag": false, "note": "eno accepts --allow-* flags silently without sandboxing"}}

### X06 — Compatibility / conformance / default (pass percentage, higher is better)

| Observed rank | Runtime | Median | 95% CI | p95 ms | p99 ms | Peak RSS MiB | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---:|---:|---|---|---|
| — | bun | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X06/conformance/default/bun` |
| — | deno | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X06/conformance/default/deno` |
| — | enojs | 75.000 percent | 75.000–75.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X06/conformance/default/enojs` |
| — | node | 100.000 percent | 100.000–100.000 | — | — | — | not_ranked | PASS | `../conformance-20261229/raw/X06/conformance/default/node` |
- Notes / failure reason: {"stack": true, "unhandled_rejection": true, "exit_42": true, "sigterm": false}

## Unattempted & Environment-Skipped Manifest Cases

| Case | Tier | Track | Variant | Status | Reason |
|---|---|---|---|---|---|
| APP02 | full | portable | default | SKIPPED_ENVIRONMENT | PostgreSQL service not provisioned on benchmark host; system package installation disallowed. |
| D02 | full | portable | default | SKIPPED_ENVIRONMENT | PostgreSQL service not provisioned on benchmark host; system package installation disallowed. |
| D03 | full | portable | default | SKIPPED_ENVIRONMENT | PostgreSQL service not provisioned on benchmark host; system package installation disallowed. |
| D05 | full | portable | default | SKIPPED_ENVIRONMENT | Redis server not provisioned on benchmark host; system package installation disallowed. |
| D06 | full | portable | default | SKIPPED_ENVIRONMENT | PostgreSQL service not provisioned on benchmark host; system package installation disallowed. |
| N05 | full | portable | fresh | SKIPPED_ENVIRONMENT | Controlled local DNS server not provisioned on benchmark host. |
| N05 | full | portable | warm | SKIPPED_ENVIRONMENT | Controlled local DNS server not provisioned on benchmark host. |

## Category summary (separate tracks)

| Track | Category | Runtime | Leads | Ties | Provisional | Losses | Unsupported/fail | Coverage (PASS/total) | Optional normalized score |
|---|---|---|---:|---:|---:|---:|---:|---|---|
| conformance | Compatibility | bun | 0 | 0 | 0 | 0 | 0 | 6/6 | N/A |
| conformance | Compatibility | deno | 0 | 0 | 0 | 0 | 0 | 6/6 | N/A |
| conformance | Compatibility | enojs | 0 | 0 | 0 | 0 | 0 | 6/6 | N/A |
| conformance | Compatibility | node | 0 | 0 | 0 | 0 | 0 | 6/6 | N/A |
| native | Applications | bun | 1 | 0 | 0 | 0 | 0 | 1/1 | N/A |
| native | Applications | deno | 0 | 0 | 1 | 0 | 0 | 1/1 | N/A |
| native | Applications | enojs | 0 | 0 | 0 | 0 | 1 | 0/1 | N/A |
| native | Applications | node | 0 | 0 | 0 | 0 | 1 | 0/1 | N/A |
| native | Async | bun | 6 | 0 | 0 | 0 | 0 | 6/6 | N/A |
| native | Async | deno | 0 | 0 | 3 | 3 | 0 | 6/6 | N/A |
| native | Async | enojs | 0 | 0 | 0 | 0 | 6 | 0/6 | N/A |
| native | Async | node | 0 | 0 | 0 | 0 | 6 | 0/6 | N/A |
| native | CPU | bun | 3 | 1 | 0 | 0 | 0 | 4/4 | 99.97 |
| native | CPU | deno | 0 | 2 | 0 | 2 | 0 | 4/4 | 38.56 |
| native | CPU | enojs | 0 | 0 | 0 | 4 | 0 | 4/4 | 20.22 |
| native | CPU | node | 1 | 1 | 0 | 2 | 0 | 4/4 | 38.33 |
| native | Database | bun | 1 | 0 | 0 | 0 | 0 | 1/1 | 100.00 |
| native | Database | deno | 0 | 0 | 0 | 1 | 0 | 1/1 | 80.79 |
| native | Database | enojs | 0 | 0 | 0 | 1 | 0 | 1/1 | 81.88 |
| native | Database | node | 0 | 0 | 1 | 0 | 0 | 1/1 | 93.47 |
| native | Filesystem | bun | 0 | 0 | 1 | 0 | 0 | 1/1 | 83.89 |
| native | Filesystem | deno | 0 | 0 | 0 | 1 | 0 | 1/1 | 74.69 |
| native | Filesystem | enojs | 0 | 0 | 0 | 1 | 0 | 1/1 | 0.59 |
| native | Filesystem | node | 1 | 0 | 0 | 0 | 0 | 1/1 | 100.00 |
| native | HTTP | bun | 11 | 1 | 8 | 0 | 0 | 20/20 | 98.32 |
| native | HTTP | deno | 5 | 1 | 8 | 6 | 0 | 20/20 | 91.82 |
| native | HTTP | enojs | 0 | 1 | 1 | 11 | 7 | 13/20 | 36.26 |
| native | HTTP | node | 4 | 2 | 7 | 7 | 0 | 20/20 | 89.29 |
| native | Memory | bun | 1 | 0 | 1 | 0 | 1 | 2/3 | N/A |
| native | Memory | deno | 0 | 0 | 1 | 1 | 1 | 2/3 | N/A |
| native | Memory | enojs | 1 | 0 | 1 | 0 | 1 | 2/3 | N/A |
| native | Memory | node | 1 | 0 | 0 | 0 | 2 | 1/3 | N/A |
| native | Networking | bun | 2 | 0 | 0 | 0 | 0 | 2/2 | 100.00 |
| native | Networking | deno | 0 | 0 | 0 | 1 | 1 | 1/2 | 88.83 |
| native | Networking | enojs | 0 | 0 | 1 | 1 | 0 | 2/2 | 56.90 |
| native | Networking | node | 0 | 0 | 0 | 1 | 1 | 1/2 | 80.61 |
| native | Startup | bun | 1 | 0 | 0 | 0 | 0 | 1/1 | N/A |
| native | Startup | deno | 0 | 0 | 0 | 1 | 0 | 1/1 | N/A |
| native | Startup | enojs | 0 | 0 | 0 | 1 | 0 | 1/1 | N/A |
| native | Startup | node | 0 | 0 | 0 | 0 | 1 | 0/1 | N/A |
| native | TypeScript | bun | 4 | 0 | 0 | 0 | 0 | 4/4 | N/A |
| native | TypeScript | deno | 0 | 0 | 0 | 3 | 1 | 3/4 | N/A |
| native | TypeScript | enojs | 0 | 0 | 1 | 3 | 0 | 4/4 | N/A |
| native | TypeScript | node | 0 | 0 | 0 | 1 | 3 | 1/4 | N/A |
| native | WebSocket | bun | 3 | 0 | 0 | 0 | 0 | 3/3 | N/A |
| native | WebSocket | deno | 0 | 2 | 1 | 0 | 0 | 3/3 | N/A |
| native | WebSocket | enojs | 0 | 0 | 0 | 0 | 3 | 0/3 | N/A |
| native | WebSocket | node | 0 | 0 | 0 | 0 | 3 | 0/3 | N/A |
| portable | Applications | bun | 7 | 0 | 0 | 0 | 0 | 7/8 | 100.00 |
| portable | Applications | deno | 0 | 0 | 1 | 6 | 0 | 7/8 | 53.59 |
| portable | Applications | enojs | 0 | 0 | 0 | 5 | 2 | 5/8 | 30.91 |
| portable | Applications | node | 0 | 0 | 1 | 6 | 0 | 7/8 | 46.16 |
| portable | Async | bun | 6 | 0 | 3 | 1 | 0 | 10/10 | 98.72 |
| portable | Async | deno | 1 | 0 | 2 | 7 | 0 | 10/10 | 27.74 |
| portable | Async | enojs | 0 | 0 | 1 | 6 | 3 | 7/10 | 11.21 |
| portable | Async | node | 3 | 0 | 4 | 3 | 0 | 10/10 | 56.12 |
| portable | CPU | bun | 8 | 1 | 0 | 2 | 0 | 11/11 | 84.75 |
| portable | CPU | deno | 1 | 1 | 2 | 7 | 0 | 11/11 | 61.35 |
| portable | CPU | enojs | 1 | 0 | 2 | 8 | 0 | 11/11 | 25.19 |
| portable | CPU | node | 1 | 2 | 2 | 6 | 0 | 11/11 | 57.57 |
| portable | Database | bun | 1 | 0 | 0 | 0 | 0 | 1/6 | 100.00 |
| portable | Database | deno | 0 | 0 | 0 | 1 | 0 | 1/6 | 81.51 |
| portable | Database | enojs | 0 | 0 | 1 | 0 | 0 | 1/6 | 87.50 |
| portable | Database | node | 0 | 0 | 0 | 1 | 0 | 1/6 | 89.79 |
| portable | Filesystem | bun | 5 | 0 | 2 | 0 | 1 | 7/8 | 93.38 |
| portable | Filesystem | deno | 1 | 0 | 2 | 5 | 0 | 8/8 | 34.92 |
| portable | Filesystem | enojs | 1 | 0 | 2 | 4 | 1 | 7/8 | 41.12 |
| portable | Filesystem | node | 1 | 0 | 4 | 3 | 0 | 8/8 | 64.90 |
| portable | HTTP | bun | 8 | 1 | 8 | 0 | 0 | 17/17 | 97.00 |
| portable | HTTP | deno | 7 | 1 | 7 | 2 | 0 | 17/17 | 90.30 |
| portable | HTTP | enojs | 0 | 2 | 2 | 13 | 0 | 17/17 | 26.06 |
| portable | HTTP | node | 2 | 2 | 6 | 7 | 0 | 17/17 | 83.55 |
| portable | Memory | bun | 2 | 0 | 2 | 1 | 1 | 5/6 | 86.61 |
| portable | Memory | deno | 2 | 0 | 1 | 3 | 0 | 6/6 | 42.28 |
| portable | Memory | enojs | 1 | 0 | 1 | 3 | 1 | 5/6 | 61.37 |
| portable | Memory | node | 1 | 0 | 1 | 3 | 1 | 5/6 | 31.19 |
| portable | Modules | bun | 3 | 0 | 0 | 0 | 0 | 4/4 | 100.00 |
| portable | Modules | deno | 0 | 0 | 0 | 3 | 0 | 4/4 | 61.62 |
| portable | Modules | enojs | 0 | 0 | 0 | 3 | 0 | 4/4 | 54.76 |
| portable | Modules | node | 0 | 0 | 0 | 3 | 0 | 4/4 | 49.94 |
| portable | Networking | bun | 5 | 0 | 2 | 0 | 0 | 7/9 | 88.22 |
| portable | Networking | deno | 1 | 1 | 1 | 4 | 0 | 7/9 | 77.50 |
| portable | Networking | enojs | 0 | 1 | 1 | 4 | 1 | 6/9 | 53.32 |
| portable | Networking | node | 1 | 1 | 1 | 4 | 0 | 7/9 | 61.66 |
| portable | Startup | bun | 4 | 0 | 0 | 1 | 0 | 5/5 | 95.80 |
| portable | Startup | deno | 0 | 0 | 0 | 5 | 0 | 5/5 | 31.57 |
| portable | Startup | enojs | 1 | 0 | 0 | 4 | 0 | 5/5 | 47.21 |
| portable | Startup | node | 0 | 0 | 0 | 5 | 0 | 5/5 | 20.22 |
| portable | TypeScript | bun | 2 | 0 | 0 | 0 | 0 | 2/2 | 100.00 |
| portable | TypeScript | deno | 0 | 0 | 0 | 2 | 0 | 2/2 | 32.71 |
| portable | TypeScript | enojs | 0 | 0 | 0 | 2 | 0 | 2/2 | 35.53 |
| portable | TypeScript | node | 0 | 0 | 0 | 2 | 0 | 2/2 | 12.18 |
| portable | WebSocket | bun | 2 | 1 | 0 | 0 | 0 | 3/3 | N/A |
| portable | WebSocket | deno | 1 | 1 | 1 | 0 | 0 | 3/3 | N/A |
| portable | WebSocket | enojs | 0 | 0 | 0 | 0 | 3 | 0/3 | N/A |
| portable | WebSocket | node | 0 | 2 | 1 | 0 | 0 | 3/3 | N/A |
| workflow | Applications | bun | 0 | 0 | 0 | 0 | 1 | 0/1 | N/A |
| workflow | Applications | deno | 0 | 0 | 0 | 1 | 0 | 1/1 | N/A |
| workflow | Applications | enojs | 0 | 0 | 0 | 0 | 1 | 0/1 | N/A |
| workflow | Applications | node | 1 | 0 | 0 | 0 | 0 | 1/1 | N/A |
| workflow | Bundling | bun | 4 | 0 | 0 | 0 | 0 | 4/4 | N/A |
| workflow | Bundling | deno | 0 | 0 | 0 | 4 | 0 | 4/4 | N/A |
| workflow | Bundling | enojs | 0 | 0 | 0 | 0 | 4 | 0/4 | N/A |
| workflow | Bundling | node | 0 | 0 | 0 | 4 | 0 | 4/4 | N/A |
| workflow | Packages | bun | 3 | 0 | 0 | 2 | 1 | 5/6 | 90.75 |
| workflow | Packages | deno | 1 | 0 | 0 | 4 | 1 | 5/6 | 58.26 |
| workflow | Packages | enojs | 1 | 0 | 0 | 4 | 1 | 5/6 | 46.59 |
| workflow | Packages | node | 1 | 0 | 0 | 5 | 0 | 6/6 | 6.28 |
| workflow | Testing | bun | 3 | 0 | 0 | 0 | 2 | 3/5 | 100.00 |
| workflow | Testing | deno | 1 | 0 | 0 | 4 | 0 | 5/5 | 3.51 |
| workflow | Testing | enojs | 0 | 0 | 0 | 1 | 4 | 1/5 | 75.94 |
| workflow | Testing | node | 1 | 0 | 0 | 3 | 1 | 4/5 | 6.72 |
| workflow | TypeScript | bun | 0 | 0 | 0 | 0 | 2 | 0/2 | N/A |
| workflow | TypeScript | deno | 0 | 0 | 0 | 2 | 0 | 2/2 | N/A |
| workflow | TypeScript | enojs | 0 | 0 | 0 | 0 | 2 | 0/2 | N/A |
| workflow | TypeScript | node | 2 | 0 | 0 | 0 | 0 | 2/2 | N/A |

## Compatibility and tooling matrix

- **enojs**: version `0.1.0`, HTTP native smoke `PASS (via server.mjs Deno.serve compat layer; eno:http serve queued)`, HTTP portable smoke `PASS (Hono)`, crypto smoke `PASS`
  - No built-in WebSocket server API in crates/ (W01 native expected UNSUPPORTED).
  - TypeScript uses deno_ast type-stripping only; no built-in static tsc type-checker (T03 native UNSUPPORTED).
  - No browser ESM bundle CLI subcommand (eno compile targets standalone native executable; B01 native UNSUPPORTED).
  - CLI accepts --allow-read/--allow-net/--allow-env silently for drop-in compat without enforcing sandbox denial (verified in crates/eno-cli/src/main.rs; X05 will measure).
  - globalThis.Deno and globalThis.Bun are lazily exposed, causing `if (globalThis.Deno)` in server.mjs to select EnoJS Deno.serve JS wrapper over eno:http serve.
- **node**: version `v26.15.1`, HTTP native smoke `PASS`, HTTP portable smoke `PASS`, crypto smoke `PASS`
- **bun**: version `1.5.0`, HTTP native smoke `PASS`, HTTP portable smoke `PASS`, crypto smoke `PASS`
- **deno**: version `2.9.10`, HTTP native smoke `PASS`, HTTP portable smoke `PASS`, crypto smoke `PASS`

## Common-denominator normalized score (per track)

### Track: `native`
- Included common-passing variants (19): C07/oneshot, C07/streaming, C07/webcrypto, C08/default, D04/default, I05/default, N03/c64, S01/c1, S01/c16, S01/c64, S02/c1, S02/c16, S02/c64, S03/c16, S04/1k_c16, S04/64k_c16, S08/1m_c16, S08/4k_c16, S08/range_c16
- Excluded variants (27): A04/default, A05/w1, A05/w2, A05/w4, A06/clone, A06/transfer, APP03/default, M04/default, M05/http, M05/ws, N04/pps5000, P05/default, S06/default, S07/default, S09/new_conn, S09/persistent, S10/c16, S10/c4, S11/default, S12/default, T02/enum, T02/param_prop, T02/tsx, T04/default, W01/default, W02/default, W03/default
  - **enojs**: 18.23 / 100
  - **node**: 76.26 / 100
  - **bun**: 96.22 / 100
  - **deno**: 71.72 / 100

### Track: `portable`
- Included common-passing variants (63): A02/default, A03/cpu_load, A03/idle, A05/w1, A05/w2, A05/w4, APP01/c1, APP01/c16, APP01/c64, APP06/default, APP07/default, C03/default, C04/default, C05/default, C06/default, C07/oneshot, C07/streaming, C07/webcrypto, C08/default, C09/default, D04/default, I01/process_cold, I02/c1, I02/c16, I02/c64, I04/default, M01/default, M02/default, M03/default, M04/default, N01/c1, N01/c16, N01/c64, N02/default, N03/c64, N04/pps5000, P01/default, P02/default, P03/default, P04/c1, P04/c4, R01/default, R02/default, R03/default, R04/default, S01/c1, S01/c16, S01/c64, S02/c1, S02/c16, S02/c64, S03/c16, S04/1k_c16, S04/64k_c16, S05/c16, S06/default, S07/default, S08/1m_c16, S08/4k_c16, S08/range_c16, S11/default, T01/default, T01/prebuilt_js
- Excluded variants (26): A01/default (exploratory pre-lock), A04/default, A06/clone, A06/transfer, APP02/default, APP03/default, APP04/default, C01/default (exploratory pre-lock), C02/default (exploratory pre-lock), D01/default, D02/default, D03/default, D05/default, D06/default, I01/warm (exploratory pre-lock), I03/default, I05/default, M05/http, M05/ws, N05/fresh, N05/warm, N06/default, S12/default, W01/default, W02/default, W03/default
  - **enojs**: 38.11 / 100
  - **node**: 45.47 / 100
  - **bun**: 94.78 / 100
  - **deno**: 50.00 / 100

### Track: `workflow`
- Included common-passing variants (4): PK01/default, PK03/default, PK06/default, Q02/default
- Excluded variants (14): APP05/default, B01/default, B02/default, B03/default, B04/default, PK02/default, PK04/default, PK05/default, Q01/default, Q03/default, Q04/default, Q05/default, T03/default, T05/default
  - **enojs**: 59.48 / 100
  - **node**: 6.50 / 100
  - **bun**: 95.26 / 100
  - **deno**: 14.29 / 100

## Limitations, deviations and next steps

- Benchmarks ran exclusively on Linux x86_64 KVM VM (AMD EPYC, 4 vCPU, 8 GiB RAM), not bare metal; compare only within this host.
- PostgreSQL, Redis, and local DNS services are not provisioned (`SKIPPED_ENVIRONMENT`).
- `quick-core-20261229` (`A01`, `C01`, `C02`, `I01/warm`) ran immediately before `BENCHMARK_LOCK.json` was finalized and is labeled exploratory.
- `quick-http-20261229` stopped after 13 samples due to an RSS-monitor lifecycle defect and invalid trailing escape in sidecars; preserved as `FAILED_HARNESS` and excluded.
- `server.mjs` used `if (globalThis.Deno)` which triggered EnoJS's `Deno.serve` compatibility bridge; supplemental `server_v2.mjs` measures native `eno:http` `serve(...)` explicitly.
- Prior external evidence is separate and never merged or substituted into this pack.
- Resume command for remaining runs: check `runs/master-20261229/report.md` and run `python3 benchmarks/enojs/orchestrator/run.py verify --all`.

