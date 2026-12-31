# Project Configuration

Eno discovers the nearest `eno.json`, `eno.jsonc`, or `eno.toml` by walking upward from the current working directory. The CLI command `eno config init` creates a starter file; use `eno config init --jsonc` or `eno config init --toml` for the other formats. `eno config show` prints the active configuration, `eno config show --json` prints machine-readable output, and `eno config path` prints the selected file path. `eno config init --force` overwrites the selected output format; without `--force`, any existing Eno config in the current directory prevents initialization.

The JSON starter file is the authoritative example of the currently emitted shape. The same fields are supported in JSONC and TOML.

```json
{
  "$schema": "https://eno.js.org/schemas/eno.schema.json",
  "name": "my-app",
  "version": "0.1.0",
  "entry": "src/index.ts",
  "tasks": {
    "dev": "eno run src/index.ts",
    "start": "eno run src/index.ts",
    "test": "eno test ./tests",
    "build": "eno compile src/index.ts -o dist/app"
  },
  "imports": {
    "@/": "./src/"
  },
  "env": {
    "NODE_ENV": "development"
  },
  "compilerOptions": {
    "jsx": "react-jsx"
  }
}
```

## Fields

| Field | Type | Purpose |
|---|---|---|
| `name`, `version` | string | Project metadata. |
| `entry` | string | Default entry for commands that allow the entry to come from project configuration, including `eno compile` when no entry argument is supplied. |
| `tasks` | object of string to string | Named shell commands used by `eno run <task>`; command strings are executed by Eno's task runner with Eno-aware executable shims. |
| `imports` | object of string to string | Project import aliases. Exact aliases and supported prefix/wildcard forms resolve relative to the config directory; absolute targets and paths escaping the project directory are rejected. |
| `env` | object of string to string | Default environment values. Eno applies a value only when that variable is not already set in the process environment. Invalid keys/values containing NUL, or keys containing `=`, are ignored. |
| `preload` | array of strings | Modules to preload when supported by the consuming runtime path. |
| `compile` | object | Compile defaults: `output`, `target`, `minify`, `embed`, and `features`. CLI options may override defaults where the command supports them. |
| `compilerOptions` | object | Compiler options passed to Eno's TypeScript/JSX compilation path. Consult the compiler's supported options rather than assuming all `tsconfig.json` options are accepted. |

`package.json` remains the npm manifest and dependency/script source for npm workflows. `eno.json` is Eno project/runtime configuration; it does not replace `package.json`, `.npmrc`, or lockfiles.

## Discovery and precedence

Discovery checks the current directory first and then each parent directory. Within a directory, the current implementation checks `eno.json`, then `eno.jsonc`, then `eno.toml`; the first matching file wins. Keep only one config file per project root to avoid ambiguity. Configuration paths are based on the directory containing the discovered file.

For environment values, the real process environment takes precedence over `env` defaults. Do not put secrets in the project config; use the deployment environment or a secret manager.

## Runtime access

JavaScript can inspect the active config through `eno:config`:

```ts
import config from "eno:config";

console.log(config.path);        // absolute path, or null
console.log(config.dir);         // project root, or null
console.log(config.data.tasks);  // configured task map

const fromNestedDirectory = config.find("src/components");
const loaded = config.load("src/components");
```

`find()` returns a path or `null`. `load()` returns an object with `path`, `dir`, and `data`; a missing config produces null paths and empty data. These helpers are synchronous and resolve according to the same discovery rules.

## CLI examples

```sh
eno config init
eno config show
eno config show --json
eno config path
eno run dev
eno compile
```

Run `eno config --help` and `eno config init --help` for options in the installed Eno version. Configuration remains version-sensitive: commands, schema fields, and integration points should be checked against the matching Eno release.
