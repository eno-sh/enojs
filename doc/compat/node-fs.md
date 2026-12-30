# Node Filesystem, Path, OS & Process (`node:fs`, `node:path`, `node:os`, `node:process`)

All `node:*` modules are also importable without the `node:` prefix (`"fs"`, `"path"`, `"os"`, `"process"`).

---

## 1. `node:fs` & `node:fs/promises` (`crates/eno-node/src/fs.rs`)

- **Sync**: `readFileSync`, `writeFileSync`, `appendFileSync`, `existsSync`, `mkdirSync`, `readdirSync`, `statSync`, `lstatSync`, `rmSync`, `unlinkSync`, `rmdirSync`, `renameSync`, `copyFileSync`, `realpathSync` (`.native`), `mkdtempSync`, `accessSync`, `chmodSync` (unix), `readlinkSync`, `symlinkSync` (unix), `openSync`, `closeSync`, `readSync`, `linkSync`, `statfsSync`
- **Callback Async**: `readFile`, `writeFile`, `stat`, `lstat`, `readdir`, `unlink`, `mkdir`, `rmdir`, `rm`, `open`, `close`, `fstat`, `exists`, `rename`, `copyFile`, `access`, `mkdtemp`, `appendFile`, `chmod` (unix), `readlink`, `symlink` (unix), `link`, `realpath` (`.native`)
- **Watching & Streams**: `watch`, `watchFile`, `unwatchFile`, `createReadStream`, `createWriteStream`, `Stats`, `ReadStream`, `constants`
- **`node:fs/promises`**: `constants`, `readFile`, `writeFile`, `appendFile`, `mkdir`, `readdir`, `stat`, `lstat`, `rm`, `unlink`, `rmdir`, `rename`, `copyFile`, `realpath`, `readlink`, `mkdtemp`, `access`, `open` (`FileHandle`: `fd`, `readFile`, `read`, `write`, `stat`, `close`)

---

## 2. `node:path`, `node:path/posix`, `node:path/win32`

`join`, `resolve`, `normalize`, `relative`, `dirname`, `basename`, `extname`, `parse`, `format`, `isAbsolute`, `sep`, `delimiter`, `posix`, `win32`.

---

## 3. `node:os`

`platform`, `arch`, `type`, `release`, `version`, `hostname`, `homedir`, `tmpdir`, `cpus`, `totalmem`, `freemem`, `uptime`, `loadavg`, `networkInterfaces`, `userInfo`, `endianness`, `EOL`, `constants`.

---

## 4. `node:process` (and `globalThis.process`)

`argv`, `argv0`, `execPath`, `execArgv`, `env`, `pid`, `ppid`, `platform`, `arch`, `version`, `versions` (`napi: "10"`), `cwd`, `chdir`, `exit`, `nextTick`, `hrtime` (`.bigint`), `uptime`, `memoryUsage`, `cpuUsage`, `stdin`, `stdout`, `stderr`, `on`/`once`/`emit` (`exit`, signals), `dlopen` (`.node` N-API addons).

`process.cpuUsage()` returns `{ user, system }` counters in microseconds. Passing a prior result, such as `process.cpuUsage(previous)`, returns the delta from that sample.
