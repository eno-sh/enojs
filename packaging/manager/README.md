# Eno.js package launchers

These launchers run [Eno.js v0.1.1-alpha](https://github.com/eno-sh/enojs/releases/tag/v0.1.1-alpha), an early alpha JavaScript, TypeScript and WebAssembly runtime. The corrected npm and Cargo launchers are edition-specific packages versioned `0.1.1-alpha.1`; the previously published `0.1.1-alpha` registry packages are immutable and still download runtime `0.1.0`.

## Separate npm packages

The unscoped npm name `enojs` belongs to an unrelated project, so use the EnoSh scope:

| Edition | Install | Command |
| --- | --- | --- |
| Platform default (`go`, or `epic` on Apple Silicon) | `npm install --global @eno-sh/enojs@0.1.1-alpha.1` | `enojs` |
| Standalone Wasm | `npm install --global @eno-sh/enojs-wasm@0.1.1-alpha.1` | `enojs-wasm` |
| Core AI | `npm install --global @eno-sh/enojs-ai@0.1.1-alpha.1` | `enojs-ai` |
| Core Container | `npm install --global @eno-sh/enojs-container@0.1.1-alpha.1` | `enojs-container` |
| Epic (AI + Container) | `npm install --global @eno-sh/enojs-epic@0.1.1-alpha.1` | `enojs-epic` |
| Legacy Core | `npm install --global @eno-sh/enojs-core@0.1.1-alpha.1` | `enojs-core` |

## Separate Cargo crates

Install the selected edition with `cargo install <crate> --version 0.1.1-alpha.1`. Available crates and installed commands are `enojs-go` → `enojs`, `enojs-wasm` → `enojs-wasm`, `enojs-ai` → `enojs-ai`, `enojs-container` → `enojs-container`, `enojs-epic` → `enojs-epic`, and `enojs-core` → `enojs-core`.

## Editions

The launcher selects a prebuilt edition from the v0.1.1-alpha release. Set `ENO_EDITION` to override the default.

| Edition | What it includes |
| --- | --- |
| `go` | Full JavaScript, TypeScript and WebAssembly runtime (baseline; no AI or container support) |
| `wasm` | Standalone WebAssembly and WASI runtime without the JavaScript engine |
| `core-ai` | `go` plus `eno:ai` (`llama.cpp` backends) |
| `core-container` | `go` plus `eno:container` (`kiri`) |
| `epic` | `go` plus both `eno:ai` and `eno:container` |
| `core` | Alias for `go` on every supported platform |

## Platforms

| System | Default edition | Available editions |
| --- | --- | --- |
| Linux x86-64 or ARM64 | `go` | `go`, `wasm`, `core`, `core-ai`, `core-container`, `epic` |
| macOS on Intel | `go` | `go`, `wasm`, `core`, `core-ai`, `core-container`, `epic` |
| macOS on Apple Silicon | `epic` | `go`, `wasm`, `core`, `core-ai`, `core-container`, `epic` |
| Windows x86-64 (experimental) | `wasm` | `wasm` (`core`/`go` fall back to `wasm`) |

Set the edition explicitly when needed, for example `ENO_EDITION=wasm eno app.wasm` or `ENO_EDITION=core-ai eno app.ts`. The v0.1.1-alpha release has Windows x64 `go` and `wasm` and Windows ARM64 `go` binaries, but these registry launchers continue to select the Windows x64 `wasm` executable. For full Windows editions use the release archives or install script. Unsupported systems get an error that lists the available editions for the platform.

On Linux and macOS the launcher uses /bin/sh, curl, tar, gzip and sha256sum or shasum. The first run downloads the matching native archive from GitHub Releases, checks its pinned SHA-256 digest and extracts it under `$XDG_CACHE_HOME/eno-sh` (default `~/.cache/eno-sh`). Subsequent runs reuse that cache.

On Windows x86-64 the npm launcher uses Node's HTTPS client and the Rust crate uses PowerShell (`Invoke-WebRequest` and `Get-FileHash`). Both download the pinned Windows `.exe` once under `%LOCALAPPDATA%\eno-sh` (falling back to `%USERPROFILE%\eno-sh`), verify its SHA-256 digest and run it. The Rust crate compiles the launcher only. Local installation requires no registry credentials.

The standalone `eno-wasm` command runs WebAssembly without a JavaScript engine.

## Try from a checkout

Run from the repository root. Each example installs into a fresh temporary directory.

### npm

```sh
npm install --global @eno-sh/enojs
enojs --version
```

### Cargo

```sh
prefix=$(mktemp -d)
cargo install --offline --path packaging/cargo-launchers/enojs-go --root "$prefix"
"$prefix/bin/enojs" --version
```

### Nix on Linux and macOS

With flakes enabled, run `nix run . -- --version` or `nix profile install .`. The flake provides every edition as a package attribute on x86_64/aarch64 Linux and macOS.

### Homebrew

Use the [Eno.js Homebrew tap](https://github.com/eno-sh/homebrew-tap). Run `brew install eno-sh/tap/eno` on Linux or macOS. For the full AI + Container edition, use `brew install eno-sh/tap/eno-epic`. Separate Go, Wasm, Core AI, and Core Container formulas are also available.

### WinGet

The portable Windows x64 package is experimental and provides `eno-wasm`. In PowerShell, run `winget validate .\packaging\winget\manifests\e\EnoSh\EnoWasm\0.1.0` and test in Windows Sandbox. Submit only the version directory under the matching path in microsoft/winget-pkgs after native testing.

### Windows install script

`scripts/install.ps1` accepts `-Edition auto` (default) and selects the first available Windows asset (currently `go` on Windows x64/ARM64). The earlier `-Edition` values remain supported.

## Maintainer checks

From `packaging/manager` run `npm pack --dry-run` and `cargo package`. Confirm npm scope ownership, crate availability and release licensing before publishing. The launcher files use the repository's MIT license. The runtime workspace also declares BSD-2-Clause, so reconcile the runtime metadata before distribution.

For a new release verify every archive and platform against the release assets. Update both package versions, the launcher's version and hashes, the Homebrew formulas, Nix sources and WinGet manifests together. Never replace an existing published archive in place. Test each target with a fresh cache before announcing installation commands.

Website: https://eno.js.org
