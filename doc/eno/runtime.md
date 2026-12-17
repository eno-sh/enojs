# `eno:runtime`

Inspect runtime version, engine, compiled Cargo feature flags, subsystem metadata, garbage collection, uptime, and memory usage (`crates/eno-api/src/runtime_env_proc.rs`).

```ts
import * as runtime from "eno:runtime";
```

---

## Properties

| Property | Type | Value |
|---|---|---|
| `version` | `string` | `CARGO_PKG_VERSION`. |
| `phase` | `number` | Current phase (`1`). |
| `engine` | `string` | `"LibJS"`. |
| `os` | `string` | `std::env::consts::OS`. |
| `arch` | `string` | `std::env::consts::ARCH`. |
| `features` | `string[]` | Active compile-enabled feature flags. |

---

## Functions

| Function | Signature | Description |
|---|---|---|
| `subsystems()` | `() => SubsystemMetadata[]` | Metadata objects for registered subsystems. |
| `hasSubsystem(spec)` | `(spec: string) => boolean` | Returns `true` if the module specifier or subsystem name is compiled and active. |
| `builtins()` | `() => string[]` | Lists every registered built-in module specifier. |
| `gc()` | `() => undefined` | Triggers LibGC garbage collection. |
| `uptimeMs()` | `() => number` | Elapsed runtime uptime in milliseconds. |
| `memoryUsage()` | `() => { rss: number }` | Process resident set size in bytes (Linux `/proc/self/statm`). |

```ts
console.log(runtime.engine, runtime.os, runtime.arch);
console.log("Has AI:", runtime.hasSubsystem("eno:ai"));
console.log("RSS bytes:", runtime.memoryUsage().rss);
```
