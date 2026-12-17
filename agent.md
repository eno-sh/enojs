# Eno (`enojs`) — Agent Guide

Eno is a server-side JavaScript, TypeScript, and WebAssembly runtime built in Rust around Ladybird's **LibJS** and **LibWasm** (`vendor/ladybird/`).

## Repository Layout

- `crates/eno-cli/`: `eno` CLI entrypoint ([main.rs](crates/eno-cli/src/main.rs)) and native npm/package runner ([npm.rs](crates/eno-cli/src/npm.rs)).
- `crates/eno-core/`: Tokio `current_thread` + `LocalSet` event loop ([host.rs](crates/eno-core/src/host.rs)), ESM/CJS/JSON/TS module resolver & loader ([loader.rs](crates/eno-core/src/loader.rs)), `import.meta.glob` transform ([import_meta_glob.rs](crates/eno-core/src/import_meta_glob.rs)), and timers.
- `crates/eno-js/`: C++23 ↔ Rust FFI bridge (`cpp/eno_js_bridge.{h,cpp}`) and safe `JsVm` / `JsValue` / `JsRoot` API.
- `crates/eno-js-shim/`: Thin `staticlib` imported by Ladybird's CMake build into `libeno_js_bridge.so`, bridging ESM/JSON parsing, module loading/export resolution, `import.meta`, `JSON.stringify`, and promise handled flags through `libjs_rust::api`.
- `crates/eno-node/`: Node.js built-ins (`node:*` and bare aliases), Web/Node globals (`Buffer`, `fetch`, `Blob`, `File`, `FileReader`, `CompressionStream`, `navigator.storage` OPFS, `indexedDB`, `localStorage`/`sessionStorage`, `caches`, `URL.createObjectURL`, `crypto`, `WebAssembly`), V8 `Error.prepareStackTrace` / `CallSite` support ([lib.rs](crates/eno-node/src/lib.rs)), Bun (`bun`, `bun:sqlite`, `bun:test`, `bun:ffi`), `eno:kv`, and Deno (`Deno`, `Deno.openKv`) compatibility APIs.
- `crates/eno-api/`: Native `eno:*` built-in modules (`eno:runtime`, `eno:color`, `eno:fs`, `eno:http`, `eno:env`, `eno:process`, `eno:tui`, `eno:ffi`, `eno:ssh`, `eno:sftp`, `eno:tls`, `eno:cron`, `eno:vector`, `eno:s3`, `eno:sqlx`, `eno:container`/`eno:con`, `eno:uds`/`eno:ipc`, `eno:websearch`).
- `crates/eno-ai/`: Native `eno:ai` Cloudflare Workers AI-compatible LLM, multimodal (`mtmd`), decision, embedding/reranking, continuous-batching `SlotWorker` & `AiRouter` load balancer powered by `llama.cpp` (`llama-cpp-2`, dynamic `ggml-backends` by default via `ai-plugins`).
- `crates/eno-console/`: Syntax-highlighted console output, CSS `%c` styling, and Ratatui tables/panels.
- `crates/eno-ext/`: Native TypeScript/TSX transpiler (`deno_ast` / SWC `swc_ecma_transforms_typescript` + JSX/decorator lowering) & strip-only mode ([ts.rs](crates/eno-ext/src/ts.rs)), shared HTTP wire client/server helpers ([http_wire.rs](crates/eno-ext/src/http_wire.rs)), runtime host traits, and subsystem stubs.
- `vendor/ladybird/`: Upstream Ladybird dependency (`LibJS`, `LibWasm`, `LibGC`, `AK`).
- `cmake/`: Headless CMake build configuration for LibJS / bridge libraries.
- `tests/`: End-to-end JS integration scripts (`01_*` through `18_*` and `run_all.sh`).

## Build & Verification Commands

Run single-threaded offline builds inside this workspace when dependencies are already vendored/locked:

```bash
# Build the CLI binary
CARGO_INCREMENTAL=0 cargo build --offline -p eno-cli -j 1

# Run unit & integration tests per crate
CARGO_INCREMENTAL=0 cargo test --offline -p eno-cli -p eno-ext -p eno-core -p eno-api -p eno-console -p eno-js -j 1

# Run JS runtime test suite & Hono smoke test
./tests/run_all.sh
./target/debug/eno test-js/hono-app/test.mjs
```

Notes:
- Avoid adding direct dependencies that are not already in `Cargo.toml` / `Cargo.lock` unless updating the lockfile intentionally.
- Avoid invoking the `eno-node` test target standalone until `-llagom-ak` link ordering in the build script is adjusted (`eno-cli` exercises `eno-node` end-to-end via `./tests/run_all.sh`).

## Upstream `vendor/ladybird` Policy

1. **Keep Ladybird as the upstream priority**: Prefer implementing Node/Bun/Deno/npm shims and JS/Rust polyfills inside `crates/` rather than patching `vendor/ladybird/`, so syncing upstream `LibJS` and `LibWasm` updates stays straightforward.
2. **Existing minimal patches in `vendor/ladybird/`** (re-apply or verify on upstream updates):
   - ARM64 39-bit VA (`512 GiB`) cage compatibility: `Libraries/LibGC/PrimitiveStorage.h`, `Libraries/LibJS/Flap/tests/interpreter-layout.conf`, `Libraries/LibJS/Rust/build.rs`. Also `crates/eno-cli/src/main.rs` sets `LIBJS_JIT=compile-threads=1` by default on Linux `aarch64`.
   - LibWasm software bounds checks & stepped memory reservations: `Libraries/LibWasm/Module/src/validator.rs` (`CheckedAddress`) and `Libraries/LibWasm/Engine/src/runtime/memory.rs` (`Reservation::try_reserve`).

## Package Manager, CLI & Compatibility Rules

- **CLI execution (`crates/eno-cli/src/main.rs`)**:
  - `eno <bin>` / `eno run <target>`: searches ancestor `node_modules/.bin` and executes JS/TS/Node-shebang CLIs (such as `astro`, `vite`, `tsc`) directly in `EnoRuntime`, or runs `package.json` `"scripts"` with ancestor `.bin` dirs and temporary `node`/`bun` → `eno` symlinks prepended to `PATH`.
  - Accepts compatibility flags (`--bun`, `--experimental-strip-types`, `--allow-*`) and passes flags after target commands (`eno astro --help`, `eno astro dev --port 4395`).
- **Native npm commands (`crates/eno-cli/src/npm.rs`)**:
  - `eno init`, `eno install` (`i`), `eno ci`, `eno add`, `eno remove` (`rm`), `eno update` (`up`), `eno x` (`dlx`).
  - Supports `package.json`, `package-lock.json` (`lockfileVersion` 1/2/3), SemVer ranges, OS/CPU optional dependency filtering, SRI `sha512`/`sha256` tarball checks, and `.bin` symlinks.
- **Module resolution (`crates/eno-core/src/loader.rs`)**:
  - Respects CJS `require` vs ESM `import` conditional `package.json` `"exports"`, handles `.ts`/`.tsx`/`.mts`/`.cts`/`.jsx`, and skips type-only definitions during runtime probing.
- **Debugging external apps**:
  - Do not edit third-party packages inside an app's `node_modules/`. Fix missing runtime semantics in `crates/eno-*` instead.
  - On ARM64 hosts with `<48-bit` user virtual address space where Cloudflare's `workerd` binary (`tcmalloc` `MmapAligned()`) cannot start, external projects that support an adapter fallback should check a generic env var such as `JS_EXT_RUNTIME=node` rather than project-specific env names.
  - When running Astro CLIs in sandboxed/automated shells, set `XDG_CONFIG_HOME=/tmp/eno-cfg` and `ASTRO_DEV_BACKGROUND=0` so telemetry/config writes stay writable and dev servers stay in the foreground.
