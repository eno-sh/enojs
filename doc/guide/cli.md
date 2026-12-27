# Eno CLI, Package Manager, REPL & Environment Variables

## 1. Usage

```bash
eno [OPTIONS] [COMMAND] [ARGS...]
eno [OPTIONS] <FILE_OR_SCRIPT> [-- ARGS...]
```

- **Interactive TTY stdin (no args)**: starts the interactive REPL.
- **Piped / non-TTY stdin (no args)**: reads stdin to EOF and runs `run_eval`.
- **`.wasm` positional file** (by `.wasm` extension or `\0asm` magic bytes): executes standalone on Ladybird `LibWasm` with zero `LibJS` initialization.

---

## 2. Top-Level Options

| Flag | Description |
|---|---|
| `-h`, `--help` | Print CLI help. |
| `-V`, `--version` | Print `eno`, `libjs`, `libwasm`, and `typescript` versions, build profile, target triple, and attribution banner. |
| `-e`, `--eval <CODE>` | Evaluate inline JS/TS code. |
| `-p`, `--print <CODE>` | Evaluate inline code and print inspected result. |
| `-m`, `--module` | Force ES module mode for `-e`/`-p` or file execution. |
| `--cjs` | Force CommonJS mode for file execution. |
| `-c`, `--check` | Syntax-check / parse file without executing it. |
| `--color` / `--no-color` | Force or disable ANSI color output (default: auto). |
| `--features` | Print engine details and compiled Cargo feature flags. |

Hidden drop-in compatibility flags accepted silently: `--experimental-strip-types`, `--no-warnings`, `-A`, `--allow-all`, `--allow-read`, `--allow-write`, `--allow-net`, `--allow-env`, `--allow-run`, `--bun`.

---

## 3. Node & Bun Symlink Shim Mode

When `eno` is invoked via a symlink whose filename stem is `"node"` or `"bun"`:
- `-v` / `--version` prints `"v22.23.4"` (`node`) or `"1.2.0"` (`bun`).
- `--input-type=module` maps to `--module`; `--input-type=commonjs` maps to `--cjs`.
- Flags such as `--bun`, `--enable-source-maps`, `--no-deprecation`, `--trace-warnings`, `--preserve-symlinks`, `--expose-gc`, `--max-old-space-size*`, `--dns-result-order*`, `--conditions=*`, and `--experimental-*` are stripped before forwarding positional args.

---

## 4. Subcommands

| Subcommand | Aliases | Arguments / Flags | Description |
|---|---|---|---|
| `run` | — | `<FILE_OR_SCRIPT_AND_ARGS...>` | Run a file, `package.json` `"scripts"` entry (preferred over file lookup), or `node_modules/.bin` binary. |
| `test` | — | `[FILE_AND_ARGS...]` | Run test file or `package.json` `"test"` script. |
| `eval` | — | `<CODE>` | Evaluate inline expression. |
| `repl` | — | — | Interactive JS REPL (dot commands: `.help`, `.features`, `.gc`, `.exit`, `.quit`). |
| `init` | — | `-y`, `--yes` | Initialize `package.json`. |
| `install` | `i` | `-D`/`--save-dev` (`dev`), `-O`/`--save-optional` (`optional`), `-E`/`--save-exact` (`exact`), `--frozen-lockfile`, `[specs...]` | Install from `package.json` / `package-lock.json` or install specified packages. |
| `ci` | — | — | Clean install exact versions from `package-lock.json`. |
| `add` | — | `-D`/`--dev` (`save-dev`), `-O`/`--optional` (`save-optional`), `-E`/`--exact` (`save-exact`), `<specs...>` | Install and record dependencies in `package.json`. |
| `remove` | `rm` | `<pkgs...>` | Remove packages from `package.json` and `node_modules`. |
| `update` | `up` | `[pkgs...]` | Update installed dependencies. |
| `upgrade` | — | `--version <VER>`, `--edition <ED>`, `--check`, `--force` | Self-upgrade the `eno` runtime binary from GitHub Releases (`SHA256SUMS.txt` verified). |
| `exec` | `x`, `dlx` | `<PACKAGE_AND_ARGS...>` | Run a package binary. |
| `compile` | — | `<ENTRY>`, `-o`/`--output`, `--target`, `--embed`, `--minify`, `--features`, `--stub`, `-v`/`--verbose` | Build a standalone executable (see [compile.md](./compile.md)). |

---

## 5. Environment Variables

| Variable | Purpose |
|---|---|
| `ENO_NPM_REGISTRY` | Overrides npm registry URL (falls back to `npm_config_registry`, `.npmrc`, then `https://registry.npmjs.org`). |
| `ENO_COMPILE_STUB_<TARGET>` | Custom stub binary path per target slug (e.g. `ENO_COMPILE_STUB_WINDOWS_X64`). |
| `ENO_CONTAINER_SOCKET` | Unix socket path for Wasm `container_op` (default: `/run/kiri/kiri.sock`). |
| `ENO_CONTAINER_HOST` | Overrides container socket/TCP daemon address for `eno:container`. |
| `ENO_STORAGE_DIR` / `ENO_DATA_DIR` / `ENO_CACHE_DIR` | Overrides storage root directories. |
| `ENO_OPFS_DIR` / `ENO_IDB_DIR` / `ENO_LOCALSTORAGE_PATH` / `ENO_KV_PATH` | Overrides OPFS, IndexedDB, `localStorage`, and `eno:kv` paths. |
| `ENO_ORIGIN` | Origin partition string for Web storage APIs. |
| `NO_COLOR` / `FORCE_COLOR` | Standard ANSI color overrides in `Auto` color mode. |
| `LIBJS_JIT` | Automatically defaulted to `compile-threads=1` on `linux/aarch64` if unset. |
