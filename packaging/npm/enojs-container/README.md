# @eno-sh/enojs-container

**Eno.js 0.1.1-alpha** launcher for the `-container` edition — a modular JavaScript, TypeScript, and WebAssembly runtime built in Rust with Ladybird's LibJS and LibWasm engines.

- Website: https://eno.js.org
- Repository: https://github.com/eno-sh/enojs
- Release: https://github.com/eno-sh/enojs/releases/tag/v0.1.1-alpha
- Benchmarks: https://eno.js.org/benchmarks/

Install globally with `npm install --global @eno-sh/enojs-container@0.1.1-alpha.1`. This installs the `enojs--container` command. Set `ENO_EDITION` to override the default. Runtime artifacts are downloaded from the pinned Eno.js v0.1.1-alpha GitHub release and SHA-256 verified on first run.

Supported targets: Linux x86_64/aarch64, macOS x86_64/aarch64, Windows x86_64/aarch64 (availability varies by edition; Windows WASM runtime is available for x86_64).

Eno.js is early alpha. See the [benchmark results and known limitations](https://eno.js.org/benchmarks/) for the measured 94-case comparison against Bun, Deno, and Node.js (Linux x86_64 server CPU).

License: MIT
