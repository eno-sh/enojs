# Universal Smart `import` / `require` Module Loader

Eno routes non-builtin `import` and `require()` calls by file extension, query suffix, or explicit `with { type: ... }` import attribute (`crates/eno-core/src/loader.rs`).

---

## 1. Extension Classification

| Category | Extensions / Filenames | Result |
|---|---|---|
| **Code & Wasm** | `.js`, `.mjs`, `.cjs`, `.ts`, `.mts`, `.cts`, `.jsx`, `.tsx`, `.wasm` | Standard module execution (ESM exports or CJS `module.exports`). |
| **Native Addons** | `.node` | Loaded via N-API `process.dlopen` ([napi.md](../compat/napi.md)). |
| **Config & Data** | `.xml`, `.json`, `.jsonc`, `.json5`, `.toml`, `.yaml`, `.yml`, `.ini`, `.env`, `.env.*`, `.conf`, `.cfg`, `.properties` | Parsed in Rust into a JS object with `default` + top-level named exports ([config-parsers.md](./config-parsers.md)). |
| **Assets & Binary/Text** | `.svg`, `.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`, `.ico`, `.mp4`, `.webm`, `.mp3`, `.wav`, `.pdf`, `.woff2`, `.txt`, `.md`, `.html`, `.css`, `.sql`, and any unknown extension | Returns a lazy [`EnoFile`](./eno-file.md) object. |

---

## 2. Explicit `with { type: ... }` Overrides

Override extension classification on any import:

| Attribute | Behavior |
|---|---|
| `with { type: "file" }` | Force lazy [`EnoFile`](./eno-file.md) object |
| `with { type: "text" }` | Export UTF-8 string (`export default string`) |
| `with { type: "bytes" }` | Export `Uint8Array` (`export default Uint8Array`) |
| `with { type: "base64" }` | Export Base64 string (`export default string`) |
| `with { type: "xml" \| "json" \| "jsonc" \| "json5" \| "toml" \| "yaml" \| "yml" \| "conf" \| "cfg" \| "ini" \| "env" \| "properties" }` | Parse using that specific config format |
| `with { type: "md" \| "markdown" }` | Render Markdown to HTML string via `pulldown_cmark` |
| `with { type: "sqlite" }` | Open and default-export a `bun:sqlite` `Database` |

```ts
import sshd from "/etc/ssh/sshd_config" with { type: "conf" };
import codeText from "./app.ts" with { type: "text" };
import bytes from "./blob.bin" with { type: "bytes" };
import db from "./local.sqlite" with { type: "sqlite" };
```

---

## 3. Query Suffixes (`?raw` & `?url`)

- `import txt from "./shader.wgsl?raw"` -> exports file contents as UTF-8 `string`.
- `import url from "./logo.svg?url"` -> exports the resolved disk path or `eno-vfs://...` string.

---

## 4. Resolution Rules & Interop

- Resolves `file://` URLs and `eno-vfs://` embedded paths.
- Supports `package.json` `"exports"`, `"#imports"`, `"main"`, and `"type"`.
- Supports `tsconfig.json` `compilerOptions.baseUrl` and `compilerOptions.paths`.
- Automatic TypeScript fallback for `.js` -> `.ts`/`.tsx`/`.jsx`, `.mjs` -> `.mts`, `.cjs` -> `.cts`, `.jsx` -> `.tsx`.
- Full ESM <-> CommonJS interop.

---

## 5. `import.meta` Properties

| Property / Method | Description |
|---|---|
| `import.meta.url` | `file://...` URL (preserving `?query`/`#hash`). |
| `import.meta.dir` / `dirname` | Parent directory string (or `"."`). |
| `import.meta.file` | File name with extension. |
| `import.meta.path` / `filename` | Full file path string. |
| `import.meta.main` | `true` when executed as the entrypoint module. |
| `import.meta.env` | Alias of `process.env`. |
| `import.meta.resolve(spec, parent?)` | Resolves builtin or file specifiers to canonical URLs/specifiers. |
| `import.meta.glob(pattern, opts?)` | Statically expanded Vite-style glob importer supporting string / `string[]` patterns, `{ eager, import, query, base, exhaustive }`, and `Object.keys(import.meta.glob(...))`. |
