# EnoJS Real-World Benchmark Specification
**Version 1.0 — Codex execution contract — 2026-12-29**

Compare **EnoJS, Node.js, Bun, and Deno** honestly on the same host. The purpose is to get actionable engineering evidence, not marketing numbers. These are instructions to implement and execute a benchmark harness, not results, not a runnable harness yet. No winner is assumed.

## 1. Instructions to Codex

Read this entire file and the accompanying benchmark manifest and result schema. Follow repository AGENTS.md. Inspect the current EnoJS repository, CLI help, build instructions, source and tests. Determine exact commands, editions, JavaScript engine/version, host architecture, compilation flags, supported APIs, npm compatibility, TS semantics, native tooling and permission model. Do not presume Node API compatibility or a particular engine. Capture the original commit and dirty state. Build release binaries using documented release defaults; never benchmark debug EnoJS against production competitors. If multiple Eno editions exist, pin the primary comparable edition, report alternatives separately.

**Do not modify EnoJS runtime source during baseline.** Add only benchmark harness, source fixtures, config and reports. Never skip difficult tests silently or substitute another runtime for EnoJS. If missing features block cases, mark them explicitly and move on. Run all available quick cases, then all full cases subject to resources. Stop and report precisely when unavailable; preserve completed results and resume using the same lock and fixtures. Do not install system-wide software, expose network services publicly, push commits, or purchase resources without authorization. Use non-root user, disposable fixture directories and loopback-only listeners. No production data or secrets. Clean your launched processes and temporary files only.

Deliver an actual report with per-case ranked results, actual raw samples, actionable engineering backlog, and reproducibility commands. Never fabricate timings. Do not use online vendor benchmark values as local measurements. Show unsupported functionality alongside wins and losses.

## 2. Architecture and repository output

Create a new directory in the repo (if benchmarks already exist, integrate without deleting them):

```text
benchmarks/enojs/
  README.md
  BENCHMARK_LOCK.json
  manifest.json
  results.schema.json
  fixtures/              # deterministic inputs, checksums and oracle
  shared/                # invariant workloads
  adapters/{enojs,node,bun,deno}/
  services/              # independent local HTTP, PostgreSQL, Redis, DNS
  orchestrator/          # Python 3 or compiled neutral runner
  scripts/               # build, provision, validate and run
  runs/<run-id>/
    environment.json
    capabilities.json
    commands.jsonl
    raw/<case>/<track>/<runtime>/<setting>/<trial>/
    results.json
    results.csv
    rankings.md
    report.md
    optimization-backlog.md
```

Implement a single documented invocation (these are required interface targets, not existing commands):
```sh
python3 benchmarks/enojs/orchestrator/run.py doctor
python3 benchmarks/enojs/orchestrator/run.py lock
python3 benchmarks/enojs/orchestrator/run.py verify --all
python3 benchmarks/enojs/orchestrator/run.py run --tier quick --seed 20261229
python3 benchmarks/enojs/orchestrator/run.py run --tier full --seed 20261229
python3 benchmarks/enojs/orchestrator/run.py report --run-id RUN_ID
```
Add --cases, --resume, --dry-run, --time-budget and --disk-budget. Full runs include quick. A resume refuses lock/fixture/build hash mismatch. Record exact argv arrays, exit codes, log paths, elapsed time and tool versions; redact secrets. Unit-test the orchestrator with dummy processes to verify ranking directions, ties, timeouts, unsupported states, invalid result rejection and deterministic trial ordering. Deliberately corrupt a response and confirm it is not performance-ranked.

## 3. Pin runtime and tool versions
Select the latest stable generally available (not beta/nightly) Node.js, Deno and Bun on execution date. For Node identify both current stable and active LTS if different; make current stable the primary and LTS an optional separate report (never count as a fifth competitor in the main table). Resolve version release pages and use official binaries for the host architecture, verify published checksums/signatures where provided. Record acquisition URL, version output, executable SHA-256, engine version where identifiable, flags and default configuration. Pin npm version, external tools, package tarballs/integrity and driver versions. Never use unpinned latest during a run. Pin EnoJS commit, release build profile, lockfile hash and binary SHA-256. Record executable paths and validate each runtime really runs a distinct binary.

Examples of commands to verify against installed versions (not assume EnoJS CLI):
- Node: `node --version`, `node script.mjs`, `node script.ts` for erasable TS supported by version, `npm ci`, `node --test`.
- Bun: `bun --version`, `bun run script.ts`, `bun install --frozen-lockfile`, `bun test`, `bun build`.
- Deno: `deno --version`, `deno run --allow-net=127.0.0.1:PORT script.ts`, `deno test`, `deno check`, `deno install`; check exact frozen/cache flags and bundler availability against pinned CLI help.
- EnoJS: discover and document actual commands. Do not invent commands. Unsupported native features remain unsupported. External tool-assisted workflow is a distinct track.

## 4. Test tracks and fairness

- **Portable**: identical JS/TS application code and pinned shared libraries wherever possible; only small runtime adapter for non-identical host APIs. Use shared logic with identical algorithms, allocation patterns, payloads and validation. Record adapter size and diff. No transpilation or shims unless declared and applied symmetrically, or reported separately. A Node-compatible library failing in EnoJS is a compatibility result, not permission to replace its work with less.
- **Native**: each runtime uses documented idiomatic built-ins, same observable contract (protocol, bytes, headers, auth/validation, concurrency, compression, persistence and error handling). No more efficient but semantically different algorithm. Distinct native and portable rankings; don't average them silently.
- **Workflow**: complete task with recommended native tooling or pinned external dependency (e.g. tsc/esbuild for Node). Show each native/tool-assisted choice and versions. Same requirements and outputs. Also list a separate native capability matrix. Execution without type check is not a type-check benchmark. Separate build, tests and startup.
- **Conformance**: correctness/coverage only; not a performance winner. For engine suite, use valid harness metadata, expected exceptions, async and strict/non-strict modes. Do not count unexecuted cases as passed. Pin suite commit and eligible set before running.
- Separate single-process/single-core and multi-core throughput. Set equivalent resource ceiling, explicit worker counts and keepalive/pool limits. Run native defaults as an additional labeled track only if not comparable. Do not disable security or validation to win. Record both default and explicit permission behavior but use equivalent granted access for performance. Do not conflate process-cold with filesystem-cache-cold.
- Pre-register workloads, primary metric, variants, practical thresholds and time limits before measuring EnoJS. All variants must use identical settings across runtimes; separate results for each parameter combination and track. No changing input sizes per runtime.
- Fixtures: use a deterministic Python PRNG with seed 20261229, store generated data and SHA-256, never include fixture generation in timed phases unless expressly testing it. Verify against an independent Python oracle or known expected output. All runtime-specific source files are committed/hashes recorded.

## 5. Host and environment control

Record OS/kernel, architecture, VM/container, cgroup CPU/memory limits, CPU model/logical/physical cores, available RAM, swap, CPU frequency governor, temperature, storage filesystem/device/free space, wall clock/timezone, network topology, tool versions, git commit, environment variables affecting performance (not credentials). Capture `uname -a`, `lscpu`, `free -h`, `df -h`, cgroup limits and `git status --porcelain` when available. On Linux collect /proc and /sys readings; otherwise use platform equivalent. Native ARM64 binaries on Aman’s non-x86_64 host or ARM VM; no translation mixed with native. Linux bare metal preferred for final published numbers; VM/ChromeOS container results marked as such, same machine comparisons valid within limits. Never compare cross-machine absolute speed directly.

Budget defaults on 8 GiB machine: reserve at least 1 GiB RAM for OS, bound workload to available memory; max fixture disk 2 GiB and results 1 GiB unless explicitly expanded. Avoid concurrent benchmarks. If load generator, database and server share host, allocate disjoint CPU affinity where supported and report CPU load of each; require load generator not saturated (e.g. <80% of assigned CPU), DB not the only bottleneck for runtime conclusions. Separate-host benchmark optional; document hardware and network. Time budgets quick 60 min, full 12 h; estimate from pilot, checkpoint, report time-budget omissions and exact resume command. Never silently reduce workloads for one competitor. May pre-register smaller common settings for low-memory host and label profile. Do not force global cache drop, root operations or change system governor without approval. Record throttling and background load; invalidate and repeat entire paired block if environment disturbances invalidate it.

## 6. Measurements

Use neutral Python-based process orchestration; monotonic clock (perf_counter_ns), invoke actual argv without shell startup. Use independent compiled HTTP driver such as oha or wrk2 (pin supported version); use separate Python/Rust/Go client for WebSocket correctness and load, check its capacity; external fixture server independent of measured runtimes. Hyperfine can corroborate startup and CLI timings; capture JSON. Never time only dispatch/enqueue; wait for all real work and validate completion. Time stdout markers, process exit, socket readiness, actual response or build artifact completion depending on workload. Include overhead in end-to-end results, separate startup from steady-state.

Process-oriented tests: 5 untimed warmups followed by at least 30 fresh process samples in balanced randomized runtime order. OS page cache warm is default, fresh runtime-specific cache case separate; cold install setup outside timed region, verify post-condition. For short workloads avoid shell overhead. Use fixed same input size and validate each invocation. Long commands may use 7 paired trials (document why).

Steady-state: independent fresh process at least 5 trials quick, 7 full. 10s warmup/20s measure quick; 30s warmup/60s measure full (or case-specific durations). Catch ramp-up/JIT compilation and record time-series; full include first 1s and 10s separately and steady-state. Do not stop slow runtimes early. For CPU microbenchmarks calibrate iterations once using pilot, freeze common iteration count or fixed time with completed-work counts, include checksum. Consume result to prevent dead-code elimination; no forced GC in primary run. Report GC observations only when available, profiling overhead separate.

Generate deterministic randomized order per trial block across four runtimes. Keep same variant, same fixtures and resource limits. Do not run ordered batches of one vendor. Save seed and order. Predeclare timeout (process 120s, integration 600s, install 1800s, long tests case duration+120s), record timeout and stderr; investigate crash. Keep all raw samples including invalid trials, label reasons; exclude only documented environmental/harness invalidations across paired block, never because slow.

Collect wall seconds, completed and validated operations, requested count, failures and timeouts, CPU user+system, CPU time per valid operation, process-tree peak RSS and steady RSS, open FDs, thread/process count, disk I/O, network bytes where accessible. Sample process-tree memory at 100ms during steady state and use OS peak RSS when available; distinguish sampled peak from measured maximum. Shared RSS may double count pages; label method and optionally PSS. For CLI use process-tree-aware method or state limitation. Report energy only if hardware telemetry supports it; no invented power figures. Record artifact size, compression ratio, dependency size as secondary metrics. Measure CPU/IO with instrumented and uninstrumented validation to assess observer overhead.

### HTTP load protocol

Each throughput workload: run closed-loop at concurrency 1,16,64 and (full) 128 if feasible; 1/16/64 are separate cases not one max. For rate-controlled runs, first establish common sustainable rate (all passing runtimes, same resources) using pilot stages; fixed targets 25/50/75/90% of minimum sustainable capacity, identical absolute arrivals across competitors. Define sustainable capacity as highest rate with >=99.9% success, p99 <=100ms for small HTTP requests (predefine larger-body SLOs), and no growing backlog. Refine in 10% steps. Run 7 trials at equal rate for latency; capacity is separate rank, not compare latencies at each runtime's individual max. Correct coordinated omission with documented load tool method; record intended vs actual arrivals. Count client-side scheduling delays, timeouts, rejected responses, invalid bodies; count only valid responses in throughput. A result that violates correctness or error gate is not ranked. For streaming, set workload-appropriate timeouts and validate bytes, per-client rate, TTFB and completion latency. Independently inspect representative responses and deterministic sampled requests during load; all responses counted by status and expected length, use full verification if feasible and qualify sampling. Capture p50/p90/p95/p99/p99.9 and maximum (p99.9 only with >=10000 observations), throughput, error percent and resource usage in each repetition; do not average percentiles across request count or claim merged p99 from summaries. Report median per-trial percentile with spread, or aggregate mergeable histograms properly.

Example tool command template, confirm flags in pinned oha help and preserve output:
```sh
oha -z 20s -c 64 --output-format json http://127.0.0.1:PORT/plain
# Rate-controlled variant: use pinned tool's rate + coordinated-omission/latency correction flags.
```
For JSON, mixed or stateful apps use deterministic external client with validated responses, same rate and sufficient capacity. HTTP protocol negotiation, headers, keepalive, compression, content size, route semantics, error handling and connection limits must match. HTTPS use same certificate and cipher restrictions; assert ALPN for HTTP/2.

### DB and package tooling controls

Use same local PostgreSQL version/db schema, prepared-statement setting, transactions, indexes, isolation and pool size for all; SQLite WAL/synchronous settings same, Redis server same. Use deterministic seed: PostgreSQL table products(id int primary key, category int, name text, price_cents int, stock int), 100000 rows, category=id%100, name format product-id, prices and stock seeded. Indexed category; audit table for transactions. Reset mutating DB before each trial; prewarm DB identically; capture query counts, DB saturation and integrity. No shortcuts, in-memory substitutes or cached answers for DB requests. Native clients can be compared separately but not mixed with same-driver results. If Podman/container unavailable, use authorized existing or local disposable services; otherwise skip environment with exact explanation.

Package manager: build a frozen equivalent logical dependency graph, capture transitive versions, package integrity and expected resolved graph; use controlled local registry mirror or offline tarball source, network policy same. Cold-cache install = empty project + isolated empty manager cache, warm = same cached tarballs with fresh project, offline = prohibit network within authorized isolation. Keep project paths consistent, reset caches only in benchmark-owned dirs, never delete user cache. Same dependency set and script policy; test install scripts separately. Record effective package count, bytes, registry latency, lockfile changes and disk use. If frozen graph not equivalent, label non-comparable. Do not consider cache-only download equivalent to creating usable node_modules unless the app smoke test succeeds and track distinguishes deliverable.

## 7. Workload catalog

The companion manifest contains the same registered cases and can seed the runner. Each comma-separated track is a separate result; detailed sizes and concurrency levels in each row define variant cases. For every case capture primary metric and all applicable secondary metrics. Each case has mandatory correctness check. Quick is a broad smoke baseline; Full includes the rest. Workloads are original adaptations; they are not official TechEmpower/JetStream scores.


### HTTP

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| S01 | quick / native,portable | GET /plain returns 13-byte Hello, world!; keepalive; 1,16,64 connections | valid requests/s (higher) | exact payload, status, content type |
| S02 | quick / native,portable | GET /json creates object with id and message per request; JSON serialize on every request | valid requests/s (higher) | parse JSON and verify request-specific id |
| S03 | full / native,portable | 1000 routes; fixed seed traffic with 80% hits and 20% misses; query and path parameter parsing | valid requests/s (higher) | exact route and status including misses |
| S04 | full / native,portable | POST JSON 1 KiB and 64 KiB; parse, validate 12 fields, transform and serialize response | valid requests/s (higher) | check fields and invalid-input 400 |
| S05 | full / portable | 10 middleware functions; request ID, header checks, validation, auth simulation using fixed test secret, response headers | valid requests/s (higher) | reject invalid inputs; verify middleware order |
| S06 | full / native,portable | stream 16 MiB using 64 KiB chunks to fast and 1 MiB/s clients; 8 clients; honor backpressure | MiB/s (higher) | SHA-256 all streams, no truncation |
| S07 | full / native,portable | POST 16 MiB upload streamed to temporary file; 8 clients | MiB/s (higher) | SHA-256, file length, cleanup, backpressure |
| S08 | full / native,portable | serve 4 KiB and 1 MiB files with normal and byte-range GET; warmed cache | valid requests/s (higher) | 206 and accurate range bytes; no missing files |
| S09 | full / native | HTTPS TLS 1.3 with local CA; persistent connections and new connections separate | valid requests/s (higher) | valid certificate chain and body, never disable verification |
| S10 | full / native | HTTP/2 TLS multiplexing 10 streams per connection; 4 and 16 connections | valid requests/s (higher) | negotiated h2; exact responses |
| S11 | full / native,portable | 60-second fixed-rate stages then 15-minute run at 70% of common sustainable capacity | p99 latency ms (lower) | error <=0.1%, equal offered rate; stable RSS |
| S12 | full / native,portable | overload at 125% of measured capacity for 30s then at common low rate for 30s | recovery seconds (lower) | valid responses then recovery to baseline; count rejected and dropped |

### WebSocket

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| W01 | quick / native,portable | echo 256-byte sequenced messages from 100 clients at 10 messages/s each | p99 RTT ms (lower) | exact sequence and payload; no loss |
| W02 | full / native,portable | 10 rooms * 100 clients; 1 publisher per room, 10 messages/s, 512-byte payload | valid delivered messages/s (higher) | all intended deliveries, no cross-room leakage |
| W03 | full / native,portable | 100 connection attempts/s for 60 seconds, handshake then 3 echo messages and close | successful sessions/s (higher) | proper close, correct echo, no leaks |

### Database

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| D01 | quick / portable | PostgreSQL indexed SELECT by ID from 100000 rows; pool 16; deterministic requests | valid requests/s (higher) | expected row and JSON contents |
| D02 | full / portable | 20 independent indexed SELECTs per request using same pinned driver; pool 16 | valid requests/s (higher) | verify all IDs; no batching unless separate track |
| D03 | full / portable | transaction: read and update 2 rows and insert audit row; disjoint writer keys; pool 16 | committed transactions/s (higher) | final balances and audit count; reset state |
| D04 | full / native,portable | SQLite local WAL file; 100k rows, 90% selects, 10% transactions; 1 writer | valid operations/s (higher) | verify row state, transactions and durability setting |
| D05 | full / portable | Redis GET/SET 1 KiB values, 90/10, 10000 keys; pinned local server and client | valid operations/s (higher) | verify expected values and misses |
| D06 | full / portable | read rows, append extra record, sort, HTML escape and render server-side table | valid requests/s (higher) | compare result with oracle; malicious sample escaped |

### Filesystem

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| I01 | quick / portable | read 64 MiB file sequentially in 64 KiB chunks; warm and separately process-cold | MiB/s (higher) | SHA-256 contents |
| I02 | full / portable | read 10000 x 4 KiB files with concurrency 1,16,64 | valid files/s (higher) | hash all data; no omitted reads |
| I03 | full / portable | write 64 MiB deterministic data, flush with fsync, rename; fresh destination each trial | MiB/s (higher) | readback size/hash and verify fsync path |
| I04 | full / portable | walk 100 directories with 100 files each and stat every file | valid entries/s (higher) | exact count and byte total |
| I05 | full / native,portable | watch 100 numbered file edits at 100 ms intervals | p95 notification ms (lower) | verify observed final contents and event coalescing |

### Networking

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| N01 | quick / portable | fetch fixed JSON from independent local HTTP server; 1,16,64 in flight | valid responses/s (higher) | read complete body and verify ID |
| N02 | full / portable | fetch 16 MiB from independent host with fast and slow consumer, 8 streams | MiB/s (higher) | hash, cancellation and backpressure |
| N03 | full / native,portable | TCP echo 4 KiB framed messages across 64 connections; loopback | valid messages/s (higher) | sequence/order/payload exact |
| N04 | full / native,portable | UDP request/response 256-byte datagrams at fixed 5000 packets/s | p99 RTT ms (lower) | report losses and reorder; <=0.1% loss gate |
| N05 | full / portable | local DNS resolution of 1000 distinct names from controlled DNS, warm and fresh cache separately | valid resolutions/s (higher) | expected addresses; no public DNS |
| N06 | full / portable | 1000 outgoing fetches; 10% aborted at a controlled timed barrier | valid operations/s (higher) | abort and normal outcomes correct; socket cleanup |

### Async

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| A01 | quick / portable | 100000 promise resolution chain steps; accumulate values | valid steps/s (higher) | integer checksum |
| A02 | full / portable | 10000 tasks with microtask bursts and periodic I/O; record fairness | p99 scheduling delay ms (lower) | all tasks completed, no starvation |
| A03 | full / portable | 10000 timers scheduled over 1s under idle and CPU load separately | p99 lateness ms (lower) | monotonic deadline and callbacks counted |
| A04 | full / native,portable | worker startup + ready + terminate for one worker, 30 independent processes | milliseconds (lower) | handshake and clean termination |
| A05 | full / native,portable | 1,2,4 workers process identical seeded CPU tasks; cap to allocated CPUs | tasks/s (higher) | same results as serial; total process tree CPU/RSS |
| A06 | full / native,portable | transfer and clone 1 MiB ArrayBuffer across workers for 1000 round trips; separate cases | MiB/s (higher) | byte checksum and transfer-detachment semantics |

### CPU

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| C01 | quick / portable | parse and stringify 10000 seeded records (approx 1 MiB), 30 iterations | MiB/s (higher) | semantic equality and checksums |
| C02 | quick / portable | sort 100000 numbers and filter/map 100000 heterogeneous records | iterations/s (higher) | sorted ordering, exact digest |
| C03 | full / portable | matrix multiply 128x128 Float64Array, deterministic input; repeated identical algorithm | iterations/s (higher) | numeric tolerance 1e-9 relative |
| C04 | full / portable | Map/Set 100000 insert, lookup and deletion actions with deterministic keys | operations/s (higher) | lookup and size assertions |
| C05 | full / portable | regex match/replace on 4 MiB realistic log text; fixed nonpathological expression | MiB/s (higher) | expected match count and digest |
| C06 | full / portable | UTF-8 encode/decode 4 MiB multilingual corpus; TextEncoder/Decoder | MiB/s (higher) | byte and string equality |
| C07 | full / native,portable | SHA-256 of 64 MiB, one-shot and streaming separate; WebCrypto common track when applicable | MiB/s (higher) | known digest; same algorithm |
| C08 | full / native,portable | gzip 16 MiB logs and decompress, level 6 when supported; equivalent compression settings | MiB/s (higher) | roundtrip, report compressed size; separate non-equivalent settings |
| C09 | full / portable | Wasm instantiate and execute pinned small arithmetic module; startup and steady-state separately | operations/s (higher) | expected integer results; optional cold instantiate ms |

### Memory

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| M01 | quick / portable | idle process with no-op interval 30s after ready | steady RSS MiB (lower) | process alive; same functionality |
| M02 | full / portable | allocate 100000 short-lived objects per batch and retain 1% for 100 batches | peak RSS MiB (lower) | checksum and retained object count; also report time |
| M03 | full / portable | allocate arrays until 128 MiB live-set; 20 replace cycles; no manual GC | p99 batch time ms (lower) | retained data correct, RSS and GC stats where available |
| M04 | full / native,portable | REST app at common 200 requests/s or lower common sustainable rate for 15 min | RSS slope MiB/min (lower) | stable functional results; report uncertainty; not proof of leak |
| M05 | full / native,portable | hold 1000 idle HTTP or WS connections for 60 seconds; protocol separate | incremental RSS KiB/connection (lower) | all connections established and healthy; baseline subtraction |

### Startup

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| P01 | quick / portable | fresh process executes 1-line JS and exits; warm OS page cache, 30 samples | milliseconds (lower) | stdout marker, exit code |
| P02 | quick / portable | fresh server process to successful first HTTP response; loopback | milliseconds (lower) | real response; preserve timing of readiness polling |
| P03 | full / portable | 500-file local ESM graph imported from entrypoint, each does small deterministic work | milliseconds (lower) | all module side effects and checksum |
| P04 | full / portable | launch 20 short-lived JS processes at concurrency 1 and 4 | milliseconds (lower) | all exit successfully, total RSS |
| P05 | full / native | compile supported standalone executable and start it; build time, bytes and launch measured separately | milliseconds (lower) | correct standalone output on same host, no hidden runtime |

### TypeScript

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| T01 | quick / portable | fresh execution of 100-file erasable type-only TS project; compare same prebuilt JS in P track | milliseconds (lower) | expected output, no type checks in this case |
| T02 | full / native | execute TS enum, parameter properties and TSX fixtures as separate cases | milliseconds (lower) | correct emitted behavior; distinguish unsupported vs tool-assisted |
| T03 | full / workflow | type-check 500-file TS graph with 10 known diagnostics; clean project separately | milliseconds (lower) | expected error codes and locations, no silent type-strip |
| T04 | full / native | transpile 500 source files to ES target, no typecheck, matching output options | milliseconds (lower) | run generated JS; compare behavior, size and sourcemap output |
| T05 | full / workflow | edit one leaf of 500-file graph; recheck incrementally 20 times | p95 milliseconds (lower) | same changed diagnostics; measure after edit and before ready |

### Modules

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| R01 | quick / portable | import 20 pinned npm pure-JS packages and use real functions in one entrypoint | milliseconds (lower) | digest package outputs; frozen dependency versions |
| R02 | full / portable | 100 dynamic ESM imports, subpath exports and JSON import attributes separate | milliseconds (lower) | module identities and correct values |
| R03 | full / portable | ESM-to-CJS/CJS-to-ESM, conditional exports and cycles; spec/runtime-specific semantics recorded | pass percentage (higher) | identical documented contract; not speed ranked |
| R04 | full / portable | repeat import of cached module 100000 times | operations/s (higher) | same module identity; expected initialization count |

### Packages

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| PK01 | quick / workflow | fresh frozen install of a small real dependency graph (Hono, Zod, lodash-es plus transitive deps) from local pinned registry | seconds (lower) | exact logical dependency graph and smoke test |
| PK02 | full / workflow | fresh frozen install of large graph from pinned Vite/React/TypeScript development project; registry local | seconds (lower) | graph, integrity and build smoke test |
| PK03 | full / workflow | delete project install only; reuse package-manager cache, frozen install | seconds (lower) | exact graph and integrity |
| PK04 | full / workflow | offline frozen reinstall from populated artifact cache | seconds (lower) | zero network; correct graph or unsupported |
| PK05 | full / workflow | 10-workspace monorepo with shared dependencies, one changed dependency | seconds (lower) | lockfile integrity and workspace import checks |
| PK06 | full / workflow | execute package script invoking a pinned utility 30 independent times | milliseconds (lower) | exit code + exact artifact; no global install |

### Bundling

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| B01 | quick / workflow | bundle 200-file TS graph as browser ESM, no minify/no map | seconds (lower) | execute bundle and compare output |
| B02 | full / workflow | bundle pinned Three.js graph with sourcemaps and minify; same target and entry | seconds (lower) | behavior, map valid, byte count; browser smoke |
| B03 | full / workflow | bundle 10 server-side entrypoints; chunk splitting with matching options | seconds (lower) | every entry executes and verifies output; note unsupported feature |
| B04 | full / workflow | edit leaf in 500-file project; 20 watch rebuilds | p95 milliseconds (lower) | new output correct and ready; no stale artifact |

### Testing

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| Q01 | quick / workflow | 1000 deterministic unit assertions across 20 files, no coverage | seconds (lower) | exact test count including intentional failure control |
| Q02 | full / workflow | 100 async integration tests with local HTTP and fixture I/O | seconds (lower) | correct test count, expected results, cleanup |
| Q03 | full / workflow | 1000 tests with coverage enabled and comparable source scope | seconds (lower) | coverage scope and expected counters; do not mix no-coverage |
| Q04 | full / workflow | edit and rerun affected tests 20 times in watch mode | p95 milliseconds (lower) | shows current test outcomes after each edit |
| Q05 | full / workflow | format and lint frozen 500-file project; check-only and fix paths separate | seconds (lower) | equivalent configured rules and no source corruption; otherwise capability only |

### Applications

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| APP01 | quick / portable | REST product API: pinned Hono if supported using same shared app; 70/20/10 GET/list/POST, 1000 fixtures; validation + pagination | valid requests/s (higher) | scenario oracle including invalid inputs and writes |
| APP02 | full / portable | REST CRUD PostgreSQL: 60% read,20% list,10% writes,10% updates; fixed workload and DB | valid requests/s (higher) | state oracle, p95/p99 and committed writes |
| APP03 | full / native,portable | WS chat rooms with broadcast, presence, JSON validation and reconnection; 1000 clients | p99 delivery latency ms (lower) | no missing or duplicated delivery; exact membership |
| APP04 | full / portable | CLI processes 100 MiB JSONL, validates, groups by 100 categories, sorts and writes summary | seconds (lower) | oracle digest; peak RSS, bytes read/written |
| APP05 | full / workflow | developer monorepo install, typecheck, test, bundle, start, edit and hot-rebuild; phase results separate | total seconds (lower) | complete working artifact; equivalent workflow and tool versions |
| APP06 | full / portable | HTTP gateway with 3 parallel downstream local requests, 5% simulated 503, 100 ms timeouts | valid requests/s (higher) | expected aggregate, timeout and error behavior; no external network |
| APP07 | full / portable | server-side React rendering pinned React version and 100 item cards, streamed separately if supported | valid responses/s (higher) | semantic HTML, escaping and all items |

### Compatibility

| ID | Tier/track | Workload | Primary metric (direction) | Required validation |
|---|---|---|---|---|
| X01 | quick / conformance | seeded representative Test262 suite pinned at commit; use correct harness with feature and negative metadata | pass percentage (higher) | report total eligible/attempted/pass/fail/unsupported; no performance rank |
| X02 | full / conformance | selected applicable WPT Fetch, Streams, URL, Encoding, Crypto and timers tests pinned at commit | pass percentage (higher) | classify browser-only nonapplicable; adapter limits visible |
| X03 | full / conformance | run selected upstream tests covering node:fs,path,buffer,events,http,stream,crypto,net,worker_threads | pass percentage (higher) | report each API with unmodified applicable test semantics |
| X04 | full / conformance | package integration set: Hono, Zod, pg, ws, undici, React, commander and TypeScript; locked versions | pass percentage (higher) | actual end-to-end use; report native-addon limitations separately |
| X05 | full / conformance | default permission behavior and explicit allowed/denied read/write/net/env/subprocess on dummy sandbox fixtures | pass percentage (higher) | table of actual behavior and documented policy; no claim of security audit |
| X06 | full / conformance | exception stack trace, source maps, rejection, SIGTERM and exit codes | pass percentage (higher) | expected observable behavior and no orphan processes |

## 8. Official benchmark and documentation references

These sources inform methodology and compatibility, not externally sourced local scores. Recheck relevant documentation for the pinned versions. For upstream suites, keep upstream licenses, pin commits, report exactly what was run; never call a modified adaptation an official score. Do NOT download arbitrary benchmark binaries or execute unknown scripts blindly.

- [TechEmpower Framework Benchmarks test types](https://github.com/TechEmpower/FrameworkBenchmarks/wiki/Project-Information-Framework-Tests-Overview) — baseline HTTP, queries, data updates, fortunes; use comparable semantics. [Architecture and roles](https://github.com/TechEmpower/FrameworkBenchmarks/wiki/Project-Information-Basic-Concepts).
- [Node.js core benchmark organization](https://github.com/nodejs/node/blob/main/benchmark/README.md) — model for isolated engine/API regression cases; Node-specific tests are not assumed portable.
- [Test262](https://github.com/tc39/test262) — engine conformance; not speed.
- [Web Platform Tests](https://github.com/web-platform-tests/wpt) — run applicable server-runtime APIs only; do not claim browser-level conformance.
- [hyperfine](https://github.com/sharkdp/hyperfine) — repeated CLI measurement and JSON export.
- [oha](https://github.com/hatoo/oha) and [wrk2](https://github.com/giltene/wrk2) — independent HTTP load generation and controlled arrivals; verify flag behavior.
- [Node.js TypeScript docs](https://nodejs.org/api/typescript.html) — distinguish erasable types and complete TS transformation/type checking. [API docs](https://nodejs.org/api/), [releases](https://nodejs.org/en/about/previous-releases).
- [Deno documentation](https://docs.deno.com/runtime/), [bench](https://docs.deno.com/runtime/reference/cli/bench/), [bundling](https://docs.deno.com/runtime/reference/bundling/), [releases](https://github.com/denoland/deno/releases).
- [Bun documentation](https://bun.com/docs), [bundler](https://bun.com/docs/bundler), [releases](https://github.com/oven-sh/bun/releases).
- Optional benchmark suite: [JetStream](https://browserbench.org/JetStream/) and [WebKit benchmarks](https://github.com/WebKit/WebKit/tree/main/PerformanceTests/JetStream). Only run a pinned supported upstream harness unchanged for official comparisons; browser-only cases nonapplicable, adaptations distinctly labeled. Do not use obsolete browser scores as overall runtime proxy.
- Optional [esbuild benchmarks](https://esbuild.github.io/faq/#benchmark-details) for portable bundler graph design; ensure same target/minifier/source map options.
- [TypeScript performance guidance](https://github.com/microsoft/TypeScript/wiki/Performance) — separate type checking and transpilation; record incremental caches.

## 9. Status and validation contract

Every planned case/track/variant/runtime ends with exactly one status:
- PASS: contract verified, metric samples valid and sufficient.
- UNSUPPORTED: demonstrated absent runtime capability; record command/output/docs.
- FAILED_CORRECTNESS: observable behavior, response integrity or success/error gate failed.
- FAILED_RUNTIME: crash, hang, timeout, OOM, nonzero unexpected exit.
- FAILED_HARNESS: harness/adapter defect; fix fairly and re-run affected block.
- SKIPPED_ENVIRONMENT: required service, architecture, tool or resource unavailable.
- NOT_APPLICABLE: e.g. browser-only API outside scope; justify predeclared rule.
- INCOMPLETE: time budget exceeded, interruptions, insufficient trials or no valid metric.

Keep evidence/exit codes/logs for every non-PASS. Unsupported is neither zero throughput nor a numerical fourth place. List all four runtime names even if fewer pass. Conformance rows list pass/fail/unsupported/unattempted counts; compute eligible-pass ratio with denominator visible and report completeness; do not label a small selected subset as full Test262 compliance. Security/default-permission tests use known benign fixtures in a disposable directory; report documented defaults and configured enforcement separately, not a universal security ranking.

## 10. Statistics and ranks

For each case/track/variant, use median of independent trial's primary metric (work per elapsed time, not mean per-request latency). Report all trial values, min/max, IQR and median absolute deviation. Report trial count and bootstrap 95% CI of median (10,000 resamples with pinned seed). For comparative inference, bootstrap paired trial blocks on signed log-ratios when values strictly positive; nonpositive metrics use paired differences. Small sample CIs are exploratory; increase sample count for close cases. Report practical tie margin 3% throughput/time/size (or predeclared absolute metric threshold e.g. 0.1 ms latency, 1 MiB RSS, 1 MiB/min RSS slope). Use non-overlapping equivalence groups relative to group leader: call a tie only when comparison CI falls entirely within predeclared equivalence margin. If difference not clear and CI extends beyond margin, label order *provisional / inconclusive*, show raw medians and gaps, do not claim proven winner. Distinguish observed rank from statistical conclusion. Competition ranking for confirmed ties (1,1,3,4). Rank descending for higher-is-better, ascending for lower; deterministic alphabetical display ordering if exactly equal. Non-PASS rank null. For capacity zero, ratio undefined; show absolute difference instead. Never suppress bad samples.

EnoJS deficit to leader for higher-is-better = (leader - EnoJS)/leader * 100; for lower-is-better positive metric = (EnoJS - leader)/leader * 100. Label higher deficit as percent below leader and lower as percent more than leader. If leader <=0, omit ratio and show absolute difference. Report EnoJS speed factor as EnoJS/leader for higher, leader/EnoJS for lower (positive values only). Show status, actual units, CI, errors and peak RSS next to results. Example layout (placeholders only; not measured):
| Place | Runtime | Median (unit) | 95% CI | p99 (ms) | RSS MiB | Error % | Status |
|---|---|---|---|---|---|---|---|
| pending | EnoJS | pending | pending | pending | pending | pending | INCOMPLETE |
| pending | Node.js | pending | pending | pending | pending | pending | INCOMPLETE |
| pending | Bun | pending | pending | pending | pending | pending | INCOMPLETE |
| pending | Deno | pending | pending | pending | pending | pending | INCOMPLETE |

Produce a separate ranked table for each variant (e.g. S01-native-c64) and primary metric. Also provide ranks for meaningful secondary metrics (latency, RSS, CPU-efficiency) in separate views, not hidden in throughput. Category summaries include wins, confirmed ties, provisional leads, losses, unsupported, and score coverage. Prefer category profiles over one overall score.

Optional common-denominator score: within pre-registered category, keep only positively-valued performance cases passing on **all four** with comparable settings. Score per case = metric/leader for higher or leader/metric for lower, multiplied by 100. For each workload ID, geometric mean its included variants (equal weight so parameter sweeps do not dominate), then mean geometrically across workload IDs, then equal weight across predeclared categories. Score separately per track; no score for conformance. Publish excluded IDs and coverage for each category. Publish optional completeness-adjusted index = performance score * fraction of applicable planned performance workload IDs for which runtime passed all registered variants (explicitly label limitation: missing platform resources not performance). Do not silently penalize SKIPPED_ENVIRONMENT or treat unsupported as speed measurement; list denominators, exclusions and confidence limitations. If no common cases, score N/A. Under no circumstances claim overall fastest based on cherry-picked subset.

## 11. Machine-readable outputs and report

Use companion results.schema.json as starting schema; version if changed and retain migration note. Emit a single results.json object with run ID, lock hash, environment/capabilities paths, manifest hash, measurement config and records. Each record identifies case, category, tier, track, variant, runtime, status, evidence, repetitions and summary; all metrics have explicit units. For failed cases record samples if available but median/rank null. For multi-metric observations add metrics keys with units (e.g. p99_ms, cpu_seconds, peak_rss_mib). Write results.csv one row per case/variant/runtime with same identifiers, primary value/unit, direction, confidence interval, rank, trial count, valid count, errors, RSS, EnoJS gap, evidence path. Save full samples/histograms and stdout/stderr separately. Output a coverage matrix per case and per runtime. Validate JSON with schema and assert every expected manifest × track × variant × runtime row exists exactly once; validate no duplicate rows; CSV row count matches; all raw paths exist; all ranks derive from PASS values and metrics direction; recompute and compare rank/gap from raw samples. Any lack of data must be explicit.

Use REPORT_TEMPLATE.md. Include host and exact binary versions, scope & omissions, per-workload tables, per-category summaries, compatibility and environment gaps, resource bottlenecks, limitations, reproducibility commands and evidence hashes. Report **how far EnoJS is behind the leader** per case; if leading say observed leader and confidence. Do not publish real-world claims without environment and method.

## 12. Prioritized optimization and regression workflow

Freeze and hash baseline raw data before profiling. Choose top 10 actionable deficits based on severity and workload relevance. Profile separately on representative benchmark using supported CPU profiler, OS perf or equivalent; record profiling flags, symbols, and whether overhead is included. Identify evidence-backed hypotheses: parser/module loader, dispatch/engine, allocations/GC, async event loop, socket roundtrips, copying/backpressure, transpiler/cache, resolver/package manager. No speculative internals presented as facts. Show dominant stack/CPU or allocation/IO evidence; otherwise say hypothesis. For every proposal list workload IDs, deficit, measured baseline, likely subsystem, hypothesis, minimal change, correctness risks, expected direction (not invented predicted %), validation and rerun command. Separate feature parity backlog from performance. Rank by impact/effort and confidence; do not change runtime until baseline delivered. After user approves changes, test normal correctness suite, repeat exact baseline with new EnoJS binary and unchanged competitors/lock except new git/build hashes. Use same environment and random schedule; report before/after with paired comparisons and raw evidence. Add small quick regression subset to CI with conservative threshold; do not enforce tight microsecond thresholds on shared runners.

## 13. Definition of done

1. Four real binaries identified, versions/hashes pinned; EnoJS release build verified, or exact blocker stated.
2. Neutral runner, adapters, fixtures, smoke and correctness tests implemented; all manifest cases attempted or explicitly classified.
3. Quick and full attempts produce fixed-lock raw evidence, no fabricated results, no skipped rows hidden.
4. Results JSON schema validated, CSV complete, report ranks reproducible from samples.
5. Reports have 1–4 observed ranking where all pass, ties and uncertainty, EnoJS gap, latency, throughput, resource and compatibility evidence; missing functionality visible.
6. Prioritized backlog delivered; no runtime changes during baseline. Explain every constraint/deviation.
7. Give the user concise commands and report file paths. If only quick could be completed, say exactly why and give resume command.

