# Node Subprocesses, Workers, Cluster, VM & WASI

---

## 1. `node:child_process`

- `spawn`, `exec`, `execFile`, `spawnSync`, `execSync`, `execFileSync`
- `ChildProcess`: `pid`, `stdout`, `stderr`, `stdin`, `stdio` (supports extra fds via Unix `socketpair`), `killed`, `exitCode`, `kill()`, `ref()`, `unref()`, `EventEmitter` events (`exit`, `close`, `error`).
- **`fork(modulePath[, args][, options])`** is supported on Unix when `execPath` resolves to Eno. Eno starts the child with its own executable; another runtime cannot provide Eno IPC.
- The returned `ChildProcess` exposes `send()`, `connected`, and the `message`/`disconnect` events. In the child, `process.send()`, `process.connected`, and the `message`/`disconnect` events use the paired IPC channel. JSON serialization is the default; `serialization: "advanced"` uses Eno's structured-clone format (not V8's binary format).
- Without custom stdio, fork uses inherited stdio, or pipes when `silent: true`. A custom `stdio` array must contain exactly one `"ipc"` entry at fd 3 or above; the other entries follow the supported `spawn` stdio modes.
- React Native 0.89.1 / Metro 0.88.2 passed a fresh-cache default multi-worker bundle on Instabox. Single-worker dev, production, and incremental bundles also passed. After upgrading from an older Eno build, use `--reset-cache` once to discard its previous Metro cache. An intermittent engine abort was observed in an earlier fresh-cache single-worker run, so broader reliability is not yet established.

---

## 2. `node:worker_threads`

- `isMainThread`, `threadId`, `workerData`, `parentPort`, `SHARE_ENV`, `resourceLimits`
- `Worker` (spawns isolated worker subprocess with Unix socket IPC; `threadId`, `stdout`, `stderr`, `postMessage`, `terminate`, `ref`, `unref`)
- `MessageChannel`, `MessagePort`, `BroadcastChannel`, `receiveMessageOnPort`, `setEnvironmentData`, `getEnvironmentData`, `markAsUntransferable`, `markAsUncloneable`, `moveMessagePortToContext`

---

## 3. `node:cluster`

- `isPrimary`, `isMaster`, `isWorker`, `SCHED_NONE`, `SCHED_RR`, `schedulingPolicy`, `settings`, `workers`, `worker`
- `setupPrimary`, `setupMaster`, `fork`, `disconnect`
- `Worker` IPC via Unix socket (`id`, `exitedAfterDisconnect`, `process`, `send`, `kill`, `disconnect`, `isDead`, `isConnected`).

---

## 4. `node:vm` & `node:wasi`

- **`node:vm`**: `runInThisContext`, `runInNewContext`, `createContext`, `isContext`, `Script`.
- **`node:wasi`**: `WASI` class backed by `eno-wasm`.
