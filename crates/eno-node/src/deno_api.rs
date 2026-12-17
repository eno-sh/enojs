//! Deno runtime compatibility layer (`globalThis.Deno`).
//!
//! Built on top of existing `eno-node` subsystems and the shared HTTP/builtin helpers
//! in `bun_api` to minimize duplicated OS/I/O logic.

use crate::bun_api::{native_require_builtin, shared_web_serve_helper_src};
use eno_js::{JsValue, JsVm};

fn deno_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => other,
    }
}

fn deno_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "windows",
        "linux" => "linux",
        other => other,
    }
}

fn deno_target() -> String {
    match std::env::consts::OS {
        "linux" => format!("{}-unknown-linux-gnu", deno_arch()),
        "macos" => format!("{}-apple-darwin", deno_arch()),
        "windows" => format!("{}-pc-windows-msvc", deno_arch()),
        other => format!("{}-{other}", deno_arch()),
    }
}

/// Installs `globalThis.Deno` (once per VM) and returns the `Deno` namespace object.
pub fn install_deno_global(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(existing) = vm.get(g, "Deno") {
        if existing.is_object_like() {
            return Ok(existing);
        }
    }

    let native = vm.create_object();
    vm.set(native, "requireBuiltin", native_require_builtin(vm)?)?;
    vm.set_str(native, "arch", deno_arch())?;
    vm.set_str(native, "os", deno_os())?;
    vm.set_str(native, "target", &deno_target())?;

    vm.set_method(native, "uid", 0, |vm, _, _| {
        #[cfg(unix)]
        {
            Ok(vm.number(f64::from(unsafe { libc::getuid() })))
        }
        #[cfg(not(unix))]
        {
            Ok(vm.null())
        }
    })?;
    vm.set_method(native, "gid", 0, |vm, _, _| {
        #[cfg(unix)]
        {
            Ok(vm.number(f64::from(unsafe { libc::getgid() })))
        }
        #[cfg(not(unix))]
        {
            Ok(vm.null())
        }
    })?;

    let helper_src = shared_web_serve_helper_src();
    let deno_factory_src = format!(
        r#"
(function (native) {{
  {helper_src}
  const cache = Object.create(null);
  function mod(name) {{
    if (!cache[name]) cache[name] = native.requireBuiltin(name);
    return cache[name];
  }}

  const errors = {{}};
  for (const name of [
    "NotFound",
    "PermissionDenied",
    "ConnectionRefused",
    "ConnectionReset",
    "ConnectionAborted",
    "NotConnected",
    "AddrInUse",
    "AddrNotAvailable",
    "BrokenPipe",
    "AlreadyExists",
    "InvalidData",
    "TimedOut",
    "Interrupted",
    "WouldBlock",
    "UnexpectedEof",
    "BadResource",
    "Http",
    "Busy",
    "NotSupported",
    "FilesystemLoop",
    "NotCapable",
  ]) {{
    const cls = class extends Error {{
      constructor(message, opts) {{
        super(message, opts);
        this.name = name;
      }}
    }};
    Object.defineProperty(cls, "name", {{ value: name }});
    errors[name] = cls;
  }}

  function mapDenoError(err) {{
    if (!err || typeof err !== "object") return err;
    const msg = err.message || String(err);
    const c = err.code;
    if (c === "ENOENT") return new errors.NotFound(msg);
    if (c === "EEXIST") return new errors.AlreadyExists(msg);
    if (c === "EACCES" || c === "EPERM") return new errors.PermissionDenied(msg);
    if (c === "ECONNREFUSED") return new errors.ConnectionRefused(msg);
    if (c === "ECONNRESET") return new errors.ConnectionReset(msg);
    if (c === "EADDRINUSE") return new errors.AddrInUse(msg);
    if (c === "ETIMEDOUT") return new errors.TimedOut(msg);
    if (c === "EPIPE") return new errors.BrokenPipe(msg);
    return err;
  }}

  function wrapFsSync(fn) {{
    try {{ return fn(); }} catch (e) {{ throw mapDenoError(e); }}
  }}

  async function wrapFsAsync(fn) {{
    try {{ return await fn(); }} catch (e) {{ throw mapDenoError(e); }}
  }}

  function toPath(p) {{
    if (p instanceof URL) return mod("node:url").fileURLToPath(p);
    if (typeof p === "string" && p.startsWith("file://")) return mod("node:url").fileURLToPath(p);
    return String(p);
  }}

  function toFileInfo(st) {{
    return {{
      isFile: Boolean(st.isFile?.()),
      isDirectory: Boolean(st.isDirectory?.()),
      isSymlink: Boolean(st.isSymbolicLink?.()),
      size: Number(st.size || 0),
      mtime: st.mtime || null,
      atime: st.atime || null,
      birthtime: st.birthtime || null,
      ctime: st.ctime || null,
      dev: Number(st.dev || 0),
      ino: st.ino ?? null,
      mode: st.mode ?? null,
      nlink: st.nlink ?? null,
      uid: st.uid ?? null,
      gid: st.gid ?? null,
      rdev: st.rdev ?? null,
      blksize: st.blksize ?? null,
      blocks: st.blocks ?? null,
      isBlockDevice: st.isBlockDevice?.() ?? null,
      isCharDevice: st.isCharacterDevice?.() ?? null,
      isFifo: st.isFIFO?.() ?? null,
      isSocket: st.isSocket?.() ?? null,
    }};
  }}

  function toUint8(data) {{
    if (data instanceof Uint8Array) return data;
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    return Buffer.from(String(data ?? ""));
  }}

  function writeOpts(opts) {{
    const o = opts || {{}};
    return {{
      flag: o.append ? "a" : o.createNew ? "wx" : "w",
      mode: o.mode,
    }};
  }}

  function makeTempName(opts, defaultPrefix) {{
    const os = mod("node:os");
    const path = mod("node:path");
    const dir = (opts && opts.dir) || os.tmpdir();
    const prefix = (opts && opts.prefix) || defaultPrefix;
    const suffix = (opts && opts.suffix) || "";
    const rnd = Math.random().toString(36).slice(2, 10) + Date.now().toString(36);
    return path.join(dir, `${{prefix}}${{rnd}}${{suffix}}`);
  }}

  const grantedPerm = {{ state: "granted", partial: false, onchange: null }};
  const SeekMode = {{ Start: 0, Current: 1, End: 2 }};

  class FsFile {{
    constructor(filePath, fd) {{
      this._path = filePath;
      this.rid = fd;
      this._offset = 0;
      this._closed = false;
    }}
    readSync(buf) {{
      const n = wrapFsSync(() => mod("node:fs").readSync(this.rid, buf, 0, buf.byteLength, this._offset));
      this._offset += n;
      return n === 0 ? null : n;
    }}
    async read(buf) {{ return this.readSync(buf); }}
    writeSync(buf) {{
      const u8 = toUint8(buf);
      const n = wrapFsSync(() => mod("node:fs").writeSync(this.rid, u8, 0, u8.byteLength, this._offset));
      this._offset += n;
      return n;
    }}
    async write(buf) {{ return this.writeSync(buf); }}
    seekSync(offset, whence) {{
      const st = this.statSync();
      let next = Number(offset);
      if (whence === SeekMode.Current) next = this._offset + next;
      else if (whence === SeekMode.End) next = st.size + next;
      this._offset = Math.max(0, next);
      return this._offset;
    }}
    async seek(offset, whence) {{ return this.seekSync(offset, whence); }}
    statSync() {{ return wrapFsSync(() => toFileInfo(mod("node:fs").fstatSync(this.rid))); }}
    async stat() {{ return this.statSync(); }}
    truncateSync(len = 0) {{ wrapFsSync(() => mod("node:fs").ftruncateSync(this.rid, len)); }}
    async truncate(len = 0) {{ this.truncateSync(len); }}
    close() {{
      if (!this._closed) {{
        this._closed = true;
        try {{ mod("node:fs").closeSync(this.rid); }} catch {{}}
      }}
    }}
    get readable() {{
      const self = this;
      return new ReadableStream({{
        pull(controller) {{
          const chunk = new Uint8Array(16384);
          const n = self.readSync(chunk);
          if (n === null) {{
            self.close();
            controller.close();
          }} else {{
            controller.enqueue(chunk.subarray(0, n));
          }}
        }},
      }});
    }}
    get writable() {{
      const self = this;
      return new WritableStream({{
        write(chunk) {{ self.writeSync(toUint8(chunk)); }},
        close() {{ self.close(); }},
      }});
    }}
    [Symbol.dispose]() {{ this.close(); }}
  }}

  class Command {{
    constructor(cmd, options = {{}}) {{
      this.cmd = toPath(cmd);
      this.options = options || {{}};
    }}
    _args() {{ return Array.isArray(this.options.args) ? this.options.args.map(String) : []; }}
    _env() {{
      if (this.options.clearEnv) return {{ ...(this.options.env || {{}}) }};
      return {{ ...process.env, ...(this.options.env || {{}}) }};
    }}
    outputSync() {{
      const res = mod("node:child_process").spawnSync(this.cmd, this._args(), {{
        cwd: this.options.cwd ? toPath(this.options.cwd) : undefined,
        env: this._env(),
      }});
      const code = typeof res.status === "number" ? res.status : 1;
      const out = res.stdout || Buffer.alloc(0);
      const err = res.stderr || Buffer.alloc(0);
      return {{
        success: code === 0,
        code,
        signal: res.signal || null,
        stdout: new Uint8Array(out.buffer, out.byteOffset, out.byteLength),
        stderr: new Uint8Array(err.buffer, err.byteOffset, err.byteLength),
      }};
    }}
    async output() {{
      const p = this.spawn();
      return await p.output();
    }}
    spawn() {{
      const child = mod("node:child_process").spawn(this.cmd, this._args(), {{
        cwd: this.options.cwd ? toPath(this.options.cwd) : undefined,
        env: this._env(),
        stdio: [
          this.options.stdin || "null",
          this.options.stdout || "piped",
          this.options.stderr || "piped",
        ].map((v) => (v === "piped" ? "pipe" : v === "null" ? "ignore" : v)),
      }});
      const outChunks = [];
      const errChunks = [];
      const stdout = child.stdout
        ? new ReadableStream({{
            start(c) {{
              child.stdout.on("data", (d) => {{ const u = new Uint8Array(d); outChunks.push(u); c.enqueue(u); }});
              child.stdout.on("end", () => c.close());
              child.stdout.on("error", (e) => c.error(e));
            }},
          }})
        : null;
      const stderr = child.stderr
        ? new ReadableStream({{
            start(c) {{
              child.stderr.on("data", (d) => {{ const u = new Uint8Array(d); errChunks.push(u); c.enqueue(u); }});
              child.stderr.on("end", () => c.close());
              child.stderr.on("error", (e) => c.error(e));
            }},
          }})
        : null;
      const status = new Promise((resolve) => {{
        child.on("close", (code, signal) => {{
          const c = typeof code === "number" ? code : 0;
          resolve({{ success: c === 0, code: c, signal: signal || null }});
        }});
      }});
      return {{
        pid: child.pid,
        status,
        stdout,
        stderr,
        stdin: child.stdin,
        kill(sig) {{ child.kill(sig); }},
        ref() {{ child.ref?.(); }},
        unref() {{ child.unref?.(); }},
        async output() {{
          const st = await status;
          const outB = Buffer.concat(outChunks);
          const errB = Buffer.concat(errChunks);
          return {{
            ...st,
            stdout: new Uint8Array(outB.buffer, outB.byteOffset, outB.byteLength),
            stderr: new Uint8Array(errB.buffer, errB.byteOffset, errB.byteLength),
          }};
        }},
      }};
    }}
  }}

  function denoServe(optsOrHandler, maybeHandler) {{
    let opts = {{}};
    let handler = optsOrHandler;
    if (typeof optsOrHandler === "object" && optsOrHandler !== null) {{
      opts = optsOrHandler;
      handler = opts.handler || maybeHandler;
    }}
    if (typeof handler !== "function") {{
      throw new TypeError("Deno.serve requires a handler function");
    }}
    let resolveFinished;
    const finished = new Promise((r) => {{ resolveFinished = r; }});
    const h = __enoCreateWebHttpServer(
      mod("node:http"),
      mod("node:url"),
      {{ port: opts.port ?? 8000, hostname: opts.hostname || "0.0.0.0", error: opts.onError }},
      (req, info) => handler(req, info),
      (req) => ({{
        remoteAddr: {{
          transport: "tcp",
          hostname: req.socket?.remoteAddress || "127.0.0.1",
          port: req.socket?.remotePort || 0,
        }},
        completed: Promise.resolve(),
      }})
    );
    h.ready.then((port) => {{
      if (typeof opts.onListen === "function") {{
        opts.onListen({{ port, hostname: h.hostname, transport: "tcp" }});
      }}
    }});
    return {{
      finished,
      get addr() {{ return {{ transport: "tcp", hostname: h.hostname, port: h.getPort() }}; }},
      shutdown() {{
        return new Promise((r) => {{
          h.server.close(() => {{
            resolveFinished();
            r();
          }});
        }});
      }},
      ref() {{ h.server.ref?.(); }},
      unref() {{ h.server.unref?.(); }},
    }};
  }}

  function makeTestCtx(name) {{
    return {{
      name,
      origin: process.argv[1] || "",
      async step(nameOrDef, maybeFn) {{
        const def = typeof nameOrDef === "object" ? nameOrDef : {{ name: String(nameOrDef), fn: maybeFn }};
        if (def.ignore) return false;
        const fn = def.fn || maybeFn;
        await fn(makeTestCtx(def.name));
        return true;
      }},
    }};
  }}

  function denoTest(nameOrDef, maybeFn) {{
    let def;
    if (typeof nameOrDef === "function") {{
      def = {{ name: nameOrDef.name || "test", fn: nameOrDef }};
    }} else if (typeof nameOrDef === "string") {{
      def = {{ name: nameOrDef, fn: maybeFn }};
    }} else {{
      def = {{ ...nameOrDef }};
      if (typeof maybeFn === "function") def.fn = maybeFn;
    }}
    const nodeTest = mod("node:test");
    const runner = def.ignore ? nodeTest.skip : nodeTest;
    return runner(def.name || "test", () => def.fn(makeTestCtx(def.name || "test")));
  }}

  const DenoObj = {{
    version: {{ deno: "2.2.0", v8: "eno", typescript: "5.7.0" }},
    build: {{ target: native.target, arch: native.arch, os: native.os, vendor: "unknown", env: "gnu" }},
    get pid() {{ return process.pid; }},
    get ppid() {{ return process.ppid; }},
    get args() {{ return process.argv.slice(2); }},
    get mainModule() {{ return mod("node:url").pathToFileURL(process.argv[1] || process.cwd()).href; }},
    get noColor() {{ return !(process.stdout && process.stdout.isTTY); }},
    execPath() {{ return process.execPath; }},
    cwd() {{ return process.cwd(); }},
    chdir(dir) {{ process.chdir(toPath(dir)); }},
    exit(code = 0) {{ process.exit(code); }},
    uid: native.uid,
    gid: native.gid,
    hostname() {{ return mod("node:os").hostname(); }},
    osRelease() {{ return mod("node:os").release(); }},
    osUptime() {{ return mod("node:os").uptime(); }},
    loadavg() {{ return mod("node:os").loadavg(); }},
    memoryUsage() {{ return process.memoryUsage(); }},
    systemMemoryInfo() {{
      const os = mod("node:os");
      const total = os.totalmem();
      const free = os.freemem();
      return {{ total, free, available: free, buffers: 0, cached: 0, swapTotal: 0, swapFree: 0 }};
    }},
    env: {{
      get(k) {{ return Object.prototype.hasOwnProperty.call(process.env, k) ? process.env[k] : undefined; }},
      set(k, v) {{ process.env[k] = String(v); }},
      delete(k) {{ delete process.env[k]; }},
      has(k) {{ return Object.prototype.hasOwnProperty.call(process.env, k); }},
      toObject() {{ return {{ ...process.env }}; }},
    }},
    errors,
    permissions: {{
      async query() {{ return grantedPerm; }},
      async request() {{ return grantedPerm; }},
      async revoke() {{ return {{ state: "prompt", partial: false, onchange: null }}; }},
      querySync() {{ return grantedPerm; }},
      requestSync() {{ return grantedPerm; }},
      revokeSync() {{ return {{ state: "prompt", partial: false, onchange: null }}; }},
    }},
    readTextFileSync(p) {{ return wrapFsSync(() => mod("node:fs").readFileSync(toPath(p), "utf8")); }},
    readTextFile(p) {{ return wrapFsAsync(() => mod("node:fs/promises").readFile(toPath(p), "utf8")); }},
    readFileSync(p) {{
      return wrapFsSync(() => {{
        const b = mod("node:fs").readFileSync(toPath(p));
        return new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
      }});
    }},
    readFile(p) {{
      return wrapFsAsync(async () => {{
        const b = await mod("node:fs/promises").readFile(toPath(p));
        return new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
      }});
    }},
    writeTextFileSync(p, data, opts) {{ wrapFsSync(() => mod("node:fs").writeFileSync(toPath(p), String(data), writeOpts(opts))); }},
    writeTextFile(p, data, opts) {{ return wrapFsAsync(() => mod("node:fs/promises").writeFile(toPath(p), String(data), writeOpts(opts))); }},
    writeFileSync(p, data, opts) {{ wrapFsSync(() => mod("node:fs").writeFileSync(toPath(p), toUint8(data), writeOpts(opts))); }},
    writeFile(p, data, opts) {{ return wrapFsAsync(() => mod("node:fs/promises").writeFile(toPath(p), toUint8(data), writeOpts(opts))); }},
    statSync(p) {{ return wrapFsSync(() => toFileInfo(mod("node:fs").statSync(toPath(p)))); }},
    stat(p) {{ return wrapFsAsync(async () => toFileInfo(await mod("node:fs/promises").stat(toPath(p)))); }},
    lstatSync(p) {{ return wrapFsSync(() => toFileInfo(mod("node:fs").lstatSync(toPath(p)))); }},
    lstat(p) {{ return wrapFsAsync(async () => toFileInfo(await mod("node:fs/promises").lstat(toPath(p)))); }},
    mkdirSync(p, opts) {{ wrapFsSync(() => mod("node:fs").mkdirSync(toPath(p), {{ recursive: Boolean(opts?.recursive), mode: opts?.mode }})); }},
    mkdir(p, opts) {{ return wrapFsAsync(() => mod("node:fs/promises").mkdir(toPath(p), {{ recursive: Boolean(opts?.recursive), mode: opts?.mode }})); }},
    removeSync(p, opts) {{ wrapFsSync(() => mod("node:fs").rmSync(toPath(p), {{ recursive: Boolean(opts?.recursive), force: false }})); }},
    remove(p, opts) {{ return wrapFsAsync(() => mod("node:fs/promises").rm(toPath(p), {{ recursive: Boolean(opts?.recursive), force: false }})); }},
    renameSync(o, n) {{ wrapFsSync(() => mod("node:fs").renameSync(toPath(o), toPath(n))); }},
    rename(o, n) {{ return wrapFsAsync(() => mod("node:fs/promises").rename(toPath(o), toPath(n))); }},
    copyFileSync(a, b) {{ wrapFsSync(() => mod("node:fs").copyFileSync(toPath(a), toPath(b))); }},
    copyFile(a, b) {{ return wrapFsAsync(() => mod("node:fs/promises").copyFile(toPath(a), toPath(b))); }},
    realPathSync(p) {{ return wrapFsSync(() => mod("node:fs").realpathSync(toPath(p))); }},
    realPath(p) {{ return wrapFsAsync(() => mod("node:fs/promises").realpath(toPath(p))); }},
    readLinkSync(p) {{ return wrapFsSync(() => mod("node:fs").readlinkSync(toPath(p))); }},
    readLink(p) {{ return wrapFsAsync(() => mod("node:fs/promises").readlink(toPath(p))); }},
    symlinkSync(o, n) {{ wrapFsSync(() => mod("node:fs").symlinkSync(toPath(o), toPath(n))); }},
    symlink(o, n) {{ return wrapFsAsync(() => mod("node:fs/promises").symlink(toPath(o), toPath(n))); }},
    chmodSync(p, mode) {{ wrapFsSync(() => mod("node:fs").chmodSync(toPath(p), mode)); }},
    chmod(p, mode) {{ return wrapFsAsync(() => mod("node:fs/promises").chmod(toPath(p), mode)); }},
    truncateSync(p, len = 0) {{ wrapFsSync(() => mod("node:fs").truncateSync(toPath(p), len)); }},
    truncate(p, len = 0) {{ return wrapFsAsync(() => mod("node:fs/promises").truncate(toPath(p), len)); }},
    *readDirSync(p) {{
      const entries = wrapFsSync(() => mod("node:fs").readdirSync(toPath(p), {{ withFileTypes: true }}));
      for (const e of entries) {{
        yield {{
          name: e.name,
          isFile: Boolean(e.isFile?.()),
          isDirectory: Boolean(e.isDirectory?.()),
          isSymlink: Boolean(e.isSymbolicLink?.()),
        }};
      }}
    }},
    async *readDir(p) {{
      const entries = await wrapFsAsync(() => mod("node:fs/promises").readdir(toPath(p), {{ withFileTypes: true }}));
      for (const e of entries) {{
        yield {{
          name: e.name,
          isFile: Boolean(e.isFile?.()),
          isDirectory: Boolean(e.isDirectory?.()),
          isSymlink: Boolean(e.isSymbolicLink?.()),
        }};
      }}
    }},
    makeTempDirSync(opts) {{
      const dir = makeTempName(opts, "deno-tmp-");
      wrapFsSync(() => mod("node:fs").mkdirSync(dir, {{ recursive: true }}));
      return dir;
    }},
    async makeTempDir(opts) {{ return this.makeTempDirSync(opts); }},
    makeTempFileSync(opts) {{
      const f = makeTempName(opts, "deno-file-");
      wrapFsSync(() => mod("node:fs").writeFileSync(f, ""));
      return f;
    }},
    async makeTempFile(opts) {{ return this.makeTempFileSync(opts); }},
    openSync(p, opts = {{}}) {{
      const flags = opts.append ? "a+" : (opts.write || opts.create || opts.truncate) ? (opts.createNew ? "wx+" : opts.truncate ? "w+" : "a+") : "r";
      const fd = wrapFsSync(() => mod("node:fs").openSync(toPath(p), flags, opts.mode));
      return new FsFile(toPath(p), fd);
    }},
    async open(p, opts) {{ return this.openSync(p, opts); }},
    createSync(p) {{ return this.openSync(p, {{ write: true, create: true, truncate: true }}); }},
    async create(p) {{ return this.createSync(p); }},
    SeekMode,
    FsFile,
    Command,
    serve: denoServe,
    test: denoTest,
    inspect(val, opts) {{ return mod("node:util").inspect(val, opts); }},
    addSignalListener(sig, fn) {{ process.on(sig, fn); }},
    removeSignalListener(sig, fn) {{ process.off(sig, fn); }},
    consoleSize() {{
      return {{
        columns: process.stdout?.columns || 80,
        rows: process.stdout?.rows || 24,
      }};
    }},
    stdin: {{
      isTerminal() {{ return Boolean(process.stdin && process.stdin.isTTY); }},
    }},
    stdout: {{
      writeSync(u8) {{ process.stdout.write(toUint8(u8)); return u8.byteLength; }},
      async write(u8) {{ return this.writeSync(u8); }},
      isTerminal() {{ return Boolean(process.stdout && process.stdout.isTTY); }},
    }},
    stderr: {{
      writeSync(u8) {{ process.stderr.write(toUint8(u8)); return u8.byteLength; }},
      async write(u8) {{ return this.writeSync(u8); }},
      isTerminal() {{ return Boolean(process.stderr && process.stderr.isTTY); }},
    }},
    openKv(p) {{ return mod("eno:kv").openKv(p); }},
    get Kv() {{ return mod("eno:kv").Kv; }},
    get KvU64() {{ return mod("eno:kv").KvU64; }},
  }};
  return DenoObj;
}})
"#
    );

    let factory_fn = vm.eval_script(&deno_factory_src, "<eno:deno-init>")?;
    let deno_obj = vm.call(factory_fn, vm.undefined(), &[native])?;
    vm.set(g, "Deno", deno_obj)?;
    Ok(deno_obj)
}
