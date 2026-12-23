# Eno.js package launchers

These launchers run [Eno.js v0.1.0](https://github.com/eno-sh/enojs/releases/tag/v0.1.0), an early alpha JavaScript, TypeScript and WebAssembly runtime. The npm package and Rust crate both install the command `eno`. Choose one to avoid PATH conflicts.

## Platforms

| System | Edition | Prerequisites |
| --- | --- | --- |
| Linux x86-64 or ARM64 | Go | Recent glibc, OpenSSL 3, libstdc++, zlib and zstd |
| macOS on Intel | Go | Homebrew packages `openssl@3` and `icu4c@79` in the default prefix |
| macOS on Apple Silicon | Epic | Native arm64 shell and Homebrew packages `openssl@3` and `icu4c@79` in the default prefix |

Both launchers use /bin/sh, curl, tar, gzip and sha256sum or shasum. The first run downloads the matching native archive from GitHub Releases, checks its pinned SHA-256 digest and extracts it under `$XDG_CACHE_HOME/eno-sh` (default `~/.cache/eno-sh`). Subsequent runs reuse that cache. The Rust crate compiles the launcher only. Local installation requires no registry credentials.

Windows x64 currently has an experimental Wasm-only binary. The standalone `eno-wasm` command runs WebAssembly without a JavaScript engine.

## Try from a checkout

Run from the repository root. Each example installs into a fresh temporary directory.

### npm

```sh
prefix=$(mktemp -d)
npm pack ./packaging/manager --pack-destination "$prefix"
npm install --prefix "$prefix" "$prefix/eno-sh-eno-0.1.0.tgz"
"$prefix/node_modules/.bin/eno" --version
```

### Cargo

```sh
prefix=$(mktemp -d)
cargo install --offline --path packaging/manager --root "$prefix"
"$prefix/bin/eno" --version
```

### Nix on Linux

With flakes enabled, run `nix run . -- --version` or `nix profile install .`. The flake provides the Go edition for x86_64-linux and aarch64-linux.

### Homebrew

Use the [Eno.js Homebrew tap](https://github.com/eno-sh/homebrew-tap). Run `brew install eno-sh/tap/eno` on Linux or macOS. For standalone WebAssembly, use `brew install eno-sh/tap/eno-wasm`. See the tap for Core AI and Core Container variants.

### WinGet

The portable Windows x64 package is experimental and provides `eno-wasm`. In PowerShell, run `winget validate .\packaging\winget\manifests\e\EnoSh\EnoWasm\0.1.0` and test in Windows Sandbox. Submit only the version directory under the matching path in microsoft/winget-pkgs after native testing.

## Maintainer checks

From `packaging/manager` run `npm pack --dry-run` and `cargo package`. Confirm npm scope ownership, crate availability and release licensing before publishing. The launcher files use the repository's MIT license. The runtime workspace also declares BSD-2-Clause, so reconcile the runtime metadata before distribution.

For a new release verify every archive and platform against the release assets. Update both package versions, the launcher's version and hashes, the Homebrew formulas, Nix sources and WinGet manifests together. Never replace an existing published archive in place. Test each target with a fresh cache before announcing installation commands.
