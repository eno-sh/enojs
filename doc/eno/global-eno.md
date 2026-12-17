# `globalThis.eno` / `globalThis.Eno`

Defined in `crates/eno-core/src/lib.rs` and `crates/eno-api/src/router_api.rs`, `globalThis.eno` (and its alias `globalThis.Eno`) exposes runtime metadata, `eno.file()`, `FileSystemRouter`, and lazy accessors for every registered `eno:*` module.

---

## Properties & Lazy Accessors

| Member | Type | Description |
|---|---|---|
| `eno.version` | `string` | `CARGO_PKG_VERSION` string. |
| `eno.features` | `string[]` | Array of compiled Cargo feature flags (e.g. `["node-std", "eno-std", "ai"]`). |
| `eno.file(path)` | [`EnoFile`](../guide/eno-file.md) | Opens a lazy `EnoFile` handle from disk or `eno-vfs://`. |
| `eno.FileSystemRouter` | Class | Alias of `FileSystemRouter` from [`eno:router`](./router.md). |
| `eno.runtime` | Module | Lazy getter for [`eno:runtime`](./runtime.md). |
| `eno.color` | Module | Lazy getter for [`eno:color`](./color.md). |
| `eno.env` | Module | Lazy getter for [`eno:env`](./env.md). |
| `eno.process` | Module | Lazy getter for [`eno:process`](./process.md). |
| `eno.fs` | Module | Lazy getter for [`eno:fs`](./fs.md). |
| `eno.http` | Module | Lazy getter for [`eno:http`](./http.md). |
| `eno.tui` | Module | Lazy getter for [`eno:tui`](./tui.md). |
| `eno.ffi` | Module | Lazy getter for [`eno:ffi`](./ffi.md). |
| `eno.ssh` | Module | Lazy getter for [`eno:ssh`](./ssh.md). |
| `eno.sftp` | Module | Lazy getter for [`eno:sftp`](./sftp.md). |
| `eno.tls` | Module | Lazy getter for [`eno:tls`](./tls.md). |
| `eno.cron` | Module | Lazy getter for [`eno:cron`](./cron.md). |
| `eno.vector` | Module | Lazy getter for [`eno:vector`](./vector.md). |
| `eno.s3` | Module | Lazy getter for [`eno:s3`](./s3.md). |
| `eno.sqlx` | Module | Lazy getter for [`eno:sqlx`](./sqlx.md). |
| `eno.container` / `eno.con` | Module | Lazy getter for [`eno:container`](./container.md). |
| `eno.uds` / `eno.ipc` | Module | Lazy getter for [`eno:uds`](./uds.md). |
| `eno.websearch` | Module | Lazy getter for [`eno:websearch`](./websearch.md). |
| `eno.router` | Module | Lazy getter for [`eno:router`](./router.md). |
| `eno.kv` | Module | Lazy getter for [`eno:kv`](./kv.md). |
| `eno.ai` | AI Object | Lazy getter for [`eno:ai`](./ai.md) (automatically unwraps `.ai`). |

---

## Example

```ts
console.log(eno.version, eno.features);
const nextTick = eno.cron.next("*/5 * * * *");
const devs = eno.ai.devices();
const f = eno.file("./README.md");
```
