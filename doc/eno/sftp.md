# `eno:sftp`

Pure-Rust SFTP client and SFTP-enabled server backed by `russh-sftp` (`crates/eno-api/src/sftp_api.rs`).

```ts
import { connect, createServer, OpenFlags } from "eno:sftp";
```

---

## Constants & Connection

- **`OpenFlags`**: `{ READ, WRITE, APPEND, CREATE, TRUNCATE, EXCLUDE }`
- **`connect(options)`**: `Promise<SftpClient>` (accepts the same host/auth options as [`eno:ssh`](./ssh.md#2-ssh-client-connect)).
- **`createServer(options)`**: creates an `SshServer` with SFTP subsystem enabled (defaults to CWD unless `sftpRoot` / `rootDir` / `sftp` configured).

---

## `SftpClient`

- Property: `hostFingerprint: string | null`
- **Directory & Metadata**:
  - `realpath(path)` / `canonicalize(path)`: `Promise<string>`
  - `readdir(path = ".")` / `readDir(path)` / `list(path)`: `Promise<Array<SftpAttrs & { name, path }>>`
  - `stat(path)` / `lstat(path)`: `Promise<{ size, isFile, isDirectory, isSymlink, permissions, atime, mtime, uid, gid }>`
  - `exists(path)`: `Promise<boolean>`
- **File I/O**:
  - `readFile(path, encOrOpts?: string | { encoding? })`: `Promise<Uint8Array | string>`
  - `readText(path)`: `Promise<string>`
  - `writeFile(path, data)` / `writeText(path, data)` / `appendFile(path, data)`
  - `putFile(localPath, remotePath)` / `fastPut(...)` -> `Promise<number>`
  - `getFile(remotePath, localPath)` / `fastGet(...)` -> `Promise<number>`
- **Tree & Permissions**:
  - `mkdir(path, { recursive? })` / `createDir(...)`, `rmdir(path)` / `removeDir(...)`
  - `unlink(path)` / `rm(path)` / `removeFile(...)`
  - `rename(oldPath, newPath)`, `symlink(target, link)`, `readlink(path)`, `chmod(path, mode = 0o644)`
- **Random-Access Handles**:
  - `open(path, flags?: number | "r"|"r+"|"w"|"w+"|"wx"|"wx+"|"a"|"a+")`: `Promise<SftpFileHandle>`
  - **`SftpFileHandle`**: `read(len = 4096, offset?)`, `write(data, offset?)`, `stat()`, `flush()`, `close()`
- `close()` / `end()`
