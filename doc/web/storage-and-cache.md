# Web Storage & Cache API (`localStorage`, `sessionStorage`, `caches`)

Installed lazily on `globalThis` (`crates/eno-node/src/kv_storage.rs`):
- `localStorage`: SQLite-backed persistent storage (partitioned by `ENO_ORIGIN`, path configurable via `ENO_LOCALSTORAGE_PATH`).
- `sessionStorage`: In-memory per-process `Map`-backed storage.
- Both support Proxy property access (`localStorage.theme = "dark"`) as well as standard `Storage` methods: `length`, `key(index)`, `getItem(key)`, `setItem(key, value)`, `removeItem(key)`, `clear()`.

---

## `caches` (`CacheStorage` & `Cache`)

- **`CacheStorage` (`globalThis.caches`)**: `open(cacheName)`, `has(cacheName)`, `delete(cacheName)`, `keys()`, `match(request, options?)`.
- **`Cache`**: `put(request, response)`, `matchAll(request?, options?)`, `match(request, options?)`, `add(request)`, `addAll(requests)`, `delete(request, options?)`, `keys(request?, options?)`.
