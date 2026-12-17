# Standalone Binary Compiler (`eno compile`)

`eno compile` bundles an entrypoint JS/TS/JSX file, all static/dynamic `import`/`require()` dependencies, config files, and `--embed` assets into a single native executable with **zero `eno` runtime installation required** on the target machine (`crates/eno-compile`).

---

## 1. CLI Syntax & Flags

```bash
eno compile <ENTRY> [OPTIONS]
```

| Flag | Default | Description |
|---|---|---|
| `-o`, `--output <PATH>` | `"app"` | Output executable path (auto-appends `.exe` for `windows-x64`; extensionless with `0o755` permissions on Linux/macOS). |
| `--target <TARGET>` | Host OS/arch | Target platform triple/slug. |
| `--embed <PATH>` | — | Extra file or directory recursively embedded into `EnoVfs` (repeatable). |
| `--minify` | `false` | Light JS minification (`minify_js_light`) stripping blank lines, `//` lines, and outer whitespace. |
| `--stub <PATH>` | Auto-resolved | Explicit runtime stub binary to wrap. |
| `--features <FEAT>` | — | Opt-in feature flags metadata (repeatable). |
| `-v`, `--verbose` | `false` | Prints entry/binary/VFS byte counts and per-entry `[compression, mime_type]` table. |

---

## 2. Supported Targets (`--target`)

| Canonical Slug | Accepted Aliases |
|---|---|
| `linux-x64` | `linux-x86_64`, `x86_64-unknown-linux-gnu` |
| `linux-arm64` | `linux-aarch64`, `aarch64-unknown-linux-gnu` |
| `windows-x64` | `win-x64`, `x86_64-pc-windows-gnu`, `x86_64-pc-windows-msvc` |
| `macos-arm64` | `darwin-arm64`, `aarch64-apple-darwin` |
| `macos-x64` | `darwin-x64`, `x86_64-apple-darwin` |

---

## 3. Stub Lookup Order

1. `--stub <PATH>`
2. `ENO_COMPILE_STUB_<TARGET_UPPER_SNAKE>` (e.g. `ENO_COMPILE_STUB_WINDOWS_X64`, `ENO_COMPILE_STUB_LINUX_X64`)
3. `~/.eno/stubs/<slug>/eno` (or `eno.exe` on Windows)
4. `std::env::current_exe()` when `--target` matches the host OS/arch

---

## 4. `ENOCMP01` Format & Zero-Extraction Self-Boot

- **Asset compression**:
  - Pre-compressed formats (`.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.ico`, `.mp4`, `.webm`, `.mp3`, `.wav`, `.woff2`, `.pdf`, `.wasm`) and entries `< 64` bytes are stored raw (`COMPRESSION_NONE`).
  - Code, configs, SVGs, and text assets `>= 64` bytes use pure-Rust `lz4_flex` (`COMPRESSION_LZ4`) when smaller than uncompressed bytes.
- **Trailer**: appends `[entries...] + [VfsManifest JSON] + [u64 LE manifest_len] + [28-byte ENOCMP01 trailer: magic + vfs_offset + vfs_len + CRC32]`.
- **macOS signing**: strips any prior trailer from the stub and runs ad-hoc `codesign --force --sign -` when producing Mach-O binaries on macOS.
- **Self-boot**: at process startup, `EnoVfs::try_from_current_exe()` verifies `ENOCMP01` and the CRC32 checksum, mounts `EnoVfs` in memory with zero temp-file extraction, resolves `eno-vfs://` imports & [`EnoFile`](./eno-file.md) reads directly from the binary, and passes CLI arguments directly to the embedded script.

```bash
eno compile ./src/main.ts -o ./myapp --embed ./public --minify
./myapp --port 8080
```
