# Pure-Rust Config, XML & Linux `.conf` Parsers

Config and structured data files are parsed natively in Rust (`crates/eno-core/src/parsers.rs`) when imported via `import` or `require()`.

---

## 1. Supported Formats

| Format | Extensions / `type` | Rust Crate | Details |
|---|---|---|---|
| **XML** | `.xml` | `quick-xml` | Element attributes stored as `@attr`, mixed text as `#text`, repeated sibling elements automatically promoted to arrays. |
| **JSON** | `.json` | `serde_json` | Standard JSON. |
| **JSONC** | `.jsonc` | `jsonc-parser` | Supports `//`, `/* */` comments and trailing commas. |
| **JSON5** | `.json5` | `json5` | Supports unquoted keys, single-quoted strings, comments, and trailing commas. |
| **TOML** | `.toml` | `toml` | Tables, arrays, scalars, and datetimes. |
| **YAML** | `.yaml`, `.yml` | `serde_yaml_ng` | Full YAML mappings, lists, and scalars. |
| **Linux Configs / INI / `.env`** | `.conf`, `.cfg`, `.ini`, `.env`, `.env.*`, `.properties` | Built-in `parse_conf` | `#` and `;` full-line & inline comments (ignoring `#`/`;` inside quotes), `[section]` nested objects, optional `export ` prefix, `key = value`, `key: value`, and whitespace directives (`Port 22`), array promotion for repeated keys, unquoted boolean/int/float coercion while keeping quoted strings intact. |

---

## 2. Automatic Named Exports & XML Single-Root Lifting

Every parsed object is exposed as the `default` export **and** any top-level key that is a valid JavaScript identifier is also exported as a named export (and exposed directly in `require()`).

For **single-root XML files**, Eno also lifts direct child elements of the outer wrapper tag into top-level named exports (excluding `@`-prefixed attributes and `#text`):

```xml
<!-- city.xml -->
<city name="Metro">
  <car>Sedan</car>
  <car>Truck</car>
  <road>Main St</road>
</city>
```

```ts
import city, { car, road } from "./city.xml";
console.log(city.city["@name"]); // "Metro"
console.log(car);                // ["Sedan", "Truck"]
console.log(road);               // "Main St"

const { car: cjsCar } = require("./city.xml");
```

### Linux `.conf` Example

```conf
# /etc/ssh/sshd_config style
Port 22
Port 2222
PermitRootLogin no

[Database]
host = "127.0.0.1"
pool_size: 16
```

```ts
import cfg, { Port, Database } from "./app.conf";
// Port === [22, 2222]
// cfg.PermitRootLogin === false
// Database.pool_size === 16
```
