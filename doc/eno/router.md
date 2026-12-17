# `eno:router` (`FileSystemRouter`)

Next.js-style file-system route matcher (`crates/eno-api/src/router_api.rs`). Also exposed via `eno.FileSystemRouter` and `Bun.FileSystemRouter`.

```ts
import { FileSystemRouter } from "eno:router";
```

---

## Constructor & Options

```ts
const router = new FileSystemRouter({
  style: "nextjs",             // required
  dir: "./pages",              // required
  origin: "https://myapp.dev", // optional
  assetPrefix: "/_static/",    // optional
  fileExtensions: [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs"], // optional default
});
```

Recognizes static routes, `index` files, dynamic `[param]` segments, catch-all `[...rest]`, and optional catch-all `[[...rest]]`.

---

## Properties & Methods

| Member | Type | Description |
|---|---|---|
| `style` | `"nextjs"` | Configured style. |
| `origin` | `string \| null` | Configured origin. |
| `assetPrefix` | `string \| null` | Configured asset prefix. |
| `routes` | `Record<string, string>` | Map of normalized route names to file paths. |
| `reload()` | `this` | Rescans `dir` and rebuilds `routes`. |
| `match(input)` | `RouteMatch \| null` | Matches a path string or `{ url }` (`Request`/`Response`). |

### `RouteMatch` Shape

```ts
{
  filePath: string,
  kind: "exact" | "dynamic" | "catch-all" | "optional-catch-all",
  name: string,
  pathname: string,
  src: string,
  params?: Record<string, string>,
  query?: Record<string, string>,
}
```
