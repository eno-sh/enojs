# `eno:http`

Native HTTP server and client (`crates/eno-api/src/http_api.rs`).

```ts
import { serve, request } from "eno:http";
```

---

## 1. `serve(portOrOpts, handler?)`

Accepted call shapes:
- `serve(port: number, handler)`
- `serve({ port?: number, hostname?: string }, handler)`
- `serve({ port?: number, hostname?: string, fetch: (req) => ... })`

Defaults: `hostname = "127.0.0.1"`, `port = 0` (OS-assigned ephemeral port).

### Server Request Object (`req`)

| Member | Type | Description |
|---|---|---|
| `method` | `string` | HTTP method (e.g. `"GET"`). |
| `url` | `string` | Full request URL / target. |
| `path` | `string` | Pathname component. |
| `headers` | `Record<string, string>` | Lowercase request headers. |
| `body` | `Uint8Array` | Raw body bytes. |
| `text()` | `string` | Synchronous UTF-8 body helper. |
| `json()` | `any` | Synchronous JSON body helper. |

### Handler Return & Server Object

- Handlers may return a `string`, `{ status?, headers?, body?: string | Uint8Array | ArrayBuffer }`, or a `Promise` resolving to one (defaults `content-type: text/plain; charset=utf-8`).
- Returned **`Server`** object:
  - Properties: `port: number`, `hostname: string`, `url: string`
  - Methods: `close()`, `stop()`, `ref()`, `unref()`

```ts
const srv = serve({ port: 0 }, (req) => ({
  status: 200,
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ path: req.path }),
}));
```

---

## 2. `request(url, init?)`

- `init?: { method?: string ("GET"), headers?: Record<string, string>, body?: Uint8Array | ArrayBuffer | string }`.
- Returns `Promise<ClientResponse>` (throws `ERR_HTTP_REQUEST` on transport failure):
  - `status: number`, `ok: boolean`, `statusText: string`, `headers: Record<string, string>`
  - `text(): Promise<string>`, `json(): Promise<any>`, `bytes(): Promise<Uint8Array>`

```ts
const res = await request(srv.url + "/hello");
console.log(res.status, await res.json());
srv.close();
```
