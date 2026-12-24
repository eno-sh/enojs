<div align="center">
  <img src="./assets/enojs.png" alt="Eno.js logo" width="200" />
  <h1>Eno.js</h1>
  <p>
    <strong>A modular JavaScript, TypeScript, and WebAssembly runtime</strong><br />
    <sub>Built in Rust with Ladybird's LibJS and LibWasm engines</sub>
  </p>
  <p>
    <a href="https://eno-js.pages.dev/">Website and documentation</a> ·
    <a href="https://eno-js.pages.dev/downloads/">Downloads</a> ·
    <a href="https://github.com/eno-sh/enojs/releases">GitHub releases</a>
  </p>
</div>

---

## Status

Eno.js is in early alpha. APIs and edition availability may change between releases.
Release `v0.1.0` includes prebuilt binaries; see the platform notes below before
installing.

## Install

The install scripts download a release asset, verify its SHA-256 checksum, and install
the `eno` command. These commands pin the current release so the installed version is
clear.

### Linux — JavaScript, TypeScript, and WebAssembly

Linux supports all published editions. The `go` edition is the general-purpose default:

```bash
curl -fsSL https://eno-js.pages.dev/install.sh | bash -s -- --edition go --version v0.1.0
```

Choose another edition by replacing `go` with `wasm`, `core-ai`, `core-container`, or
`epic`. For example:

```bash
curl -fsSL https://eno-js.pages.dev/install.sh | bash -s -- --edition core-ai --version v0.1.0
```

On Linux and macOS, the script installs to `~/.eno/bin`. If `eno` is not on your
`PATH`, add this to `~/.bashrc` or `~/.zshrc`, then open a new terminal:

```bash
export PATH="$HOME/.eno/bin:$PATH"
```

Debian/Ubuntu `.deb` and Fedora/RHEL `.rpm` packages are also available from the
[Downloads page](https://eno-js.pages.dev/downloads/).

### macOS — WebAssembly only in v0.1.0

The prebuilt macOS release supports the `wasm` edition, not JavaScript or TypeScript:

```bash
curl -fsSL https://eno-js.pages.dev/install.sh | bash -s -- --edition wasm --version v0.1.0
```

For JavaScript and TypeScript on macOS, [build from source](#build-from-source).

### Windows x64 — experimental WebAssembly only

Open PowerShell and run:

```powershell
& ([scriptblock]::Create((irm https://eno-js.pages.dev/install.ps1))) -Edition wasm -Version v0.1.0
```

This experimental build installs `eno.exe` under `%USERPROFILE%\.eno\bin` and adds that
directory to your user `PATH`. The `go`, `core-ai`, `core-container`, and `epic`
JavaScript/TypeScript editions are not available as native Windows binaries in v0.1.0.

### Verify

After installation, open a new terminal if needed and run:

```bash
eno --version
eno --features
```

## Build from source

Building from source is the option for JavaScript and TypeScript on macOS, custom
architectures, or unreleased changes. You need Git, Rust, CMake, Ninja, and a C++20
compiler.

```bash
git clone --recursive https://github.com/eno-sh/enojs.git
cd enojs
./scripts/apply-patches.sh
cargo build --release -p eno-cli --no-default-features --features js,wasm,node-std,eno-std
```

The resulting executable is `target/release/eno`. For other source-build editions and
platform requirements, see the
[Build from Source guide](https://eno-js.pages.dev/guides/build-from-source/).

## License

Eno.js is released under the MIT License. See [LICENSE](./LICENSE).
