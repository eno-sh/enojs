# `console` (`eno-console` & `node:console`)

Eno installs a devtools-styled `globalThis.console` backed by Rust + Ratatui (`crates/eno-console/src/lib.rs`). Respects `--color`, `--no-color`, `NO_COLOR`, and `FORCE_COLOR`.

---

## 1. Format Specifiers

Supported in `log`, `info`, `debug`, `warn`, `error`, `assert`, `timeLog`, `group`, `groupCollapsed`, and `trace`:
- `%%` (literal `%`)
- `%c` (inline CSS styling: `color`, `background`, `font-weight`, `font-style`, `text-decoration`, `opacity`)
- `%s` (string), `%d` / `%i` (integer), `%f` (float)
- `%o` / `%O` (object inspection), `%j` (JSON)

---

## 2. Standard Methods

| Method | Stream | Description |
|---|---|---|
| `log(...args)` / `info(...args)` / `debug(...args)` | stdout | Formatted inspection output. |
| `warn(...args)` / `error(...args)` | stderr | Formatted warning/error output. |
| `exit(code = 0)` | — | Requests runtime shutdown with the given process exit code. |
| `dir(obj, opts?: { depth?: number \| null })` | stdout | Inspects object (`depth: null` for unlimited; default `4`; `show_hidden: true`). |
| `assert(cond, ...args)` | stderr | Prints `"Assertion failed"` when `cond` is falsy. |
| `time(label = "default")` | — | Starts named timer. |
| `timeLog(label = "default", ...args)` | stdout | Prints elapsed time without stopping timer. |
| `timeEnd(label = "default")` | stdout | Prints elapsed time and removes timer. |
| `count(label = "default")` / `countReset(label = "default")` | stdout | Named invocation counters. |
| `group(...args)` / `groupCollapsed(...args)` / `groupEnd()` | stdout | Indented logging blocks with `│ ` rails. |
| `trace(...args)` | stderr | Prints stack trace. |
| `clear()` | stdout | Clears terminal when TTY. |

---

## 3. TUI Extensions (`table`, `box`, `panel`)

| Method | Signature | Description |
|---|---|---|
| `console.table(data, columns?)` | `(data: any, columns?: string[])` | Renders a Unicode Ratatui table. |
| `console.box(content, titleOrOpts?)` | `(content, title \| opts?)` | Renders a rounded box (`opts`: `{ title?, color?, borderColor?, border?, align?, width?, padding? }`). |
| `console.panel(titleOrContent, contentOrOpts?, opts?)` | `(title, content, opts?)` | Renders a titled Ratatui panel. |

```ts
console.log("%cOK", "color: green; font-weight: bold", "Server ready");
console.table([{ name: "api", port: 3000 }, { name: "worker", port: 3001 }]);
console.panel("Build", "All checks passed", { borderColor: "green" });

if (!healthy) console.exit(1); // Exit with failure.
// Use console.exit(0) to exit successfully.
```
