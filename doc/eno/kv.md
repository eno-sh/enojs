# `eno:kv`

Persistent Deno KV-compatible hierarchical key-value store with atomic transactions and queue support (`crates/eno-node/src/kv_storage.rs`). Also backs `Deno.openKv()`.

```ts
import { openKv, Kv, KvU64, KvListIterator, AtomicOperation } from "eno:kv";
```

---

## 1. `openKv(path?)` & `Kv`

- `await openKv(path?)` (optional SQLite path; defaults under `ENO_KV_PATH` / data directory)
- `get(key: KvKey)`: `Promise<{ key, value, versionstamp } | null>`
- `getMany(keys: KvKey[])`
- `set(key, value, { expireIn? }): Promise<{ ok: true, versionstamp }>`
- `delete(key): Promise<void>`
- `list(selector: { prefix?, start?, end? }, opts?: { limit?, cursor?, reverse?, batchSize? }): KvListIterator` (`next()`, `[Symbol.asyncIterator]()`)
- `atomic(): AtomicOperation`
- `enqueue(value, { delay?, keysIfUndelivered? }): Promise<{ ok: true }>`
- `listenQueue(handler)`
- `close()`

---

## 2. `AtomicOperation` & `KvU64`

- `AtomicOperation`: `check(...checks)`, `mutate(...mutations)`, `set(key, value, opts?)`, `delete(key)`, `sum(key, value)`, `min(key, value)`, `max(key, value)`, `enqueue(value, opts?)`, `commit()` -> `Promise<{ ok: boolean, versionstamp?: string }>`.
- `new KvU64(bigintValue)`: 64-bit unsigned integer wrapper for `sum`/`min`/`max` atomic mutations (`value`, `valueOf()`, `toString()`, `toJSON()`).

```ts
const kv = await openKv();
await kv.set(["sessions", "s1"], { user: "aman" });
const entry = await kv.get(["sessions", "s1"]);
await kv.atomic().check(entry).sum(["counters", "visits"], 1n).commit();
```
