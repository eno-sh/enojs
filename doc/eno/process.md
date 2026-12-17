# `eno:process`

Process metadata, working directory management, exit, uptime, and async child spawning (`crates/eno-api/src/runtime_env_proc.rs`).

```ts
import * as proc from "eno:process";
```

---

## Properties

| Property | Type | Description |
|---|---|---|
| `argv` | `string[]` | CLI arguments forwarded to script. |
| `execPath` | `string` | Path to running `eno` executable. |
| `pid` | `number` | Current process ID. |
| `ppid` | `number` | Parent process ID (present on Unix `#[cfg(unix)]`). |
| `platform` | `string` | `"darwin"`, `"win32"`, or `std::env::consts::OS`. |
| `arch` | `string` | `"x64"`, `"arm64"`, `"ia32"`, or `std::env::consts::ARCH`. |

---

## Functions

| Function | Signature | Description |
|---|---|---|
| `cwd()` | `() => string` | Current working directory. |
| `chdir(dir)` | `(dir: string) => undefined` | Changes working directory. |
| `exit(code = 0)` | `(code?: number) => never` | Exits immediately with `code`. |
| `uptimeMs()` | `() => number` | Elapsed uptime in milliseconds. |
| `spawn(cmd, args?)` | `(cmd: string, args?: string[]) => Promise<{ code: number, success: boolean, stdout: string, stderr: string }>` | Spawns a child command and collects stdout/stderr/exit status. |

```ts
const out = await proc.spawn("uname", ["-m"]);
console.log(out.code, out.stdout.trim());
```
