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
- **Linux RISC-V 64 (`riscv64gc-unknown-linux-gnu`)** and **POWER LE (`powerpc64le-unknown-linux-gnu`)**: Cross-compiled on `ubuntu-24.04` using `.github/toolchains/{riscv64,powerpc64le}-linux-gnu.cmake`.
- **Linux IBM Z (`s390x-unknown-linux-gnu`)**: **`wasm` edition only**. `vendor/ladybird/Libraries/LibJS/Rust/build.rs` and `LibGC` strictly require 64-bit little-endian (`target_endian = "little"`), so big-endian `s390x` cannot compile `LibJS`.
- **Linux LoongArch64 (`loongarch64-unknown-linux-gnu`)**: Not included because `vendor/ladybird/AK/Platform.h` and `cmake/CMakeLists.txt` lack upstream LoongArch64 configuration in this Ladybird snapshot.
- **Windows MSVC (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`)**: Marked `experimental: true` until native MSVC `LibJS` + `vcpkg` + `llama.cpp` CI runs are verified end-to-end (previous Windows verification used MinGW `x86_64-pc-windows-gnu`).
- **Windows 32-bit x86 (`i686-pc-windows-msvc`)**: **`wasm` edition only**. `vendor/ladybird/Libraries/LibGC/BlockAllocator.cpp` and `NanBoxedValue.h` enforce `static_assert(sizeof(void*) == sizeof(u64))`, preventing 32-bit `LibJS` builds.
- **`container` editions (`core-container`, `epic`)**: Restricted to Linux matrix entries because Kiri container socket orchestration targets Linux (`default_host_platform().os = "linux"`).

### Glibc Baseline Note
Ladybird's C++23 core requires `g++ >= 14` or `clang++ >= 18`, so Linux builds run on `ubuntu-24.04` (`g++-14`) rather than older runners with GCC 11/12. Cross-toolchain sysroots live under `.github/toolchains/`.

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
