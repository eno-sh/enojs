# IndexedDB (`globalThis.indexedDB`)

Persistent `indexedDB` implementation (`crates/eno-node/src/indexeddb.rs`), stored under `ENO_IDB_DIR` / `ENO_STORAGE_DIR`.

---

## Globals & Interfaces

- **`IDBFactory` (`globalThis.indexedDB`)**: `open(name, version?)`, `deleteDatabase(name)`, `cmp(first, second)`, `databases()`
- **`IDBDatabase`**: `name`, `version`, `objectStoreNames`, `onversionchange`, `onclose`, `onerror`, `onabort`, `createObjectStore(name, options?)`, `deleteObjectStore(name)`, `transaction(storeNames, mode?)`, `close()`
- **`IDBTransaction`**: `db`, `mode`, `error`, `objectStoreNames`, `oncomplete`, `onabort`, `onerror`, `objectStore(name)`, `commit()`, `abort()`
- **`IDBObjectStore`**: `transaction`, `name`, `keyPath`, `autoIncrement`, `indexNames`, `put(val, key?)`, `add(val, key?)`, `delete(query)`, `clear()`, `get(query)`, `getKey(query)`, `getAll(query?, count?)`, `getAllKeys(query?, count?)`, `count(query?)`, `openCursor(query?, dir?)`, `openKeyCursor(query?, dir?)`, `createIndex(name, keyPath, opts?)`, `deleteIndex(name)`, `index(name)`
- **`IDBIndex`**: `objectStore`, `name`, `keyPath`, `unique`, `multiEntry`, `get`, `getKey`, `getAll`, `getAllKeys`, `count`, `openCursor`, `openKeyCursor`
- **`IDBCursor` / `IDBCursorWithValue`**: `source`, `request`, `direction`, `key`, `primaryKey`, `value`, `advance(count)`, `continue(key?)`, `continuePrimaryKey(key, primaryKey)`, `update(value)`, `delete()`
- **`IDBKeyRange`**: `only(v)`, `lowerBound(v, open?)`, `upperBound(v, open?)`, `bound(l, u, lOpen?, uOpen?)`, `includes(key)`
- **`IDBRequest` / `IDBOpenDBRequest` / `IDBVersionChangeEvent` / `DOMStringList`**
