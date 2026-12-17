# `eno:sqlx`

Async SQL client supporting SQLite, PostgreSQL, and MySQL via `sqlx::Any` (`crates/eno-api/src/sqlx_api.rs`).

```ts
import { connect, createPool, open } from "eno:sqlx";
```

---

## 1. Connecting

`connect(urlOrOpts)` / `createPool(urlOrOpts)` / `open(urlOrOpts)` -> `Promise<SqlxPool>`:
- Accepts a DSN string (`"sqlite::memory:"`, `"postgres://..."`, `"mysql://..."`) or `{ url, maxConnections = 10, minConnections = 0, acquireTimeoutMs = 30000 }`.
- In-memory DSNs automatically lock pool size to `1` connection.

---

## 2. `SqlxPool` & `SqlxTransaction`

### `SqlxPool`
- Property: `driver: "sqlite" | "postgres" | "mysql" | "unknown"`
- `execute(sql, params?)`: `Promise<{ rowsAffected: number, lastInsertId: number | null }>`
- `query(sql, params?)` / `fetchAll(sql, params?)`: `Promise<Record<string, any>[]>`
- `fetchOne(sql, params?)`: `Promise<Record<string, any>>` (rejects if 0 rows)
- `fetchOptional(sql, params?)` / `queryOne(sql, params?)`: `Promise<Record<string, any> | null>`
- `fetchScalar(sql, params?)`: `Promise<any>` (first column of first row, or `null`)
- `begin()`: `Promise<SqlxTransaction>`
- `transaction(async (tx) => result)`: automatically commits or rolls back on throw
- `stats()`: `{ size, numIdle, isClosed }`
- `close()`: `Promise<void>`

### `SqlxTransaction`
Supports `execute`, `query`, `fetchAll`, `fetchOne`, `fetchOptional`, `queryOne`, `fetchScalar`, plus `commit()` and `rollback()`.

```ts
const db = await connect("sqlite::memory:");
await db.execute("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT)");
await db.transaction(async (tx) => {
  await tx.execute("INSERT INTO notes (body) VALUES (?)", ["hello sqlx"]);
});
const rows = await db.query("SELECT * FROM notes");
await db.close();
```
