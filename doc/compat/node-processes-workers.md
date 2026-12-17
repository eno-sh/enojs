# Node Subprocesses, Workers, Cluster, VM & WASI

---

## 1. `node:child_process`

- `spawn`, `exec`, `execFile`, `spawnSync`, `execSync`, `execFileSync`
- `ChildProcess`: `pid`, `stdout`, `stderr`, `stdin`, `stdio` (supports extra fds via Unix `socketpair`), `killed`, `exitCode`, `kill()`, `ref()`, `unref()`, `EventEmitter` events (`exit`, `close`, `error`).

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
