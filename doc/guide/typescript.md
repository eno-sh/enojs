# TypeScript & JSX Support (`eno-ext`)

Eno transpiles TypeScript and JSX modules transparently at load time using `deno_ast` (SWC-based) in `crates/eno-ext/src/ts.rs`.

---

## 1. Supported Extensions

| Extension | Handling |
|---|---|
| `.ts`, `.mts`, `.cts` | TypeScript syntax stripped to JavaScript (`is_typescript_path`). |
| `.tsx` | TypeScript stripped + JSX transformed (`is_typescript_path` + `is_jsx_path`). |
| `.jsx` | JSX transformed (`is_jsx_path`). |

> **Note:** Eno strips TypeScript type annotations at runtime and does not run a full `tsc` type-checker.

---

## 2. Config Discovery (`tsconfig.json` / `deno.json` / `deno.jsonc`)

When loading a TS/JSX file, `load_nearest_ts_compiler_config` walks ancestor directories for `deno.json`, `deno.jsonc`, or `tsconfig.json` and applies:

| Option | Effect |
|---|---|
| `compilerOptions.experimentalDecorators` | Enables experimental decorator transforms. |
| `compilerOptions.emitDecoratorMetadata` | Emits decorator design-time metadata. |
| `compilerOptions.verbatimModuleSyntax` | Preserves explicit type/value import semantics (`StripMode::Strip` vs `StripMode::Transform`). |
| `compilerOptions.jsx` | `"react-jsx"`, `"react-jsxdev"`, `"precompile"`, `"preserve"`, or classic (`React.createElement`). |
| `compilerOptions.jsxImportSource` | Custom automatic JSX runtime package (e.g. `"react"`, `"preact"`, `"hono/jsx"`). |
| `compilerOptions.jsxFactory` | Classic JSX factory expression. |
| `compilerOptions.jsxFragmentFactory` | Classic JSX fragment expression. |
| `compilerOptions.baseUrl` & `compilerOptions.paths` | Path alias resolution during ESM/CJS module lookup. |

---

## 3. Inline JSX Pragmas & Fallback Runtime

- Supported docblock pragmas: `@jsxImportSource`, `@jsx`, `@jsxFrag`.
- Automatically detects existing `React` bindings when needed, and injects Eno's lightweight `__eno_h` / `__eno_frag` fallback JSX helpers if no runtime factory is explicitly configured.
