# Origin Private File System (`navigator.storage` OPFS)

Eno implements the Web File System Access / OPFS API lazily on `globalThis` (`crates/eno-node/src/opfs.rs`), persisted under `ENO_OPFS_DIR` / `ENO_STORAGE_DIR`.

---

## Classes & Methods

- **`StorageManager` (`navigator.storage`)**:
  - `getDirectory(): Promise<FileSystemDirectoryHandle>`
  - `estimate(): Promise<{ usage, quota, usageDetails: { fileSystem, indexedDB, caches, localStorage } }>`
  - `persisted(): Promise<boolean>`, `persist(): Promise<boolean>`
- **`FileSystemHandle`**: `kind`, `name`, `isSameEntry(other)`, `queryPermission()`, `requestPermission()`
- **`FileSystemDirectoryHandle`**: `getFileHandle(name, { create? })`, `getDirectoryHandle(name, { create? })`, `removeEntry(name, { recursive? })`, `resolve(possibleDescendant)`, `entries()`, `keys()`, `values()`, `[Symbol.asyncIterator]()`
- **`FileSystemFileHandle`**: `getFile()`, `createWritable({ keepExistingData? })`, `createSyncAccessHandle()`
- **`FileSystemWritableFileStream`** (extends `WritableStream`): `write(data)`, `seek(position)`, `truncate(size)`
- **`FileSystemSyncAccessHandle`**: `read(buffer, { at? })`, `write(buffer, { at? })`, `truncate(newSize)`, `getSize()`, `flush()`, `close()`

```ts
const root = await navigator.storage.getDirectory();
const fh = await root.getFileHandle("notes.txt", { create: true });
const w = await fh.createWritable();
await w.write("hello opfs");
await w.close();
console.log(await (await fh.getFile()).text());
```
