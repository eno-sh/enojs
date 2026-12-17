# `eno:fs`

Native synchronous and async filesystem module (`crates/eno-api/src/fs_api.rs`). Errors attach POSIX-style `.code` values (`ENOENT`, `EACCES`, `EEXIST`, `EISDIR`, `ENOTDIR`, `EIO`).

```ts
import * as fs from "eno:fs";
```

---

## Synchronous Methods

| Method | Return Type | Notes |
|---|---|---|
| `readTextSync(path)` | `string` | Reads UTF-8 string. |
| `readBytesSync(path)` | `Uint8Array` | Reads raw bytes. |
| `writeTextSync(path, data)` | `undefined` | Writes UTF-8 string. |
| `writeBytesSync(path, data)` | `undefined` | Accepts `Uint8Array` or `ArrayBuffer`. |
| `appendTextSync(path, data)` | `undefined` | Appends UTF-8 string (creates file if missing). |
| `existsSync(path)` | `boolean` | Checks path existence. |
| `mkdirSync(path, opts?)` | `undefined` | `opts?: { recursive?: boolean }` (`recursive` defaults to `true`). |
| `readDirSync(path)` | `string[]` | Returns sorted entry names. |
| `statSync(path)` | `FsStat` | `{ size, isFile, isDirectory, isSymlink, mtimeMs }`. |
| `removeSync(path, opts?)` | `undefined` | `opts?: { recursive?: boolean }` (`recursive` defaults to `true`). |
| `copySync(src, dst)` | `undefined` | Copies file. |
| `renameSync(from, to)` | `undefined` | Renames/moves file or directory. |
| `realpathSync(path)` | `string` | Canonical resolved path. |

---

## Async Methods

| Method | Return Type |
|---|---|
| `readText(path)` | `Promise<string>` |
| `readBytes(path)` | `Promise<Uint8Array>` |
| `writeText(path, data)` | `Promise<undefined>` |
| `writeBytes(path, data)` | `Promise<undefined>` |
| `exists(path)` | `Promise<boolean>` |
| `mkdir(path, opts?)` | `Promise<undefined>` |
| `readDir(path)` | `Promise<string[]>` |
| `stat(path)` | `Promise<FsStat>` |
| `remove(path, opts?)` | `Promise<undefined>` |
| `rename(from, to)` | `Promise<undefined>` |
| `copy(src, dst)` | `Promise<undefined>` |

```ts
await fs.mkdir("./tmp-dir");
await fs.writeText("./tmp-dir/hello.txt", "world");
console.log(await fs.readDir("./tmp-dir"));
await fs.remove("./tmp-dir");
```
