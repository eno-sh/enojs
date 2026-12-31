# Eno Node.js API Compatibility

This document tracks Eno's compatibility with Node.js built-in modules and APIs.

## Compatibility Status

✅ Full support | ⚠️ Partial support | ❌ Not implemented | 🚧 In progress

## Core Modules

### File System (`fs` / `fs/promises`)

| API | Status | Notes |
|-----|--------|-------|
| `fs.readFile()` / `readFileSync()` | ✅ | Full support |
| `fs.writeFile()` / `writeFileSync()` | ✅ | Full support |
| `fs.appendFile()` / `appendFileSync()` | ✅ | Full support |
| `fs.mkdir()` / `mkdirSync()` | ✅ | Supports recursive |
| `fs.readdir()` / `readdirSync()` | ✅ | Supports withFileTypes |
| `fs.stat()` / `statSync()` | ✅ | Full support |
| `fs.lstat()` / `lstatSync()` | ✅ | Full support |
| `fs.unlink()` / `unlinkSync()` | ✅ | Full support |
| `fs.rm()` / `rmSync()` | ✅ | Supports recursive |
| `fs.rename()` / `renameSync()` | ✅ | Full support |
| `fs.copyFile()` / `copyFileSync()` | ⚠️ | Basic support, no mode flags |
| `fs.open()` / `openSync()` | ✅ | Full support |
| `fs.close()` / `closeSync()` | ✅ | Full support |
| `fs.read()` / `readSync()` | ✅ | Full support |
| `fs.write()` / `writeSync()` | ✅ | Full support |
| `fs.watch()` | ✅ | File watching |
| `fs.createReadStream()` | ✅ | Streaming reads |
| `fs.createWriteStream()` | ✅ | Streaming writes |
| `fs.mkdtemp()` / `mkdtempSync()` | ❌ | Not yet implemented |
| `fs.realpath()` / `realpathSync()` | ⚠️ | Basic support |
| `fs.access()` / `accessSync()` | ✅ | Full support |

### Path (`path`)

| API | Status | Notes |
|-----|--------|-------|
| `path.join()` | ✅ | Full support |
| `path.resolve()` | ✅ | Full support |
| `path.dirname()` | ✅ | Full support |
| `path.basename()` | ✅ | Full support |
| `path.extname()` | ✅ | Full support |
| `path.parse()` | ✅ | Full support |
| `path.format()` | ✅ | Full support |
| `path.normalize()` | ✅ | Full support |
| `path.isAbsolute()` | ✅ | Full support |
| `path.relative()` | ✅ | Full support |
| `path.sep` / `path.delimiter` | ✅ | Platform-specific |

### Process (`process`)

| API | Status | Notes |
|-----|--------|-------|
| `process.argv` | ✅ | Full support |
| `process.env` | ✅ | Full support |
| `process.cwd()` | ✅ | Full support |
| `process.chdir()` | ✅ | Full support |
| `process.exit()` | ✅ | Full support |
| `process.stdin` / `stdout` / `stderr` | ✅ | Full streams |
| `process.platform` | ✅ | Returns correct OS |
| `process.arch` | ✅ | Returns correct arch |
| `process.version` | ✅ | Returns eno version |
| `process.versions` | ✅ | Includes node, v8, etc. |
| `process.pid` | ✅ | Returns process ID |
| `process.uptime()` | ✅ | Full support |
| `process.hrtime()` | ✅ | High-resolution time |
| `process.nextTick()` | ✅ | Full support |
| `process.on('exit')` | ✅ | Event support |

### HTTP/HTTPS (`http` / `https`)

| API | Status | Notes |
|-----|--------|-------|
| `http.createServer()` | ✅ | Full support |
| `http.request()` | ✅ | Full support |
| `http.get()` | ✅ | Full support |
| `https.request()` | ✅ | Full TLS support |
| `https.get()` | ✅ | Full support |
| `http.Agent` | ⚠️ | Basic pooling |
| `https.Agent` | ⚠️ | Basic pooling |
| `http2` module | ❌ | Not yet implemented |

### Streams (`stream`)

| API | Status | Notes |
|-----|--------|-------|
| `stream.Readable` | ✅ | Full support |
| `stream.Writable` | ✅ | Full support |
| `stream.Duplex` | ✅ | Full support |
| `stream.Transform` | ✅ | Full support |
| `stream.pipeline()` | ⚠️ | Basic support |
| `stream.finished()` | ⚠️ | Basic support |
| `stream.Readable.from()` | ✅ | Full support |

### Child Process (`child_process`)

| API | Status | Notes |
|-----|--------|-------|
| `spawn()` / `spawnSync()` | ✅ | Full support |
| `exec()` / `execSync()` | ✅ | Full support |
| `execFile()` / `execFileSync()` | ✅ | Full support |
| `fork()` | ❌ | Not yet implemented |

### Crypto (`crypto`)

| API | Status | Notes |
|-----|--------|-------|
| `crypto.createHash()` | ✅ | MD5, SHA1, SHA256, SHA512 |
| `crypto.createHmac()` | ✅ | Full support |
| `crypto.randomBytes()` | ✅ | Full support |
| `crypto.randomUUID()` | ✅ | Full support |
| `crypto.pbkdf2()` | ✅ | Full support |
| `crypto.scrypt()` | ❌ | Not yet implemented |
| `crypto.createCipheriv()` | ✅ | AES support |
| `crypto.createDecipheriv()` | ✅ | AES support |
| `crypto.sign()` / `verify()` | ❌ | Not yet implemented |
| `crypto.generateKeyPair()` | ❌ | Not yet implemented |

### Buffer (`buffer`)

| API | Status | Notes |
|-----|--------|-------|
| `Buffer.from()` | ✅ | Full support |
| `Buffer.alloc()` | ✅ | Full support |
| `Buffer.allocUnsafe()` | ✅ | Full support |
| `Buffer.concat()` | ✅ | Full support |
| `Buffer.isBuffer()` | ✅ | Full support |
| All Buffer methods | ✅ | Full compatibility |

### Events (`events`)

| API | Status | Notes |
|-----|--------|-------|
| `EventEmitter` | ✅ | Full support |
| `on()` / `once()` / `off()` | ✅ | Full support |
| `emit()` | ✅ | Full support |
| `events.once()` (promise) | ✅ | Full support |

### URL (`url`)

| API | Status | Notes |
|-----|--------|-------|
| `new URL()` | ✅ | WHATWG URL API |
| `url.parse()` (legacy) | ✅ | Full support |
| `url.format()` | ✅ | Full support |
| `URLSearchParams` | ✅ | Full support |

### Utilities (`util`)

| API | Status | Notes |
|-----|--------|-------|
| `util.promisify()` | ✅ | Full support |
| `util.inspect()` | ✅ | Full support |
| `util.format()` | ✅ | Full support |
| `util.types.*` | ✅ | Type checking |
| `util.TextEncoder` | ✅ | Full support |
| `util.TextDecoder` | ✅ | Full support |

### Worker Threads (`worker_threads`)

| API | Status | Notes |
|-----|--------|-------|
| `Worker` | ❌ | Not yet implemented |
| `MessageChannel` | ❌ | Not yet implemented |
| `SharedArrayBuffer` | ❌ | Not yet implemented |

### Async Hooks (`async_hooks`)

| API | Status | Notes |
|-----|--------|-------|
| `createHook()` | ❌ | Not yet implemented |
| `AsyncLocalStorage` | ❌ | Critical for frameworks |

## Framework Compatibility

### Tested and Working

| Framework | Version | Status | Notes |
|-----------|---------|--------|-------|
| **Express** | 4.18+ | ✅ | Full compatibility |
| **Vite** | 5.0+ | 🚧 | Testing in progress |
| **Astro** | 4.0+ | ⚠️ | Works with fs.writeSync fix |
| **Hono** | 3.11+ | ✅ | Full compatibility |

### In Progress

| Framework | Version | Blockers |
|-----------|---------|----------|
| **Next.js** | 14.0+ | AsyncLocalStorage needed |
| **Remix** | 2.0+ | Testing in progress |
| **SvelteKit** | 2.0+ | Testing in progress |
| **Nuxt** | 3.0+ | Testing in progress |

### Known Issues

1. **Astro Compiler**: Required `fs.writeSync()` - **FIXED** ✅
2. **Next.js**: Needs `AsyncLocalStorage` for request context
3. **Worker Threads**: Not supported yet

## Migration from Node.js

### Fully Compatible

Eno aims for 100% Node.js compatibility for standard APIs. Most Node.js applications should work without changes.

### Differences

1. **Performance**: Eno uses Ladybird LibJS instead of V8
2. **Worker Threads**: Not yet implemented
3. **Native Addons**: `.node` files not supported (pure JS/TS only)
4. **Some crypto APIs**: Missing key generation/signing

### Recommended Approach

```bash
# Test your app
eno your-app.js

# If errors occur, check this compatibility matrix
# Most issues are missing APIs that can be polyfilled
```

## Reporting Issues

If you encounter compatibility issues:

1. Check this document first
2. Open an issue at https://github.com/eno-sh/enojs/issues
3. Include:
   - Eno version (`eno --version`)
   - Minimal reproduction
   - Expected vs actual behavior

## Roadmap

### High Priority
- [ ] `AsyncLocalStorage` (async_hooks)
- [ ] `worker_threads.Worker`
- [ ] `crypto.scrypt()`
- [ ] `http2` module

### Medium Priority
- [ ] `child_process.fork()`
- [ ] Advanced crypto (key generation, signing)
- [ ] Full `http.Agent` / `https.Agent`

### Low Priority
- [ ] Native addon support
- [ ] Experimental APIs
