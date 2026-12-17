# `Deno` Compatibility (`globalThis.Deno`)

Lazily installed on `globalThis.Deno` (`crates/eno-node/src/deno_api.rs`). Note: `deno:*` module specifiers are not registered; APIs live under `globalThis.Deno`.

---

## Namespace Overview

- **Metadata & Process**: `version`, `build`, `pid`, `ppid`, `args`, `mainModule`, `noColor`, `execPath()`, `cwd()`, `chdir(dir)`, `exit(code?)`, `uid()`, `gid()`, `hostname()`, `osRelease()`, `osUptime()`, `loadavg()`, `memoryUsage()`, `systemMemoryInfo()`, `addSignalListener()`, `removeSignalListener()`
- **`Deno.env`**: `get`, `set`, `delete`, `has`, `toObject`
- **`Deno.permissions`**: `query`, `request`, `revoke`, `querySync`, `requestSync`, `revokeSync`
- **`Deno.errors`**: `NotFound`, `PermissionDenied`, `ConnectionRefused`, `ConnectionReset`, `ConnectionAborted`, `NotConnected`, `AddrInUse`, `AddrNotAvailable`, `BrokenPipe`, `AlreadyExists`, `InvalidData`, `TimedOut`, `Interrupted`, `WouldBlock`, `UnexpectedEof`, `BadResource`, `Http`, `Busy`, `NotSupported`, `FilesystemLoop`, `NotCapable`
- **Filesystem**: `readTextFile[Sync]`, `readFile[Sync]`, `writeTextFile[Sync]`, `writeFile[Sync]`, `stat[Sync]`, `lstat[Sync]`, `mkdir[Sync]`, `remove[Sync]`, `rename[Sync]`, `copyFile[Sync]`, `realPath[Sync]`, `readLink[Sync]`, `symlink[Sync]`, `chmod[Sync]`, `truncate[Sync]`, `readDir[Sync]`, `makeTempDir[Sync]`, `makeTempFile[Sync]`, `open[Sync]`, `create[Sync]`, `SeekMode`, `FsFile`
- **HTTP, Subprocesses, KV & Test**:
  - `Deno.serve(optsOrHandler, handler?)` -> `{ finished, addr, shutdown(), ref(), unref() }`
  - `new Deno.Command(cmd, opts?)` (`outputSync()`, `output()`, `spawn()`)
  - `Deno.openKv(path?)`, `Deno.Kv`, `Deno.KvU64` (backed by [`eno:kv`](../eno/kv.md))
  - `Deno.test(...)`, `Deno.inspect(...)`, `Deno.consoleSize()`, `Deno.stdin`, `Deno.stdout`, `Deno.stderr`
