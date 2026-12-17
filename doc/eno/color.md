# `eno:color`

ANSI terminal styling and escape stripping utilities (`crates/eno-api/src/runtime_env_proc.rs`), honoring `--color` / `--no-color` and `NO_COLOR` / `FORCE_COLOR`.

```ts
import * as color from "eno:color";
```

---

## Properties & Functions

- **`supportsColor`**: `{ stdout: boolean, stderr: boolean }`
- **Colors**: `red(s)`, `green(s)`, `yellow(s)`, `blue(s)`, `cyan(s)`, `magenta(s)`, `gray(s)`, `white(s)` -> `string`
- **Modifiers**: `dim(s)`, `bold(s)`, `italic(s)`, `underline(s)` -> `string`
- **`strip(text: string): string`**: removes ANSI CSI sequences.

```ts
const banner = color.bold(color.cyan("EnoJS"));
console.log(banner, color.strip(banner));
```
