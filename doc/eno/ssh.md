# `eno:ssh`

Pure-Rust SSH client, key generator, port forwarding, and SSH server backed by `russh` (`crates/eno-api/src/ssh_api.rs`).

```ts
import { keygen, connect, createServer } from "eno:ssh";
```

---

## 1. Key Generation

`keygen(): { algorithm: "ssh-ed25519", publicKey: string, privateKey: string, fingerprint: string }`

---

## 2. SSH Client (`connect`)

```ts
const client = await connect({
  host: "127.0.0.1",
  port: 22,
  username: "root",
  password: "...",            // or privateKey / privateKeyPath + passphrase
  expectedFingerprint: "...", // optional host key pinning
  strictHostKeyChecking: false,
  keepaliveIntervalMs: 15000,
  timeoutSecs: 30,
});
```

### `SshClient`
- Property: `hostFingerprint: string | null`
- `exec(command, opts?: { input?: Uint8Array | ArrayBuffer | string })`: `Promise<{ stdout, stderr, stdoutBytes, stderrBytes, code, signal }>`
- `openChannel()`: `Promise<SshChannel>`
- `forwardOut(remoteHost, remotePort = 80, origHost = "127.0.0.1", origPort = 0)`: `Promise<SshChannel>`
- `sftp()`: `Promise<SftpClient>` (see [sftp.md](./sftp.md))
- `close()` / `disconnect()`: `Promise<void>`

### `SshChannel`
- `on(event, cb)`: emits `"data"`, `"stderr"`, `"extendedData"` (`Uint8Array`), `"exit"` (`number`), `"eof"`, `"close"`
- `write(data): boolean`
- `exec(cmd)`, `requestShell()`, `requestPty({ cols = 80, rows = 24, term = "xterm-256color" })`, `resize(cols = 80, rows = 24)`, `eof()`, `close()`

---

## 3. SSH Server (`createServer`)

```ts
const srv = createServer({
  username: "admin",
  password: "secret",
  authorizedKeys: [],
  allowAllKeys: false,
  sftp: true,
  onExec: (cmd) => ({ stdout: `ran: ${cmd}`, stderr: "", code: 0 }),
});
const { host, port, fingerprint } = srv.listen(0, "127.0.0.1");
```

- **`SshServer`**: `fingerprint: string`, `listen(port = 0, host = "127.0.0.1")`, `address()`, `close()`.
