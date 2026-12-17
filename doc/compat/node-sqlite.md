# `node:sqlite`

Synchronous SQLite module (`crates/eno-node/src/sqlite.rs`). Also extended by [`bun:sqlite`](./bun.md#2-bunsqlite).

```ts
import { DatabaseSync, sqliteVersion } from "node:sqlite";

const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
const ins = db.prepare("INSERT INTO items (name) VALUES (?)");
ins.run("eno");
console.log(db.prepare("SELECT * FROM items").all());
db.close();
```

---

## API Surface

- **Exports**: `DatabaseSync`, `StatementSync`, `constants`, `sqliteVersion`
- **`new DatabaseSync(location, { open?, readOnly?, enableForeignKeys?, readBigInts? })`**:
  - Properties: `isOpen`, `isTransaction`
  - Methods: `location()`, `open()`, `close()`, `exec(sql)`, `prepare(sql)`
- **`StatementSync`**:
  - Properties: `sourceSQL`, `expandedSQL`
  - Methods: `run(...params)` -> `{ changes, lastInsertRowid }`, `get(...params)`, `all(...params)`, `iterate(...params)`, `columns()`, `setReadBigInts(bool)`, `setAllowBareNamedParameters(bool)`, `setAllowUnknownNamedParameters(bool)`, `setReturnArrays(bool)`
- **`constants`**: `SQLITE_CHANGESET_OMIT`, `SQLITE_CHANGESET_REPLACE`, `SQLITE_CHANGESET_ABORT`, `SQLITE_CHANGESET_DATA`, `SQLITE_CHANGESET_NOTFOUND`, `SQLITE_CHANGESET_CONFLICT`, `SQLITE_CHANGESET_CONSTRAINT`, `SQLITE_CHANGESET_FOREIGN_KEY`
