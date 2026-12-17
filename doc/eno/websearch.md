# `eno:websearch`

Full-text BM25 search index, web crawler, page extractor, and live web search backed by `tantivy` (`crates/eno-api/src/websearch_api.rs`).

```ts
import { createIndex, fetchPage, search } from "eno:websearch";
```

---

## 1. Local Full-Text Index (`createIndex`)

`createIndex(pathOrOpts?: string | { path?: string })` -> `SearchIndex` (RAM index when path omitted):
- `addDocument({ url?, title?, description?, body?, fetchedAt? })`
- `addDocuments(docs: Doc[]): number`
- `deleteByUrl(url: string)`
- `commit()` / `close()`
- `docCount(): number`
- `search(query, { limit = 10, includeBody = false }): SearchResponse`
- `crawl(seeds, { maxDepth = 1, maxPages = 20, sameDomain = true, userAgent? })`: crawls links and indexes pages

---

## 2. Fetching & Searching

- `fetchPage(url, { userAgent? })`: `Promise<{ url, status, contentType, title, description, text, links }>`
- `search(query, opts?)`: `Promise<{ query, total, elapsedMs, hits }>`
  - Provide `documents: Doc[]` (search locally), `urls: string[]` (fetch & search), or neither to query live web search (DuckDuckGo HTML or custom `opts.endpoint`).
  - Each hit: `{ score, url, domain, title, description, snippet, snippetHtml, fetchedAt, body? }`.
