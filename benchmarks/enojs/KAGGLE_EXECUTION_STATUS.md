# Instabox execution status

Date: 2026-12-29

## Execution policy and separation

All benchmark workloads run on the existing Instabox machine `buildz` in
`/var/tmp/enojs-benchmark-pack-20261229`. No benchmark workload ran on the
Chromebook. The prior Kaggle V17 Metro/API results remain separate evidence and
are not used as results for this 94-case pack.

## Pinned environment

- EnoJS: Go edition 0.1.0, `release`, x86_64 Linux; binary SHA-256
  `c4506a9ee9941e175db978febd5a3180eb6095d722a78136fafa08a47b39fc8a`.
- Node.js 26.15.1, Bun 1.5.0 (official x86_64 baseline build), Deno 2.9.10.
- Resolved lock SHA-256:
  `83ea379aac9bc93a734ed258d22bfac74cc4d95826faca1d3c40525d4840c2e4`.
- Additional immutable block locks:
  - v3 HTTP: `1d01af61581f94e94d7b3fdb2c25add1b5b2f4c4db9dfc642626610ec0504971`
  - v4 startup/TypeScript: `1a1186056977e3d465ba9d62e73ea585012dbb2967b717ec3c86a02f4d450ffd`
  - v5 Full C03: `8bad0b564d41000282521e2460c316e7cce02f15f9d33c7b1b773d8997906654`
  - Pack2 Quick (`P02,T01_JS,I01_COLD,N01,R01,Q01,B01,W01,PK01,X01,D01`): `8716a50065f5c7af1d9060cf61885db7f6a2d24107295ff48eef3b2ff129ace7`
  - Full Pack (`full-core`, `full-extra`, `full-apps-workers`, `conformance`, `packages-full`): `c7150b92f3cac9f14a25301f67c4015e47fcc6b87991bc3319f450b9ba082d8a`
  - Wave 2 & 3 Lock (`S06..S12,W02,W03,I05,N02,M04,M05,T05,PK02,PK05,PK06,B02..B04,Q02..Q05,APP03,APP05,X02,X03`): `2366c579b3f411f32e73a574058111021495741c9c5088941e0d4ce88907a9d8`
- Manifest SHA-256:
  `8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3`.

## Source and build provenance

- Eno repository commit: `3c7b5f9717d27d7cffa7d1f9cb89f513f2262574`.
- Local tracked working-tree diff SHA-256:
  `9d425feedb358fd3ba5d49fe331c218f5e2208e83dd117e4435fc74d7283c2cb`.
- The exact tracked diff, Ladybird submodule diff, and untracked runtime/test
  files were transferred to the isolated box and hash-checked before building.
- No Eno source was changed in the local repository for this benchmark.
- Cargo changed the copied `crates/eno-js-shim/Cargo.lock` during the isolated
  build. The pre/post hashes and diff are recorded in `BENCHMARK_LOCK.json`;
  the local checkout was not changed.

## Progress

- Release compilation and four-runtime crypto smoke tests completed.
- HTTP native and portable server correctness smoke tests passed on all four
  runtimes. Go load-generator validation pilots also passed; those pilots are
  not performance samples.
- `A01`, `C01`, `C02`, and `I01` each have five measured trials per runtime.
  These are retained as **exploratory** because the lock file was finalized
  immediately afterward; they are not claimed as strictly pre-registered
  baseline results.
- The first HTTP attempt stopped after 13 samples due to an RSS-monitor
  lifecycle bug and invalid JSON sidecars. All first-attempt samples are
  preserved and marked `FAILED_HARNESS`; none are ranked.
- The corrected v2 HTTP Quick block completed: 100/100 trials passed for
  `S01`/`S02` native and portable, plus `APP01` portable, all at concurrency 1.
  Summaries and rankings are in
  `runs/quick-http-v2-20261229/{results.json,results.csv,rankings.md}`; all 100
  raw samples were pulled locally.
- The v3 HTTP Quick block completed (`200/200` PASS across `S01`/`S02`
  native/portable and `APP01` portable at concurrency 16 & 64). All 200 raw
  driver `.gz` and metadata files were pulled locally to
  `runs/quick-http-v3-20261229/`, verified (`0` outliers, `20.000s–20.007s`
  duration), summarized, and schema-validated; completed/redundant run artifacts
  on `buildz` were then cleaned to restore `4.4 GiB` free on `/dev/root`.
- `full-core-20261229` (`124` records), `full-extra-20261229` (`88` records),
  `full-apps-workers-20261229` (`40` records), `conformance-20261229` (`16`
  records), `full-packages-20261229` (`8` records), `full-wave2-20261229`
  (`100` records), `full-wave2-workflows-20261229` (`48` records), and
  `full-wave2-conformance-20261229` (`8` records) are all completed on `buildz`,
  pulled locally, verified (`0` schema errors across all 16 local runs), and
  merged into `runs/master-20261229/` (`652` rows; `151/163` case-track-variant
  groups complete, leaving only the 5 Wave 3 soak cases `W03, M05, S12, S11, M04`).
- `run_wave2_and_3.py` (`wave3_soak`: `W03`, `M05`, `S12`, `S11`, `M04`) is
  currently running on `buildz` under watcher `aut_2c332d03a001D1QDAUw6cM9anT`.
- Discovery during source audit (`server.mjs` vs `crates/eno-node/src/lib.rs`):
  because EnoJS lazily exposes `globalThis.Deno`, `server.mjs`'s
  `if (globalThis.Deno)` dispatched EnoJS through its `Deno.serve` compatibility
  wrapper rather than `eno:http` `serve(...)`. A supplemental `server_v2.mjs`
  (`S01_ENOH`/`S02_ENOH`) is prepared under `BENCHMARK_LOCK.full.json` to measure
  native `eno:http` alongside the original `v2`/`v3` baseline.
- Unified spec CLI (`orchestrator/run.py`), statistical/schema validator
  (`orchestrator/stats_and_schema.py`), unit tests (`orchestrator/test_run.py`,
  6/6 passing), Quick Pack 2, and Full Pack runners are implemented and
  pre-locked locally; ready to push and execute on `buildz` once `v3` finishes.
- The v4 lock, deterministic fixtures, and runner are prepared for `P01`,
  `M01`, and `T01`; they have not yet been launched.
- The captured `environment.json` had an accidental literal `\n` suffix. Its
  original bytes are preserved as `environment.json.raw`; the published JSON
  was normalized by removing only that two-byte suffix and parses successfully.

## Resource constraints and resume

The latest Instabox machine state reports a 360-minute per-run cap (updated
from 120 -> 240 -> 360 minutes during this session; ~2 hours remain until
`19:58 UTC`). Its persistent `/data` disk is critically full, so benchmark
files are isolated under `/var/tmp` on the root disk, which also has limited
headroom. Do not delete or overwrite unrelated box files. The corrected HTTP
runner checkpoints every trial under `runs/quick-http-v2-20261229/`.

If the box is suspended by its runtime cap, resume `buildz`; the runner process
is preserved. The current v3 runner can continue from its checkpoint with:

```sh
python3 /var/tmp/enojs-benchmark-pack-20261229/run_http_quick_v3.py --resume --trials 5 --warmup 10 --measure 20 --concurrency 16,64
```

After completing or explicitly classifying Quick, attempt Full within the
available runtime and storage budget. Preserve all non-PASS evidence and
report every unattempted case as incomplete rather than substituting prior
benchmark data.
