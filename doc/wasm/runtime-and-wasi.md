# Standalone `.wasm` Runtime & WASI Preview 1 (`LibWasm`)

Eno executes `.wasm` modules directly on **Ladybird LibWasm** (`Store::new()`) **without initializing LibJS** (`crates/eno-wasm`).

```bash
eno app.wasm arg1 arg2
```

---

## 1. Execution Lifecycle (`crates/eno-wasm/src/lib.rs`)

- Triggered automatically for `.wasm` files or inputs starting with the `\0asm` magic bytes (`00 61 73 6d`).
- Resolves function imports across:
  - `"wasi_snapshot_preview1"` and `"wasi_unstable"`
  - `"eno"` and `"eno:*"` modules ([host-abi.md](./host-abi.md))
- Binds exported `"memory"` and invokes exported `"_start"` (or fallback `"main"`).
- Default WASI preopens:
  - `"/"` -> canonical working directory (`cwd`)
  - `<cwd_canon>` -> canonical working directory (`cwd`)
  - `"/tmp"` -> OS temp directory
- Forwards CLI arguments (`os.Args`) and host environment variables (`std::env::vars()`).
- **Note:** `eno:ffi` is excluded from Wasm host imports.

---

## 2. WASI Preview 1 Syscalls (`wasi_snapshot_preview1`)

All 46 syscalls registered in `bind_wasi_import` (`crates/eno-wasm/src/wasi.rs`):
- **Args, Env, Clock & Random**: `args_get`, `args_sizes_get`, `environ_get`, `environ_sizes_get`, `clock_res_get`, `clock_time_get`, `random_get`
- **File Descriptors & Prestats**: `fd_prestat_get`, `fd_prestat_dir_name`, `fd_fdstat_get`, `fd_fdstat_set_flags`, `fd_fdstat_set_rights`, `fd_filestat_get`, `fd_filestat_set_size`, `fd_filestat_set_times`, `fd_read`, `fd_pread`, `fd_write`, `fd_pwrite`, `fd_seek`, `fd_tell`, `fd_sync`, `fd_datasync`, `fd_close`, `fd_renumber`, `fd_readdir`, `fd_advise`, `fd_allocate`
- **Path Operations**: `path_open`, `path_filestat_get`, `path_filestat_set_times`, `path_create_directory`, `path_remove_directory`, `path_unlink_file`, `path_rename`, `path_readlink` (`ENOSYS`), `path_symlink` (`ENOSYS`), `path_link` (`ENOSYS`)
- **Scheduling, Polling & Process**: `poll_oneoff`, `proc_exit`, `proc_raise` (`ENOSYS`), `sched_yield`, `sock_accept` / `sock_recv` / `sock_send` / `sock_shutdown` (`ENOSYS`)
