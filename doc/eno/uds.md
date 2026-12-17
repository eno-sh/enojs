# `eno:uds` (alias `eno:ipc`)

Inter-process communication using Unix domain sockets on Unix (`stream` + `datagram`) and Windows named pipes (`\\.\pipe\eno-uds-...`) for stream `createServer` / `listen` / `connect` on Windows (`crates/eno-api/src/uds_api.rs`).

```ts
import { createServer, connect, pair, datagram, exists, unlink, platform } from "eno:uds";
// or from "eno:ipc"
```

---

## Stream Sockets

- **`platform`**: `"unix"` | `"windows"`
- **`createServer(handler)` / `createServer(pathOrOpts, handler)` / `listen(pathOrOpts, handler)`**:
  - `opts`: `{ path?: string, unlinkExisting?: boolean (true), mode?: number }`.
  - Returns `UdsServer`: `{ path?, listen(pathOrOpts) -> { path }, address() -> { path } | null, close() }`.
- **`connect(pathOrOpts)`**: `Promise<UdsSocket>`
- **`pair()`**: `[UdsSocket, UdsSocket]` (Unix only)

### `UdsSocket`
- Properties: `path?`, `remoteAddress?`, `peerCred: { pid: number | null, uid: number, gid: number } | null`
- Methods: `read(maxBytes = 65536)`, `readText(maxBytes = 65536)`, `readExact(len)`, `write(data)`, `writeAll(data)`, `flush()`, `close()`, `end()`, `shutdown()`

---

## Datagram Sockets (`datagram`, Unix only)

- `datagram.bind(path)` -> `UdsDatagram`
- `datagram.unbound()` -> `UdsDatagram`
- `datagram.pair()` -> `[UdsDatagram, UdsDatagram]`
- **`UdsDatagram`**: `localAddress()`, `peerAddress()`, `connect(path)`, `send(data, targetPath?)`, `recv(maxBytes = 65536)`, `recvFrom(maxBytes = 65536)` (returns `{ data, text, from }`), `close()`

---

## Helpers

- `exists(path): boolean`
- `unlink(path): undefined`
