<div align="center">
  <img src="./assets/enojs.png" alt="Eno.js logo" width="200" />
  <h1>Eno.js</h1>
  <p>
    <strong>A modular JavaScript, TypeScript, and WebAssembly runtime</strong><br />
    <sub>Built in Rust with Ladybird's LibJS and LibWasm engines</sub>
  </p>
</div>

---

## Status

Eno.js **0.1.1-alpha** is an early-alpha release. Editions: `go`, `wasm`, `core-ai`, `core-container`, and `epic`, built for Linux (x86_64, aarch64, plus experimental riscv64/ppc64le/s390x), macOS (x86_64, aarch64), and Windows (x86_64/aarch64; WASM runtime on x86_64).

- **Website & benchmarks:** https://eno.js.org/benchmarks/
- **Source & releases:** https://github.com/eno-sh/enojs · https://github.com/eno-sh/enojs/releases
- **Package registries:** [npm `@eno-sh/*`](https://www.npmjs.com/org/eno-sh) · [crates.io `enojs-*`](https://crates.io/search?q=enojs)

## Install

**Linux & macOS:**
```bash
curl -fsSL https://raw.githubusercontent.com/eno-sh/enojs/v0.1.1-alpha/scripts/install.sh | bash -s -- --edition go --version v0.1.1-alpha
```

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/eno-sh/enojs/v0.1.1-alpha/scripts/install.ps1 | iex
```

**npm / Cargo launchers** (package version `0.1.1-alpha.1` downloads the `v0.1.1-alpha` runtime):
```bash
npm install --global @eno-sh/enojs@0.1.1-alpha.1
cargo install enojs-go --version 0.1.1-alpha.1
```

For a full edition, use `--edition epic` with the Linux/macOS installer above,
or install `@eno-sh/enojs-epic@0.1.1-alpha.1` / `enojs-epic@0.1.1-alpha.1`.
Homebrew users can install `eno-sh/tap/eno-epic`.

## Benchmarks

The [94-case benchmark pack](./benchmarks/enojs/ENOJS_BENCHMARK_SPEC.md) compares Eno.js with Node.js v26.15.1, Bun 1.5.0, and Deno 2.9.10 on a Linux x86_64 server CPU (AMD EPYC, 4 vCPU, 7.8 GiB RAM). All 652 verified records and raw evidence are in [`benchmarks/enojs/runs/master-20261229`](./benchmarks/enojs/runs/master-20261229/results.json), with highlights and known alpha limitations on [eno.js.org/benchmarks](https://eno.js.org/benchmarks/).

Notable alpha strengths: #1 in package script runs (`PK06`, 17.58 ms), single-concurrency file reads (`I02/c1`, 75.8k files/s), crypto digest (`C04`, 8.83M ops/s), steady RSS (`M01`, 26.95 MiB), and Test262 conformance tie with Node (`X01`, 96.46%).

Known alpha gaps (measured, not hidden): WebSocket upgrade returns `426 OK`, `node:https.createServer` serves plaintext, `node:http2` lacks HPACK Huffman decode, native HTTP streaming/backpressure buffers full payloads, `fs.watch` uses 250 ms polling, worker thread APIs are incomplete, sustained 15-minute load degrades p99 latency, and WPT/Node-core conformance is low. See the website benchmark page for the full list.

## License

Eno.js is released under the MIT License. See [LICENSE](./LICENSE).
