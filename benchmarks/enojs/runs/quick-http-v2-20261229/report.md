# EnoJS benchmark result — quick-http-v2-20261229

## Environment & provenance
- Lock SHA-256: `83ea379aac9bc93a734ed258d22bfac74cc4d95826faca1d3c40525d4840c2e4`
- Manifest SHA-256: `8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3`
- Environment file: `../../environment.json`
- Capabilities file: `../../capabilities.json`
- Measurement config: `{"analysis": "median and 10000-resample bootstrap CI; observed rank only; comparative inference is inconclusive with five trials", "expected_trials_per_record": 5, "schedule_path": "schedule.json"}`

## Coverage
| Runtime | PASS | Unsupported | Correctness failure | Runtime failure | Harness failure | Environment skip | Not applicable | Incomplete |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| enojs | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| node | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| bun | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| deno | 5 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |


## APP01 (Applications / portable / c1) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 2.054e+04 requests/s | 1.767e+04–2.942e+04 | 0.00% | leader | PASS | `raw/APP01/portable/c1/bun` |
| 2 | deno | 1.739e+04 requests/s | 1.163e+04–2.567e+04 | 15.34% | inconclusive | PASS | `raw/APP01/portable/c1/deno` |
| 3 | node | 1.629e+04 requests/s | 5485–2.023e+04 | 20.69% | clear_difference | PASS | `raw/APP01/portable/c1/node` |
| 4 | enojs | 1.071e+04 requests/s | 7389–1.284e+04 | 47.87% | clear_difference | PASS | `raw/APP01/portable/c1/enojs` |

## S01 (HTTP / native / c1) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 3.571e+04 requests/s | 2.281e+04–3.744e+04 | 0.00% | leader | PASS | `raw/S01/native/c1/bun` |
| 2 | node | 2.761e+04 requests/s | 1.813e+04–3.05e+04 | 22.68% | inconclusive | PASS | `raw/S01/native/c1/node` |
| 3 | deno | 2.302e+04 requests/s | 1.336e+04–2.938e+04 | 35.54% | inconclusive | PASS | `raw/S01/native/c1/deno` |
| 4 | enojs | 1.427e+04 requests/s | 8879–1.748e+04 | 60.03% | clear_difference | PASS | `raw/S01/native/c1/enojs` |

## S01 (HTTP / portable / c1) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 2.825e+04 requests/s | 2.444e+04–3.546e+04 | 0.00% | leader | PASS | `raw/S01/portable/c1/deno` |
| 2 | node | 2.812e+04 requests/s | 2.485e+04–3.143e+04 | 0.46% | inconclusive | PASS | `raw/S01/portable/c1/node` |
| 3 | bun | 2.559e+04 requests/s | 2.447e+04–4.163e+04 | 9.42% | inconclusive | PASS | `raw/S01/portable/c1/bun` |
| 4 | enojs | 1.653e+04 requests/s | 1.473e+04–1.721e+04 | 41.47% | clear_difference | PASS | `raw/S01/portable/c1/enojs` |

## S02 (HTTP / native / c1) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | node | 2.895e+04 requests/s | 2.419e+04–3.462e+04 | 0.00% | leader | PASS | `raw/S02/native/c1/node` |
| 2 | bun | 2.888e+04 requests/s | 2.333e+04–3.932e+04 | 0.23% | inconclusive | PASS | `raw/S02/native/c1/bun` |
| 3 | deno | 2.466e+04 requests/s | 2.147e+04–3.495e+04 | 14.82% | inconclusive | PASS | `raw/S02/native/c1/deno` |
| 4 | enojs | 1.176e+04 requests/s | 9623–1.281e+04 | 59.38% | clear_difference | PASS | `raw/S02/native/c1/enojs` |

## S02 (HTTP / portable / c1) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 3.066e+04 requests/s | 2.636e+04–3.879e+04 | 0.00% | leader | PASS | `raw/S02/portable/c1/bun` |
| 2 | deno | 2.5e+04 requests/s | 1.714e+04–3.151e+04 | 18.44% | inconclusive | PASS | `raw/S02/portable/c1/deno` |
| 3 | node | 2.284e+04 requests/s | 1.963e+04–2.972e+04 | 25.51% | inconclusive | PASS | `raw/S02/portable/c1/node` |
| 4 | enojs | 1.287e+04 requests/s | 8639–1.56e+04 | 58.01% | clear_difference | PASS | `raw/S02/portable/c1/enojs` |

