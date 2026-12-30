# Node Test Runner, Streams, Events & Standard Utilities

All modules below work with or without the `node:` prefix.

---

## 1. `node:test` & `node:assert`

- **`node:test`**: exports `test` plus `test.test`, `test.describe`, `test.suite`, `test.it`, `test.skip`, `test.todo`, `test.only`, `test.before`, `test.after`, `test.beforeEach`, `test.afterEach`, `test.mock` (`fn`, `method`, `reset`, `restoreAll`), `test.assert`. Test context supplies `{ name, assert, diagnostic, skip, todo, plan, after, test }`.
- **`node:assert` & `node:assert/strict`**: `ok`, `equal`, `notEqual`, `strictEqual`, `notStrictEqual`, `deepEqual`, `deepStrictEqual`, `throws`, `doesNotThrow`, `rejects`, `doesNotReject`, `match`, `fail`.

---

## 2. Core Streams, Events, Timers & Utilities

| Module | Exports |
|---|---|
| `node:events` | `EventEmitter` (`on`, `once`, `off`, `emit`, `addListener`, `removeAllListeners`, `listenerCount`, etc.), `once`, `on`. |
| `node:stream` (+ `/promises`, `/web`, `/consumers`) | `Readable`, `Writable`, `Duplex`, `Transform`, `PassThrough`, `pipeline`, `finished`, Web stream adapters, consumers (`text`, `json`, `buffer`, `arrayBuffer`). |
| `node:timers` & `node:timers/promises` | `setTimeout`, `setInterval`, `setImmediate`, `clear*`, promise equivalents. |
| `node:url` | `URL`, `URLSearchParams`, `fileURLToPath`, `pathToFileURL`, `parse`, `format`, `resolve`. |
| `node:querystring` | `parse`, `stringify`, `escape`, `unescape`. |
| `node:util` & `node:util/types` | `promisify`, `callbackify`, `inspect`, `format`, `inherits`, `deprecate`, `stripVTControlCharacters`, `types.*`. |
| `node:readline` (+ `/promises`) & `node:tty` | `createInterface`, `isatty`, `ReadStream`, `WriteStream`. |
| `node:perf_hooks`, `node:diagnostics_channel`, `node:async_hooks` | `performance`, `PerformanceObserver`, `channel`, `AsyncLocalStorage`, `AsyncResource`. |
| `node:module`, `node:console`, `node:sys`, `node:punycode`, `node:constants`, `node:v8`, `node:domain`, `node:inspector`, `node:trace_events`, `node:repl` | `createRequire`, `builtinModules`, `isBuiltin`, compatibility exports. |

Eno's `node:v8` `serialize` and `deserialize` use an Eno-specific structured format, not V8's binary wire format. Files serialized by Eno are not interchangeable with files serialized by Node.js.
