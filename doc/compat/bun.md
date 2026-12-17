# `Bun` Compatibility (`globalThis.Bun`, `bun`, `bun:sqlite`, `bun:test`)

Lazily installed on `globalThis.Bun` and importable via `"bun"`, `"bun:sqlite"`, `"bun:test"`, and `"bun:ffi"` (`crates/eno-node/src/bun_api.rs`).

---

## 1. `Bun` Namespace (`"bun"` & `globalThis.Bun`)

- **Properties**: `version` (`"1.2.0"`), `revision` (`"eno"`), `env`, `argv`, `main`, `enableANSIColors`
- **File I/O**:
  - `Bun.file(path, opts?)` -> `{ name, type, size, lastModified, exists(), stat(), text(), json(), bytes(), arrayBuffer(), stream(), writer() -> { write, flush, end }, unlink(), delete() }`
  - `Bun.write(dest, input)`
- **HTTP & Routing**:
  - `Bun.serve({ fetch, port?, hostname?, host?, error?, development? })` -> `{ port, hostname, url, development, pendingRequests, stop(), reload(), unref(), ref() }`
  - `new Bun.FileSystemRouter({ style: "nextjs", dir, origin?, assetPrefix?, fileExtensions? })`
- **Process & Shell**:
  - `Bun.spawn(cmd, opts?)`, `Bun.spawnSync(cmd, opts?)`, `Bun.which(bin, opts?)`
  - `Bun.$` tagged template shell (`.cwd()`, `.env()`, `.quiet()`, `.nothrow()`, `.text()`, `.json()`, `.lines()`, `.then()`)
- **Hashing, Passwords & Compression**:
  - `Bun.hash(input, seed?)` (`.wyhash`, `.xxHash64`, `.xxHash32`, `.crc32`, `.adler32`)
  - `Bun.password.{hash, verify, hashSync, verifySync}` (PBKDF2-SHA256)
  - `Bun.CryptoHasher(alg, key?)`, `Bun.SHA1`, `Bun.SHA256`, `Bun.SHA512`, `Bun.MD5`
  - `Bun.gzipSync`, `Bun.gunzipSync`, `Bun.deflateSync`, `Bun.inflateSync`
- **Streams, Timing & Utilities**:
  - `readableStreamToText`, `readableStreamToJSON`, `readableStreamToBytes`, `readableStreamToArrayBuffer`, `readableStreamToBlob`, `readableStreamToArray`
  - `sleep`, `sleepSync`, `nanoseconds`, `escapeHTML`, `stringWidth`, `inspect`, `deepEquals`, `randomUUIDv7`, `pathToFileURL`, `fileURLToPath`, `resolveSync`, `resolve`, `semver.{order, satisfies}`, `Transpiler`

---

## 2. `bun:sqlite`

`Database` extends [`node:sqlite`](./node-sqlite.md)'s `DatabaseSync`:
- `db.query(sql)` — prepares statement (also exposes `.values()`)
- `db.run(sql, ...params)`
- `db.transaction(fn)`

---

## 3. `bun:test`

Exports `{ describe, it, test, expect, beforeAll, afterAll, beforeEach, afterEach, mock, spyOn, jest: { fn, spyOn }, vi: { fn, spyOn } }`.

`expect(val)` supports `.not`, `.resolves`, `.rejects`, `toBe`, `toEqual`, `toStrictEqual`, `toBeTruthy`, `toBeFalsy`, `toBeNull`, `toBeUndefined`, `toBeDefined`, `toBeNaN`, `toBeGreaterThan`, `toBeGreaterThanOrEqual`, `toBeLessThan`, `toBeLessThanOrEqual`, `toBeCloseTo`, `toBeInstanceOf`, `toHaveLength`, `toContain`, `toContainEqual`, `toMatch`, `toHaveProperty`, `toThrow`, `toHaveBeenCalled`, `toHaveBeenCalledTimes`, `toHaveBeenCalledWith`.

---

## 4. `bun:ffi`

Alias of [`eno:ffi`](../eno/ffi.md).
