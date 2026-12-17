# `eno:env`

Read, write, check, require, and enumerate process environment variables (`crates/eno-api/src/runtime_env_proc.rs`).

```ts
import * as env from "eno:env";
```

---

## Functions

| Function | Signature | Description |
|---|---|---|
| `get(key)` | `(key: string) => string \| undefined` | Reads environment variable `key` (throws `TypeError` if `key` is omitted). |
| `set(key, value)` | `(key: string, value: string) => undefined` | Sets environment variable `key`. |
| `delete(key)` | `(key: string) => undefined` | Removes environment variable `key`. |
| `has(key)` | `(key: string) => boolean` | Checks whether `key` is set. |
| `require(key)` | `(key: string) => string` | Returns value or throws an error with `.code = "ERR_ENO_ENV_MISSING"`. |
| `toObject()` | `() => Record<string, string>` | Returns snapshot object of all environment variables. |

```ts
env.set("PORT", "8080");
const port = env.require("PORT"); // "8080"
```
