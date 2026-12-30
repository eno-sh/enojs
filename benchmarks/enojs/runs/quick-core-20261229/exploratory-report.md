# Exploratory Quick measurements — 2026-12-29

These are actual Linux x86_64 server measurements; no external dataset is mixed in. They are kept
separate from the locked baseline because the lock was finalized after these
five-trial runs. The environment, binaries, harness, fixtures, and their hashes
are now recorded in `BENCHMARK_LOCK.json`, but the data is not claimed as
strictly pre-registered.

## Environment and method

- Host: Linux x86_64 KVM VM (AMD EPYC, 4 vCPU, 8 GiB RAM); kernel `6.18.60-generic`.
- Runtimes: EnoJS 0.1.0 release (Ladybird LibJS), Node.js 26.15.1, Bun 1.5.0
  x86_64 baseline, and Deno 2.9.10.
- Five fresh-process trials per runtime and case. Each process ran five
  untimed workload warmups, then one timed fixed workload. Runtime order was
  randomized by trial block with seed `20261229`.
- All samples passed their checksum or semantic validation. Numbers are median
  primary metric; intervals are exploratory bootstrap 95% CIs of each runtime's
  median. The small sample size and lack of paired comparative inference mean
  these are observed median orders, not statistically confirmed wins.
- Raw sample files and the machine-readable results are on the box under
  `/var/tmp/enojs-benchmark-pack-20261229/runs/quick-core-20261229/`.

## Observed medians

### A01 — 100,000 promise-chain steps (steps/s, higher is better)

| Observed median order | Runtime | Median | Bootstrap 95% CI | Status |
|---:|---|---:|---:|---|
| 1 | Deno | 16,456,178 | 15,652,580–16,928,377 | PASS |
| 2 | Bun | 16,243,721 | 6,361,968–30,724,402 | PASS |
| 3 | Node.js | 14,336,893 | 11,857,050–15,044,469 | PASS |
| 4 | EnoJS | 3,338,526 | 3,156,026–4,764,427 | PASS |

EnoJS is 79.7% below the observed median leader. Bun's interval is very wide;
the leader order is provisional.

### C01 — JSON parse/stringify, 10,000 records × 30 (MiB/s, higher is better)

| Observed median order | Runtime | Median | Bootstrap 95% CI | Status |
|---:|---|---:|---:|---|
| 1 | Bun | 427.438 | 395.011–459.474 | PASS |
| 2 | EnoJS | 288.598 | 278.469–302.199 | PASS |
| 3 | Deno | 269.035 | 267.472–272.637 | PASS |
| 4 | Node.js | 242.995 | 236.954–250.288 | PASS |

EnoJS is 32.5% below the observed median leader.

### C02 — sort/filter/map seeded 100,000-element arrays (iterations/s, higher is better)

| Observed median order | Runtime | Median | Bootstrap 95% CI | Status |
|---:|---|---:|---:|---|
| 1 | Bun | 64.526 | 63.942–67.386 | PASS |
| 2 | EnoJS | 60.836 | 53.272–66.193 | PASS |
| 3 | Node.js | 59.731 | 56.451–60.104 | PASS |
| 4 | Deno | 57.719 | 57.612–58.356 | PASS |

EnoJS is 5.7% below the observed median leader; intervals overlap, so the
ordering is inconclusive.

### I01 — warm sequential 64 MiB read in 64 KiB chunks (MiB/s, higher is better)

| Observed median order | Runtime | Median | Bootstrap 95% CI | Status |
|---:|---|---:|---:|---|
| 1 | Bun | 1,864.429 | 1,862.613–1,871.456 | PASS |
| 2 | Node.js | 1,858.784 | 1,854.744–1,863.671 | PASS |
| 3 | Deno | 1,841.739 | 1,828.281–1,856.042 | PASS |
| 4 | EnoJS | 1,594.227 | 1,572.465–1,598.396 | PASS |

EnoJS is 14.5% below the observed median leader. This is a warm-cache result;
it does not stand in for the separately specified process-cold variant.

## Scope note

These four IDs are not substitutes for the pack's remaining Quick cases or any
Full case. The strict locked run continues separately; keep these samples
visible but do not merge them silently into its rankings.
