# Eno Wasm Host ABI (`eno` / `eno:*`) & Cross-Language Usage

Any language that compiles to `wasm32-wasip1` (Go, Rust, C/C++, Zig, or a compiled Lua VM) can call Eno's native host modules via standard WebAssembly imports (`crates/eno-wasm/src/eno_host.rs`).

---

## 1. Calling Convention & Result Buffer

- Parameters pass `(ptr, len)` `i32`/`u32` byte slices in exported linear `memory` (plus `f64` for `now_ms`).
- Operations returning strings, JSON, or binary data store bytes in the host `result_buf` and return the `i32` byte length (or `-1` on error / missing feature).
- Read returned bytes using:
  - `eno.result_len() -> i32`
  - `eno.result_read(dst_ptr: u32, max_len: u32) -> i32`
- Scoped imports (e.g. module `"eno:cron"`, import `"next"`) and pre-prefixed `"eno"` imports (e.g. module `"eno"`, import `"cron_next"`) resolve identically.

---

## 2. Host Import Table (`canonical_eno_op`)

| Module | Function | Signature | Notes |
|---|---|---|---|
| `eno` | `log` / `warn` / `error` | `(ptr, len) -> ()` | Prints to stdout / stderr |
| `eno` | `exit` | `(code: i32) -> !` | Exits with `code` |
| `eno` | `now_ms` / `sleep_ms` | `() -> f64` / `(ms: u32) -> ()` | Unix epoch ms / sleep |
| `eno` | `cwd` | `() -> i32` | `result_buf`: UTF-8 working directory |
| `eno` | `result_len` / `result_read` | `() -> i32` / `(dst, max) -> i32` | Reads last `result_buf` |
| `eno:env` | `get` / `set` | `(k, kl)` / `(k, kl, v, vl) -> i32` | `result_buf` / `0` or `-1` |
| `eno:fs` | `read`, `write`, `exists`, `remove`, `mkdir`, `readdir` | `(p, pl, ...)` -> `i32` | `result_buf` for `read`/`readdir` (JSON) |
| `eno:kv` | `get`, `set`, `del` | `(k, kl, ...)` -> `i32` | In-session Wasm KV store |
| `eno:crypto` | `sha256`, `blake3`, `hmac_sha256`, `random_bytes` | `(..., out, ...) -> i32` | Writes 32-byte digest or random bytes directly |
| `eno:http` | `fetch` | `(m, ml, u, ul, b, bl) -> i32` | `result_buf`: JSON `{ status, headers, bodyBase64 }` |
| `eno:websearch` | `search` | `(q, ql) -> i32` | `result_buf`: DuckDuckGo JSON response |
| `eno:cron` | `next` | `(expr, el) -> i32` | `result_buf`: next RFC 3339 timestamp |
| `eno:vector` | `upsert` / `query` | `(id, il, v, vl)` / `(v, vl, k) -> i32` | `result_buf`: JSON `[{ id, score }]` |
| `eno:sqlx` | `exec` / `query` | `(dsn, dl, sql, sl) -> i32` | `result_buf`: `{ rowsAffected }` / JSON rows |
| `eno:s3` | `get`, `put`, `delete` | `(url, ul, key, kl, ...) -> i32` | Supports `file://` and cloud `object_store` URLs |
| `eno:tui` | `size`, `render_box`, `clear`, `raw_enable`, `raw_disable`, `print_at` | `(...) -> i32` | Ratatui box rendering & terminal control |
| `eno:router` | `match` | `(dir, dl, path, pl) -> i32` | `result_buf`: JSON `{ dir, pathname }` |
| `eno:uds` / `eno:ipc` | `send` | `(sock, sl, data, dl) -> i32` | Unix domain socket send/recv |
| `eno:tls` | `check` | `(host, hl, port) -> i32` | `result_buf`: JSON `{ ok, alpn, cipher }` |
| `eno:ssh` | `exec` | `(cfg_json, cl) -> i32` | `result_buf`: JSON `{ code, stdout, stderr }` |
| `eno:sftp` | `read` / `write` | `(cfg_json, cl) -> i32` | `result_buf`: bytes / `"ok"` |
| `eno:container` / `eno:con` | `op` / `ps` | `(req_json, rl) -> i32` | `ENO_CONTAINER_SOCKET` RPC |
| `eno:ai` | `devices`, `stats`, `configure`, `load`, `unload`, `run` | `(...) -> i32` | Requires `--features ai` (`-1` otherwise) |

---

## 3. Language Examples

- **Go (`GOOS=wasip1 GOARCH=wasm`)**:
  ```go
  //go:wasmimport eno:cron next
  func enoCronNext(ptr, l uint32) int32
  ```
- **Rust (`wasm32-wasip1`)**:
  ```rust
  #[link(wasm_import_module = "eno:ai")]
  extern "C" { fn devices() -> i32; }
  ```
- **C/C++ (`wasi-sdk` / `clang --target=wasm32-wasip1`)**:
  ```c
  __attribute__((import_module("eno:kv"), import_name("set")))
  int32_t eno_kv_set(uint32_t kp, uint32_t kl, uint32_t vp, uint32_t vl);
  ```
- **Zig (`-target wasm32-wasi`)**:
  ```zig
  extern "eno:crypto" fn blake3(ptr: u32, len: u32, out_ptr: u32) i32;
  ```
- **Lua**: compile a Lua VM (e.g. PUC-Rio Lua with `wasi-sdk` or Rust + `mlua` targeting `wasm32-wasip1`) into `.wasm` and expose those C/Rust host imports to Lua scripts.
