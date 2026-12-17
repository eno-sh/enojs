# Fetch, HTTP Primitives, Streams, Blob/File & Compression

All Fetch and Stream globals are installed on `globalThis` (`crates/eno-node/src/stream_net_http.rs`), while `CompressionStream` / `DecompressionStream` are installed lazily (`crates/eno-node/src/web_codec.rs`).

---

## 1. Fetch API

- `fetch(input, init?)` -> `Promise<Response>`
- `new Request(input, init?)`
- `new Response(body?, init?)` — also accepts an [`EnoFile`](../guide/eno-file.md) directly (`new Response(file)`), streaming it and auto-populating `Content-Type` from `file.type`.
- `new Headers(init?)`
- `new FormData()`, `new Blob(parts?, opts?)`, `new File(bits, name, opts?)`, `FileList`, `ProgressEvent`, `FileReader`, `FileReaderSync`.

---

## 2. WHATWG Streams & Compression

- `ReadableStream`, `WritableStream`, `TransformStream`
- `new CompressionStream(format)` & `new DecompressionStream(format)`:
  - Supported formats: `"gzip"`, `"deflate"`, `"deflate-raw"`.

```ts
const res = await fetch("https://example.com");
const text = await res.text();
```
