# Releasing Eno

This document covers Eno's edition matrix, multi-OS / multi-architecture GitHub Actions release pipeline (`.github/workflows/release.yml`), packaging layout, and platform constraints discovered in the codebase.

---

## 1. Editions

Every compiled binary embeds its edition, active Cargo features, target triple, and git SHA via `crates/eno-cli/build.rs`, readable with `eno --version` and `eno --version --json`.

| Edition | Cargo Flags (`eno-cli`) | Included Components |
|---|---|---|
| `core` | `--no-default-features --features js,wasm,node-std,eno-std` | Full JS + TS + Wasm runtime (Node/Deno/Bun compatibility, `eno:*` lightweight modules) |
| `wasm` | `--no-default-features --features wasm` | Pure-Rust `LibWasm` + WASI Preview 1 + Eno Wasm host APIs (**no `LibJS` / CMake**) |
| `core-ai` | `--no-default-features --features js,wasm,node-std,eno-std,ai` | `core` + `eno:ai` (`llama.cpp` dynamic backends) |
| `core-container` | `--no-default-features --features js,wasm,node-std,eno-std,container` | `core` + `eno:container` (`kiri`, Linux matrix) |
| `epic` | `--no-default-features --features js,wasm,node-std,eno-std,ai,container` | All heavy subsystems bundled (`vm` reserved as Cargo feature placeholder) |

---

## 2. Target Matrix & Known Limitations

### Tier 1 (Required)
- **Linux**: `x86_64-unknown-linux-gnu` (`ubuntu-24.04`), `aarch64-unknown-linux-gnu` (`ubuntu-24.04-arm`) — all 5 editions.
- **macOS**: `aarch64-apple-darwin` (`macos-15`), `x86_64-apple-darwin` (`macos-15-intel`) — `core`, `wasm`, `core-ai`.

### Tier 2 (`experimental: true`, `continue-on-error: true`, `-experimental` in filenames)
- **Linux RISC-V 64 (`riscv64gc-unknown-linux-gnu`)** and **POWER LE (`powerpc64le-unknown-linux-gnu`)**: Cross-compiled on `ubuntu-24.04` using `.github/toolchains/{riscv64,powerpc64le}-linux-gnu.cmake` with `vendored-openssl`. **Known upstream limit:** `vendor/ladybird/Libraries/LibWasm/JIT/src/convention.rs` only defines register conventions for `x86_64` and `aarch64`, so `eno-wasm` (`libwasm_jit`) currently fails on `riscv64` and `ppc64le` unless Ladybird adds JIT/calling-convention support for those ISAs.
- **Linux IBM Z (`s390x-unknown-linux-gnu`)**: Marked **`wasm` edition only** in the matrix (`LibJS` requires 64-bit little-endian), and currently hits the same upstream `libwasm_jit` `x86_64`/`aarch64` register-convention limit.
- **Linux LoongArch64 (`loongarch64-unknown-linux-gnu`)**: Not included because `vendor/ladybird/AK/Platform.h` and `cmake/CMakeLists.txt` lack upstream LoongArch64 configuration in this Ladybird snapshot.
- **Windows MSVC (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`)**: Marked `experimental: true` using `vcpkg` `*-windows-static-md` triplets (`arm64-windows-static-md`, `x64-windows-static-md`) while full JS/AI MSVC builds are validated. (`wasm` edition requires the non-JS `ladybird_rust_panic*`/`ladybird_set_rust_symbol_demangler` C ABI shims in `crates/eno-cli/src/main.rs`; `x86_64-pc-windows-msvc` links and runs cleanly, while `aarch64-pc-windows-msvc` currently leaves unreferenced `ak` C++ string symbols unstripped under `link.exe`.)
- **Windows 32-bit x86 (`i686-pc-windows-msvc`)**: Marked **`wasm` edition only** in the matrix (`LibGC` enforces `static_assert(sizeof(void*) == sizeof(u64))`), and currently hits the upstream `libwasm_jit` 64-bit (`x86_64`/`aarch64`) limit.
- **`container` editions (`core-container`, `epic`)**: Restricted to Linux matrix entries because Kiri container socket orchestration targets Linux (`default_host_platform().os = "linux"`).

### Glibc & ICU Baseline Note
Ladybird's C++23 core requires `g++ >= 14` or `clang++ >= 18` and `ICU >= 76` (`LibUnicode`), while `vendor/ladybird` itself is built unmodified from upstream (`patches/ladybird.patch` is empty). Linux builds run on `ubuntu-24.04` (`g++-14`) and compile/cache ICU 76.1 (`/opt/icu-76`), bundling `libicu*.so.76*` alongside `liblagom-*.so*` under `$STAGE/lib/` (`/usr/lib/eno/` in `.deb`/`.rpm`). Cross-toolchain sysroots live under `.github/toolchains/`.

---

## 3. Artifact Naming & Packaging Layout

Tier 2 experimental artifacts always include `<version>` and `-experimental` directly in the filename:
- **Linux / macOS archives**: `eno-<version>-<edition>[-experimental]-<os>-<arch>.tar.gz`
- **Windows archives & `.exe`**: `eno-<version>-<edition>[-experimental]-windows-<arch>.{zip,exe}`
- **Debian (`.deb`)**: `eno-<edition>_<version>[-experimental]_<deb_arch>.deb`
- **RPM (`.rpm`)**: `eno-<edition>-<version>[-experimental].<rpm_arch>.rpm`

### Linux `.deb` / `.rpm` Layout (`packaging/nfpm.yaml` + `packaging/render-nfpm.sh`)
- Executable installs to `/usr/bin/eno` (`0755`).
- Shared libraries (`libeno_js_bridge.so`, `liblagom-*.so*`, `libggml*.so*`, `ggml-backends/`) install under `/usr/lib/eno/`, resolved automatically via `$ORIGIN/../lib/eno` `rpath` linked in `crates/eno-cli/build.rs`.
- Every edition sets `provides: ["eno"]` and `conflicts`/`replaces` against sibling editions so switching editions via `apt`/`dpkg` or `dnf`/`rpm` works cleanly.

### Verification Files
Every release publishes:
- `SHA256SUMS.txt`
- `manifest.json` indexed by `{ version, tag, editions: { <edition>: { <os>: { <arch>: { experimental, archive, sha256, exe?, deb?, rpm? } } } } }`
