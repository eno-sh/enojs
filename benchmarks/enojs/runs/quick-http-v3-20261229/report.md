# EnoJS benchmark result — quick-http-v3-20261229

## Environment & provenance
- Lock SHA-256: `1d01af61581f94e94d7b3fdb2c25add1b5b2f4c4db9dfc642626610ec0504971`
- Manifest SHA-256: `8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3`
- Environment file: `../../environment.json`
- Capabilities file: `../../capabilities.json`
- Measurement config: `{"analysis": "median and 10000-resample bootstrap CI; observed rank only; comparative inference is inconclusive with five trials", "expected_trials_per_record": 5, "schedule_path": "schedule.json"}`

## Coverage
| Runtime | PASS | Unsupported | Correctness failure | Runtime failure | Harness failure | Environment skip | Not applicable | Incomplete |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| enojs | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| node | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| bun | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| deno | 10 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |


## APP01 (Applications / portable / c16) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 6.017e+04 requests/s | 5.951e+04–6.257e+04 | 0.00% | leader | PASS | `raw/APP01/portable/c16/bun` |
| 2 | deno | 5.116e+04 requests/s | 4.23e+04–5.203e+04 | 14.98% | clear_difference | PASS | `raw/APP01/portable/c16/deno` |
| 3 | node | 4.182e+04 requests/s | 3.547e+04–4.405e+04 | 30.50% | clear_difference | PASS | `raw/APP01/portable/c16/node` |
| 4 | enojs | 2.146e+04 requests/s | 2.052e+04–2.187e+04 | 64.34% | clear_difference | PASS | `raw/APP01/portable/c16/enojs` |

## APP01 (Applications / portable / c64) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 5.924e+04 requests/s | 5.413e+04–6.399e+04 | 0.00% | leader | PASS | `raw/APP01/portable/c64/bun` |
| 2 | deno | 4.808e+04 requests/s | 4.506e+04–4.901e+04 | 18.84% | clear_difference | PASS | `raw/APP01/portable/c64/deno` |
| 3 | node | 3.842e+04 requests/s | 3.171e+04–3.977e+04 | 35.15% | clear_difference | PASS | `raw/APP01/portable/c64/node` |
| 4 | enojs | 2.031e+04 requests/s | 1.869e+04–2.218e+04 | 65.72% | clear_difference | PASS | `raw/APP01/portable/c64/enojs` |

## S01 (HTTP / native / c16) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 1.015e+05 requests/s | 8.975e+04–1.147e+05 | 0.00% | leader | PASS | `raw/S01/native/c16/bun` |
| 2 | deno | 9.968e+04 requests/s | 8.325e+04–1.101e+05 | 1.81% | inconclusive | PASS | `raw/S01/native/c16/deno` |
| 3 | node | 9.286e+04 requests/s | 8.044e+04–9.796e+04 | 8.53% | inconclusive | PASS | `raw/S01/native/c16/node` |
| 4 | enojs | 3.036e+04 requests/s | 2.497e+04–3.539e+04 | 70.10% | clear_difference | PASS | `raw/S01/native/c16/enojs` |

## S01 (HTTP / native / c64) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 1.1e+05 requests/s | 9.551e+04–1.14e+05 | 0.00% | leader | PASS | `raw/S01/native/c64/bun` |
| 2 | deno | 1.092e+05 requests/s | 9.964e+04–1.145e+05 | 0.71% | inconclusive | PASS | `raw/S01/native/c64/deno` |
| 3 | node | 9.727e+04 requests/s | 8.98e+04–1.112e+05 | 11.56% | inconclusive | PASS | `raw/S01/native/c64/node` |
| 4 | enojs | 3.477e+04 requests/s | 3.222e+04–3.567e+04 | 68.39% | clear_difference | PASS | `raw/S01/native/c64/enojs` |

## S01 (HTTP / portable / c16) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 1.1e+05 requests/s | 1.026e+05–1.18e+05 | 0.00% | leader | PASS | `raw/S01/portable/c16/deno` |
| 2 | bun | 1.023e+05 requests/s | 9.493e+04–1.212e+05 | 6.98% | inconclusive | PASS | `raw/S01/portable/c16/bun` |
| 3 | node | 8.505e+04 requests/s | 8.425e+04–9.647e+04 | 22.68% | clear_difference | PASS | `raw/S01/portable/c16/node` |
| 4 | enojs | 3.544e+04 requests/s | 2.879e+04–3.649e+04 | 67.78% | clear_difference | PASS | `raw/S01/portable/c16/enojs` |

## S01 (HTTP / portable / c64) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 1.137e+05 requests/s | 9.801e+04–1.254e+05 | 0.00% | leader | PASS | `raw/S01/portable/c64/deno` |
| 2 | bun | 1.1e+05 requests/s | 1.006e+05–1.162e+05 | 3.28% | inconclusive | PASS | `raw/S01/portable/c64/bun` |
| 3 | node | 8.506e+04 requests/s | 8.015e+04–8.978e+04 | 25.22% | clear_difference | PASS | `raw/S01/portable/c64/node` |
| 4 | enojs | 3.713e+04 requests/s | 2.812e+04–3.906e+04 | 67.36% | clear_difference | PASS | `raw/S01/portable/c64/enojs` |

## S02 (HTTP / native / c16) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | bun | 1.082e+05 requests/s | 9.378e+04–1.124e+05 | 0.00% | leader | PASS | `raw/S02/native/c16/bun` |
| 2 | deno | 1.047e+05 requests/s | 9.619e+04–1.097e+05 | 3.24% | inconclusive | PASS | `raw/S02/native/c16/deno` |
| 3 | node | 9.148e+04 requests/s | 7.932e+04–9.17e+04 | 15.47% | clear_difference | PASS | `raw/S02/native/c16/node` |
| 4 | enojs | 2.031e+04 requests/s | 1.667e+04–2.265e+04 | 81.23% | clear_difference | PASS | `raw/S02/native/c16/enojs` |

## S02 (HTTP / native / c64) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 1.089e+05 requests/s | 1.063e+05–1.146e+05 | 0.00% | leader | PASS | `raw/S02/native/c64/deno` |
| 2 | bun | 1.044e+05 requests/s | 9.927e+04–1.109e+05 | 4.13% | inconclusive | PASS | `raw/S02/native/c64/bun` |
| 3 | node | 8.829e+04 requests/s | 8.351e+04–9.366e+04 | 18.91% | clear_difference | PASS | `raw/S02/native/c64/node` |
| 4 | enojs | 2.167e+04 requests/s | 1.959e+04–2.272e+04 | 80.09% | clear_difference | PASS | `raw/S02/native/c64/enojs` |

## S02 (HTTP / portable / c16) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 1.086e+05 requests/s | 1.045e+05–1.104e+05 | 0.00% | leader | PASS | `raw/S02/portable/c16/deno` |
| 2 | bun | 1.047e+05 requests/s | 1.015e+05–1.084e+05 | 3.55% | inconclusive | PASS | `raw/S02/portable/c16/bun` |
| 3 | node | 8.789e+04 requests/s | 8.432e+04–9.462e+04 | 19.05% | clear_difference | PASS | `raw/S02/portable/c16/node` |
| 4 | enojs | 3.337e+04 requests/s | 2.844e+04–3.569e+04 | 69.26% | clear_difference | PASS | `raw/S02/portable/c16/enojs` |

## S02 (HTTP / portable / c64) — valid requests/s (higher is better)

| Observed rank | Runtime | Median | 95% CI | Gap to leader | Inference | Status | Evidence |
|---:|---|---:|---:|---:|---|---|---|
| 1 | deno | 1.135e+05 requests/s | 1.065e+05–1.249e+05 | 0.00% | leader | PASS | `raw/S02/portable/c64/deno` |
| 2 | bun | 1.058e+05 requests/s | 1.049e+05–1.3e+05 | 6.80% | inconclusive | PASS | `raw/S02/portable/c64/bun` |
| 3 | node | 8.799e+04 requests/s | 8.704e+04–9.153e+04 | 22.50% | clear_difference | PASS | `raw/S02/portable/c64/node` |
| 4 | enojs | 3.432e+04 requests/s | 3.128e+04–3.542e+04 | 69.77% | clear_difference | PASS | `raw/S02/portable/c64/enojs` |

