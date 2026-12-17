# `eno:ffi` (alias `bun:ffi`)

Dynamic C ABI FFI loader (`crates/eno-api/src/ffi_api.rs`, backed by `libloading`).

> **Note:** `eno:ffi` is available in JavaScript (`LibJS`), and is intentionally excluded from standalone `.wasm` execution (`eno-wasm`).

```ts
import { dlopen, FFIType, CString, ptr, read, write, suffix } from "eno:ffi";
// or from "bun:ffi"
```

---

## Constants & Types

- **`suffix`**: Platform shared library suffix (`"so.6"`, `"dylib"`, or `"dll"`).
- **`FFIType`**: `void`, `bool`, `char`/`i8`, `u8`, `i16`, `u16`, `i32`/`int`, `u32`, `i64`/`int64_t`, `u64`/`uint64_t`, `f32`/`float`, `f64`/`double`, `ptr`/`pointer`, `cstring`, `function`, `isize`, `usize` (also accepts numeric codes `0..=16`).

---

## Functions & Classes

| API | Description |
|---|---|
| `dlopen(path, symbols)` | Opens shared library (`null`/empty opens current process; supports `"libc"`/`"libm"`). `symbols`: `Record<string, { args?: FfiType[], returns?: FfiType, variadic?: boolean }>`. Returns `{ symbols, close() }`. |
| `linkSymbols(defs)` | Binds raw function pointers `{ ptr, args?, returns?, variadic? }`. |
| `new JSCallback(fn, { args?, returns? })` | Exposes a JS function as a native C pointer `{ ptr, address: bigint, close() }`. |
| `new CString(ptrOrStr, offset = 0, len?)` | Wraps or allocates a null-terminated C string `{ ptr, byteLength, toString(), free?() }`. |
| `ptr(bufOrAddr, offset = 0)` | Allocates a C copy for `TypedArray`/`ArrayBuffer` or adds `offset` to pointer address. |
| `alloc(size)` / `free(addr)` | C heap allocation and free. |
| `toArrayBuffer(addr, len)` / `toBuffer(addr, len)` | Copies `len` bytes from raw memory into JS buffer. |
| `read` | `{ u8, i8, u16, i16, u32, i32, u64, i64, f32, f64, ptr, cstring }(addr, byteOffset = 0)` (`u64`/`i64` return `bigint`). |
| `write` | `{ u8, i8, u16, i16, u32, i32, u64, i64, f32, f64, ptr, bytes, cstring }(addr, value, byteOffset = 0)`. |
