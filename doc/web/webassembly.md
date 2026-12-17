# `WebAssembly` Global API

Standard WebAssembly JS API backed by Ladybird `LibWasm` (`crates/eno-node/src/wasm.rs`), lazily installed on `globalThis.WebAssembly`. Also see [Standalone `.wasm` & WASI](../wasm/runtime-and-wasi.md).

---

## Constructors, Errors & Functions

- **Errors**: `WebAssembly.CompileError`, `WebAssembly.LinkError`, `WebAssembly.RuntimeError`
- **`WebAssembly.Module(bytes)`**: `.exports(mod)`, `.imports(mod)`, `.customSections(mod, name)`
- **`WebAssembly.Instance(module, importObject?)`**: `.exports`
- **`WebAssembly.Memory(desc)`**, **`WebAssembly.Table(desc)`**, **`WebAssembly.Global(desc, value?)`**
- **Helpers**:
  - `WebAssembly.validate(bytes)`
  - `WebAssembly.compile(bytes)` / `WebAssembly.compileStreaming(source)`
  - `WebAssembly.instantiate(bytesOrModule, importObject?)` / `WebAssembly.instantiateStreaming(source, importObject?)`
