# Web Workers, `MessageChannel` & `BroadcastChannel`

Installed lazily on `globalThis` (`crates/eno-node/src/worker_threads.rs` / `lib.rs`):

- `Worker`
- `MessageChannel` (`port1`, `port2`)
- `MessagePort` (`postMessage`, `start`, `close`, `onmessage`, etc.)
- `BroadcastChannel` (`postMessage`, `close`, `onmessage`, etc.)
- `MessageEvent`, `CloseEvent`, `ErrorEvent`
