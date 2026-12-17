# `eno:vector` (Embedded Vector Database)

Persistent or in-memory vector database backed by `shodh-redb` (`crates/eno-api/src/vector_api.rs`). All collection operations are synchronous.

```ts
import { open, createIndex, cosineSimilarity, l2Normalize } from "eno:vector";
```

---

## 1. Opening a Collection

`open(pathOrOpts?)` / `createIndex(pathOrOpts?)` -> `VectorCollection`:
- Omitted path or `":memory:"` opens an in-memory store.
- Options: `string` path or `{ path?: string, collection?: string ("default") }`.

---

## 2. `VectorCollection`

- Properties: `collectionName: string`, `persistent: boolean`, `path: string | null`
- `collection(name)`: returns scoped `VectorCollection` sharing the same DB
- `upsert(id, vector, metadata?)` / `insert(...)` / `put(...)`
- `upsertBatch(entries: Array<{ id, vector, metadata? }>)`: returns count inserted
- `get(id)`: `{ id, vector, metadata } | null`
- `has(id)`: `boolean`
- `delete(id)`: `boolean`
- `count()`: `number`
- `clear()`: `number`
- `search(queryVector, opts?)` / `nearest(...)`:
  - `opts`: `number` (`k`) or `{ k? | topK? | limit? (10), metric?: "cosine"|"cos"|"euclidean"|"l2"|"euclidean_sq"|"dot"|"dot_product"|"manhattan"|"l1", includeVectors?: false, includeMetadata?: true, filter? }`
  - `filter` supports exact scalars or `{ $eq, $ne, $lt, $lte, $gt, $gte }` operators on metadata fields.
  - Returns `Array<{ id, distance, score, vector?, metadata? }>`.
- `stats()`: `{ persistent, path, totalVectors, collections }`
- `compact()`: `boolean`, `close()`: `undefined`

---

## 3. Vector Math Helpers

`cosineSimilarity(a, b)`, `cosineDistance(a, b)`, `dotProduct(a, b)`, `euclideanDistanceSq(a, b)`, `manhattanDistance(a, b)`, `l2Normalize(v)`, `quantizeBinary(v)` (`Uint8Array`), `hammingDistance(a, b)`.

```ts
const db = open(":memory:");
db.upsert("doc-1", [1, 0, 0], { topic: "net" });
db.upsert("doc-2", [0, 1, 0], { topic: "disk" });
console.log(db.search([0.9, 0.1, 0], { k: 1, filter: { topic: "net" } }));
```
