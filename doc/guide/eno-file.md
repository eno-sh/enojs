# `EnoFile` Host Object

Importing non-code assets (`.svg`, `.png`, `.mp4`, `.pdf`, `.woff2`, `.txt`, `.html`, `.css`, etc.) or calling `eno.file(path)` / `Eno.file(path)` returns a lazy **`EnoFile`** object (`crates/eno-core/src/eno_file.rs`). Large assets are never eagerly loaded into RAM on `import`.

Works identically whether reading from disk during development or from an embedded [`eno compile`](./compile.md) `EnoVfs` binary.

---

## 1. Synchronous Properties

| Property | Type | Description |
|---|---|---|
| `file.__enoFile` | `boolean` | Always `true`. |
| `file.path` | `string` | Canonical disk path, or `"eno-vfs:///..."` inside compiled binaries. |
| `file.name` | `string` | Filename including extension (e.g. `"logo.svg"`). |
| `file.basename` | `string` | Filename stem without extension (e.g. `"logo"`). |
| `file.ext` | `string` | Leading-dot extension (e.g. `".svg"`) or `""`. |
| `file.type` | `string` | MIME type resolved via `mime_guess` + magic-byte `infer` fallback (defaults to `"application/octet-stream"`). |
| `file.size` | `number` | File or sliced byte length. |
| `file.embedded` | `boolean` | `true` when backed by `EnoVfs`, `false` when on disk. |
| `file.exists` | `boolean` | Whether the file or VFS entry exists. |

---

## 2. Methods

### Async Methods (non-blocking)

| Method | Return Type | Notes |
|---|---|---|
| `base64()` | `Promise<string>` | Base64-encoded contents. |
| `dataUrl()` | `Promise<string>` | `"data:<type>;base64,<base64>"`. |
| `bytes()` | `Promise<Uint8Array>` | Raw bytes. |
| `arrayBuffer()` | `Promise<ArrayBuffer>` | Raw `ArrayBuffer`. |
| `text()` | `Promise<string>` | UTF-8 text. |
| `json()` | `Promise<any>` | Parsed JSON. |
| `hash(alg = "sha256")` | `Promise<string>` | Hex digest (`"sha256"` / `"sha-256"`, `"sha512"` / `"sha-512"`, or `"blake3"`). |
| `stat()` | `Promise<{ size, mtime, ctime, isFile, readonly }>` | Timestamps in ms (`0` and `readonly: true` for embedded entries). |

### Sync & Streaming Methods

| Method | Return Type | Notes |
|---|---|---|
| `base64Sync()` | `string` | Synchronous Base64 read. |
| `bytesSync()` | `Uint8Array` | Synchronous byte read. |
| `textSync()` | `string` | Synchronous UTF-8 read. |
| `slice(start?, end?)` | `EnoFile` | Lazy byte-range slice (supports negative offsets). |
| `stream()` | `ReadableStream<Uint8Array>` | Streams in 64 KiB chunks. |

---

## 3. Examples & `Response` Integration

```ts
import logo from "./assets/logo.svg";
import clip from "./media/intro.mp4";
const manual = eno.file("./README.md");

console.log(logo.type, logo.size, logo.embedded);
const dataUri = await logo.dataUrl();
const sha = await clip.hash("blake3");

// Direct streaming HTTP Response (sets Content-Type from clip.type automatically)
const res = new Response(clip);
```
