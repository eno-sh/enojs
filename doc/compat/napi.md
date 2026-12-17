# Native `.node` Addons (N-API)

Eno loads native C/C++/Rust `.node` shared library addons via `import`, `require("./addon.node")`, or `process.dlopen(module, filename)` (`crates/eno-node/src/napi.rs`).

---

## Capabilities

- `process.versions.napi` reports `"10"` (`NAPI_CURRENT_VERSION = 9`).
- Resolves `napi_register_module_v1` and `napi_module_register` via `libloading`.
- `NAPI_EXPORT_TABLE` exposes 120+ `napi_*` / `node_api_*` C ABI symbols covering:
  - Module registration & version queries
  - Exception / error creation, fatal error hooks, extended error info
  - JS value creation, type checking, coercion, UTF-8 / Latin1 / UTF-16 & external strings
  - Object properties, array elements, prototypes, `freeze`/`seal`, type tags
  - Functions, classes, constructors, instances
  - Handle scopes & escapable handle scopes
  - References, externals, `wrap` / `unwrap` / `remove_wrap` / `add_finalizer` / `post_finalizer`
  - `ArrayBuffer`, `SharedArrayBuffer`, `Buffer`, `TypedArray`, `DataView`
  - `Promise` & deferreds, `Date`, `BigInt`
  - Environment instance data & cleanup hooks
  - Async callbacks (`async_init`, `make_callback`, `async_work`)
  - Thread-safe functions (`create`, `get_context`, `call`, `acquire`, `release`, `ref`, `unref`)
