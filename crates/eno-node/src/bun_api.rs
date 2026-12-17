//! Bun runtime compatibility layer (`globalThis.Bun`, `"bun"`, `"bun:sqlite"`, `"bun:test"`).
//!
//! Reuses existing `eno-node`, `eno-ext`, and `eno-console` primitives so file I/O,
//! SQLite, HTTP/Fetch, zlib, crypto, child processes, TypeScript transpilation, and tests
//! share one implementation path.

use eno_ext::host::runtime_host;
use eno_ext::ts::{StripMode, TranspileOptions, transpile_typescript};
use eno_js::{ErrorKind, JsValue, JsVm};
use flate2::Crc;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

/// Creates a JS function `(specifier) => host.require_module(".", specifier)` for lazy
/// internal access to Node built-ins without polluting `globalThis`.
pub(crate) fn native_require_builtin(vm: &JsVm) -> Result<JsValue, JsValue> {
    vm.create_function("__enoBuiltin", 1, |vm, _, args| {
        let spec = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost unavailable", None))?;
        host.require_module(".", &spec)
    })
}

/// Shared JS HTTP bridge used by both `Bun.serve` and `Deno.serve` to adapt Node's
/// `(req, res)` server callbacks to Web Standard `Request`/`Response` handlers.
pub(crate) fn shared_web_serve_helper_src() -> &'static str {
    r#"
function __enoCreateWebHttpServer(httpMod, urlMod, opts, onRequest, extraArgFactory) {
  const port = opts && opts.port !== undefined ? Number(opts.port) : 3000;
  const hostname = (opts && (opts.hostname || opts.host)) || "127.0.0.1";
  const server = httpMod.createServer(async (req, res) => {
    try {
      const hostHdr = (req.headers && (req.headers.host || req.headers[":authority"])) || `${hostname}:${boundPort}`;
      const reqUrl = new URL(req.url || "/", `http://${hostHdr}`);
      const method = (req.method || "GET").toUpperCase();
      let body = undefined;
      if (method !== "GET" && method !== "HEAD") {
        const chunks = [];
        await new Promise((resolve, reject) => {
          req.on("data", (c) => chunks.push(typeof c === "string" ? Buffer.from(c) : c));
          req.on("end", resolve);
          req.on("error", reject);
        });
        if (chunks.length > 0) body = Buffer.concat(chunks);
      }
      const webReq = new Request(reqUrl.href, {
        method,
        headers: req.headers || {},
        body,
      });
      const extra = typeof extraArgFactory === "function" ? extraArgFactory(req) : undefined;
      let webRes = await onRequest(webReq, extra);
      if (!(webRes instanceof Response)) {
        if (opts && typeof opts.error === "function") {
          webRes = await opts.error(new TypeError("fetch() must return a Response"));
        } else {
          webRes = new Response(String(webRes ?? ""), { status: 200 });
        }
      }
      const outHeaders = {};
      if (webRes.headers && typeof webRes.headers.entries === "function") {
        for (const [k, v] of webRes.headers.entries()) {
          outHeaders[k] = v;
        }
        if (typeof webRes.headers.getSetCookie === "function") {
          const cookies = webRes.headers.getSetCookie();
          if (cookies.length) outHeaders["set-cookie"] = cookies;
        }
      }
      res.statusMessage = webRes.statusText || "";
      res.writeHead(webRes.status || 200, outHeaders);
      if (webRes.body && typeof webRes.body.getReader === "function") {
        const reader = webRes.body.getReader();
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          if (value && value.length) res.write(value);
        }
        res.end();
      } else if (typeof webRes._bodyBytes !== "undefined" && webRes._bodyBytes !== null) {
        res.end(webRes._bodyBytes);
      } else if (typeof webRes.arrayBuffer === "function") {
        const ab = await webRes.arrayBuffer();
        if (ab.byteLength > 0) res.write(new Uint8Array(ab));
        res.end();
      } else {
        res.end();
      }
    } catch (err) {
      if (opts && typeof opts.error === "function") {
        try {
          const errRes = await opts.error(err);
          res.writeHead(errRes?.status || 500, { "content-type": "text/plain" });
          res.end(errRes ? await errRes.text() : "Internal Server Error");
          return;
        } catch {}
      }
      res.writeHead(500, { "content-type": "text/plain" });
      res.end(err && err.message ? err.message : "Internal Server Error");
    }
  });
  let boundPort = port;
  const ready = new Promise((resolve) => {
    server.listen(port, hostname, () => {
      const a = typeof server.address === "function" ? server.address() : null;
      if (a && typeof a.port === "number") boundPort = a.port;
      resolve(boundPort);
    });
  });
  return { server, ready, getPort: () => boundPort, hostname };
}
"#
}

fn wyhash_mix64(bytes: &[u8], seed: u64) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ seed.wrapping_mul(0x9e3779b97f4a7c15);
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51afd7ed558ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ceb9fe1a85ec53);
    h ^ (h >> 33)
}

fn extract_input_bytes(vm: &JsVm, val: JsValue) -> Result<Vec<u8>, JsValue> {
    if let Some(bytes) = vm.extract_bytes(val) {
        return Ok(bytes);
    }
    Ok(vm.to_utf8(val)?.into_bytes())
}

fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32, out_len: usize) -> Vec<u8> {
    let blocks = out_len.div_ceil(32);
    let mut dk = Vec::with_capacity(blocks * 32);
    for block_idx in 1..=blocks {
        let mut mac = HmacSha256::new_from_slice(password).expect("HMAC key size");
        mac.update(salt);
        mac.update(&(block_idx as u32).to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut mac_i = HmacSha256::new_from_slice(password).expect("HMAC key size");
            mac_i.update(&u);
            u = mac_i.finalize().into_bytes();
            for (ti, ui) in t.iter_mut().zip(u.iter()) {
                *ti ^= *ui;
            }
        }
        dk.extend_from_slice(&t);
    }
    dk.truncate(out_len);
    dk
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn build_uuid_v7(ts_ms_opt: Option<u64>) -> [u8; 16] {
    let ts_ms = ts_ms_opt.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    });
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes[6..]);
    let ts_be = ts_ms.to_be_bytes();
    bytes[0..6].copy_from_slice(&ts_be[2..8]);
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

fn format_uuid_v7(bytes: &[u8; 16]) -> String {
    format!(
        "{}-{}-{}-{}-{}",
        hex_encode(&bytes[0..4]),
        hex_encode(&bytes[4..6]),
        hex_encode(&bytes[6..8]),
        hex_encode(&bytes[8..10]),
        hex_encode(&bytes[10..16]),
    )
}

/// Installs `globalThis.Bun` (once per VM) and returns the `Bun` namespace object.
pub fn install_bun_global(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(existing) = vm.get(g, "Bun") {
        if existing.is_object_like() {
            return Ok(existing);
        }
    }

    let native = vm.create_object();
    vm.set(native, "requireBuiltin", native_require_builtin(vm)?)?;

    vm.set_method(native, "nanoseconds", 0, |vm, _, _| {
        let ns = runtime_host(vm).map_or(0.0, |h| h.start_time_instant().elapsed().as_nanos() as f64);
        Ok(vm.number(ns))
    })?;

    vm.set_method(native, "sleepSync", 1, |vm, _, args| {
        let ms = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0);
        if ms > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(ms / 1000.0));
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(native, "randomUUIDv7", 2, |vm, _, args| {
        let encoding = args.first().filter(|v| v.is_string()).and_then(|v| v.as_string());
        let ts_ms = args.get(1).and_then(|v| v.as_f64()).map(|n| n as u64);
        let bytes = build_uuid_v7(ts_ms);
        match encoding.as_deref() {
            Some("buffer") => crate::stream_net_http::make_buffer(vm, &bytes),
            Some("hex") => Ok(vm.string(&hex_encode(&bytes))),
            Some("base64") => {
                let s = crate::buffer::encode_bytes(&bytes, "base64")
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                Ok(vm.string(&s))
            }
            Some("base64url") => {
                let s = crate::buffer::encode_bytes(&bytes, "base64url")
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                Ok(vm.string(&s))
            }
            _ => Ok(vm.string(&format_uuid_v7(&bytes))),
        }
    })?;

    vm.set_method(native, "hash64", 2, |vm, _, args| {
        let Some(&v) = args.first() else {
            return Ok(vm.bigint_from_words(false, &[0])?);
        };
        let bytes = extract_input_bytes(vm, v)?;
        let seed = args.get(1).and_then(|s| s.as_f64()).map_or(0, |n| n as u64);
        vm.bigint_from_words(false, &[wyhash_mix64(&bytes, seed)])
    })?;

    vm.set_method(native, "crc32", 1, |vm, _, args| {
        let Some(&v) = args.first() else {
            return Ok(vm.number(0.0));
        };
        let bytes = extract_input_bytes(vm, v)?;
        let mut crc = Crc::new();
        crc.update(&bytes);
        Ok(vm.number(f64::from(crc.sum())))
    })?;

    vm.set_method(native, "adler32", 1, |vm, _, args| {
        let Some(&v) = args.first() else {
            return Ok(vm.number(1.0));
        };
        let bytes = extract_input_bytes(vm, v)?;
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &byte in &bytes {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        Ok(vm.number(f64::from((b << 16) | a)))
    })?;

    vm.set_method(native, "passwordHashSync", 2, |vm, _, args| {
        let pw = args.first().map(|v| vm.to_utf8(*v)).transpose()?.unwrap_or_default();
        let cost = args
            .get(1)
            .filter(|v| v.is_object_like())
            .and_then(|o| vm.get(*o, "cost").ok())
            .and_then(|v| v.as_f64())
            .map_or(10_000u32, |c| (c as u32).clamp(1, 200_000));
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        let dk = pbkdf2_sha256(pw.as_bytes(), &salt, cost, 32);
        let encoded = format!("$pbkdf2-sha256$i={cost}${}${}", hex_encode(&salt), hex_encode(&dk));
        Ok(vm.string(&encoded))
    })?;

    vm.set_method(native, "passwordVerifySync", 2, |vm, _, args| {
        let pw = args.first().map(|v| vm.to_utf8(*v)).transpose()?.unwrap_or_default();
        let hash_str = args.get(1).map(|v| vm.to_utf8(*v)).transpose()?.unwrap_or_default();
        let ok = if let Some(rest) = hash_str.strip_prefix("$pbkdf2-sha256$i=") {
            let mut parts = rest.split('$');
            let iters = parts.next().and_then(|s| s.parse::<u32>().ok());
            let salt = parts.next().and_then(hex_decode);
            let expected = parts.next().and_then(hex_decode);
            match (iters, salt, expected) {
                (Some(it), Some(s), Some(exp)) => {
                    let dk = pbkdf2_sha256(pw.as_bytes(), &s, it, exp.len());
                    dk.len() == exp.len() && dk.iter().zip(exp.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
                }
                _ => false,
            }
        } else {
            false
        };
        Ok(vm.bool(ok))
    })?;

    vm.set_method(native, "transpile", 2, |vm, _, args| {
        let code = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let loader = args
            .get(1)
            .filter(|v| v.is_string())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "ts".to_string());
        let tsx = matches!(loader.as_str(), "tsx" | "jsx");
        let js = transpile_typescript(
            &code,
            &TranspileOptions {
                tsx,
                mode: StripMode::Transform,
            },
        )
        .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;
        Ok(vm.string(&js))
    })?;

    let helper_src = shared_web_serve_helper_src();
    let bun_factory_src = format!(
        r#"
(function (native) {{
  {helper_src}
  const cache = Object.create(null);
  function mod(name) {{
    if (!cache[name]) cache[name] = native.requireBuiltin(name);
    return cache[name];
  }}

  const MIME = {{
    ".html": "text/html;charset=utf-8",
    ".htm": "text/html;charset=utf-8",
    ".js": "text/javascript;charset=utf-8",
    ".mjs": "text/javascript;charset=utf-8",
    ".ts": "text/typescript;charset=utf-8",
    ".tsx": "text/tsx;charset=utf-8",
    ".json": "application/json;charset=utf-8",
    ".css": "text/css;charset=utf-8",
    ".txt": "text/plain;charset=utf-8",
    ".svg": "image/svg+xml",
    ".png": "image/png",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".webp": "image/webp",
    ".wasm": "application/wasm",
    ".pdf": "application/pdf",
  }};

  function normalizePath(p) {{
    if (p && typeof p === "object" && p._bunFilePath) return p._bunFilePath;
    if (p instanceof URL) return mod("node:url").fileURLToPath(p);
    if (typeof p === "string" && p.startsWith("file://")) return mod("node:url").fileURLToPath(p);
    return String(p);
  }}

  function guessMime(p) {{
    const ext = mod("node:path").extname(p).toLowerCase();
    return MIME[ext] || "application/octet-stream";
  }}

  function createBunFile(pathArg, opts) {{
    const filePath = normalizePath(pathArg);
    const fs = mod("node:fs");
    const fsp = mod("node:fs/promises");
    const fileObj = {{
      _bunFilePath: filePath,
      name: filePath,
      type: (opts && opts.type) || guessMime(filePath),
      get size() {{
        try {{ return fs.statSync(filePath).size; }} catch {{ return 0; }}
      }},
      get lastModified() {{
        try {{ return Math.floor(fs.statSync(filePath).mtimeMs || 0); }} catch {{ return 0; }}
      }},
      async exists() {{
        try {{ await fsp.access(filePath); return true; }} catch {{ return false; }}
      }},
      async stat() {{
        return await fsp.stat(filePath);
      }},
      async text() {{
        return await fsp.readFile(filePath, "utf8");
      }},
      async json() {{
        return JSON.parse(await fsp.readFile(filePath, "utf8"));
      }},
      async bytes() {{
        const buf = await fsp.readFile(filePath);
        return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
      }},
      async arrayBuffer() {{
        const b = await this.bytes();
        return b.slice().buffer;
      }},
      stream() {{
        return new ReadableStream({{
          async start(controller) {{
            try {{
              const b = await fileObj.bytes();
              if (b.byteLength) controller.enqueue(b);
              controller.close();
            }} catch (e) {{
              controller.error(e);
            }}
          }}
        }});
      }},
      writer() {{
        let buf = [];
        return {{
          write(chunk) {{
            buf.push(typeof chunk === "string" ? Buffer.from(chunk) : Buffer.from(chunk));
            return buf[buf.length - 1].length;
          }},
          flush() {{
            const combined = Buffer.concat(buf);
            buf = [];
            fs.writeFileSync(filePath, combined);
            return combined.length;
          }},
          end() {{
            this.flush();
          }},
        }};
      }},
      async unlink() {{ return await fsp.unlink(filePath); }},
      async delete() {{ return await fsp.unlink(filePath); }},
    }};
    return fileObj;
  }}

  async function bunWrite(dest, input) {{
    const fsp = mod("node:fs/promises");
    const targetPath = normalizePath(dest);
    let data;
    if (typeof input === "string") {{
      data = Buffer.from(input, "utf8");
    }} else if (input && input._bunFilePath) {{
      data = await input.bytes();
    }} else if (input && typeof Response !== "undefined" && input instanceof Response) {{
      data = new Uint8Array(await input.arrayBuffer());
    }} else if (input instanceof ArrayBuffer || ArrayBuffer.isView(input)) {{
      data = Buffer.from(input);
    }} else if (input && typeof input.arrayBuffer === "function") {{
      data = new Uint8Array(await input.arrayBuffer());
    }} else {{
      data = Buffer.from(String(input ?? ""));
    }}
    await fsp.mkdir(mod("node:path").dirname(targetPath), {{ recursive: true }});
    await fsp.writeFile(targetPath, data);
    return data.byteLength;
  }}

  function spawnCommon(cmdArg, optsArg) {{
    const isArr = Array.isArray(cmdArg);
    const opts = isArr ? (optsArg || {{}}) : (cmdArg || {{}});
    const cmdArr = isArr ? cmdArg : (opts.cmd || []);
    if (!Array.isArray(cmdArr) || cmdArr.length === 0) throw new TypeError("Bun.spawn requires a non-empty cmd array");
    const file = String(cmdArr[0]);
    const args = cmdArr.slice(1).map(String);
    return {{ file, args, opts }};
  }}

  function toNodeStdio(v) {{
    if (v === "inherit" || v === "ignore" || v === "pipe") return v;
    return "pipe";
  }}

  function nodeStreamToWeb(nodeStream) {{
    if (!nodeStream) return null;
    return new ReadableStream({{
      start(controller) {{
        nodeStream.on("data", (chunk) => controller.enqueue(new Uint8Array(chunk)));
        nodeStream.on("end", () => controller.close());
        nodeStream.on("error", (err) => controller.error(err));
      }},
    }});
  }}

  function bunSpawn(cmdArg, optsArg) {{
    const {{ file, args, opts }} = spawnCommon(cmdArg, optsArg);
    const cp = mod("node:child_process");
    const child = cp.spawn(file, args, {{
      cwd: opts.cwd,
      env: opts.env || process.env,
      stdio: [toNodeStdio(opts.stdin), toNodeStdio(opts.stdout), toNodeStdio(opts.stderr)],
    }});
    let exitCode = null;
    let signalCode = null;
    const exited = new Promise((resolve) => {{
      child.on("close", (code, sig) => {{
        exitCode = code ?? 0;
        signalCode = sig || null;
        if (typeof opts.onExit === "function") opts.onExit(procObj, exitCode, signalCode, null);
        resolve(exitCode);
      }});
    }});
    const procObj = {{
      pid: child.pid,
      exited,
      get exitCode() {{ return exitCode; }},
      get signalCode() {{ return signalCode; }},
      get killed() {{ return Boolean(child.killed); }},
      stdout: opts.stdout === "pipe" || opts.stdout === undefined ? nodeStreamToWeb(child.stdout) : null,
      stderr: opts.stderr === "pipe" || opts.stderr === undefined ? nodeStreamToWeb(child.stderr) : null,
      stdin: child.stdin,
      kill(sig) {{ return child.kill(sig); }},
      unref() {{ if (typeof child.unref === "function") child.unref(); }},
      ref() {{ if (typeof child.ref === "function") child.ref(); }},
    }};
    return procObj;
  }}

  function bunSpawnSync(cmdArg, optsArg) {{
    const {{ file, args, opts }} = spawnCommon(cmdArg, optsArg);
    const cp = mod("node:child_process");
    const res = cp.spawnSync(file, args, {{
      cwd: opts.cwd,
      env: opts.env || process.env,
      input: opts.stdin && typeof opts.stdin !== "string" ? opts.stdin : undefined,
    }});
    const exitCode = typeof res.status === "number" ? res.status : 1;
    return {{
      exitCode,
      success: exitCode === 0,
      stdout: res.stdout || Buffer.alloc(0),
      stderr: res.stderr || Buffer.alloc(0),
      signalCode: res.signal || null,
    }};
  }}

  function bunWhich(bin, opts) {{
    const path = mod("node:path");
    const fs = mod("node:fs");
    if (!bin) return null;
    if (String(bin).includes("/")) {{
      try {{
        const st = fs.statSync(bin);
        return st.isFile() ? path.resolve(bin) : null;
      }} catch {{ return null; }}
    }}
    const searchPath = (opts && opts.PATH) || process.env.PATH || "";
    const baseCwd = (opts && opts.cwd) || process.cwd();
    for (const dir of searchPath.split(":")) {{
      if (!dir) continue;
      const cand = path.resolve(baseCwd, dir, bin);
      try {{
        const st = fs.statSync(cand);
        if (st.isFile() && ((st.mode & 0o111) !== 0 || process.platform === "win32")) return cand;
      }} catch {{}}
    }}
    return null;
  }}

  function bunServe(opts) {{
    if (!opts || typeof opts.fetch !== "function") {{
      throw new TypeError("Bun.serve requires a fetch handler");
    }}
    let activeFetch = opts.fetch;
    const h = __enoCreateWebHttpServer(
      mod("node:http"),
      mod("node:url"),
      opts,
      (req, srv) => activeFetch(req, srv),
      () => srvObj
    );
    const srvObj = {{
      get port() {{ return h.getPort(); }},
      hostname: h.hostname,
      get url() {{ return new URL(`http://${{h.hostname}}:${{h.getPort()}}/`); }},
      development: Boolean(opts.development),
      pendingRequests: 0,
      stop(closeActiveConnections) {{
        h.server.close();
        return Promise.resolve();
      }},
      reload(newOpts) {{
        if (newOpts && typeof newOpts.fetch === "function") activeFetch = newOpts.fetch;
      }},
      unref() {{ h.server.unref?.(); }},
      ref() {{ h.server.ref?.(); }},
    }};
    return srvObj;
  }}

  class CryptoHasher {{
    constructor(algorithm, key) {{
      const crypto = mod("node:crypto");
      this._algo = String(algorithm || "sha256").toLowerCase().replace(/[^a-z0-9]/g, "");
      this._inner = key !== undefined ? crypto.createHmac(this._algo, key) : crypto.createHash(this._algo);
    }}
    update(input, encoding) {{
      this._inner.update(input, encoding);
      return this;
    }}
    digest(encoding) {{
      return this._inner.digest(encoding);
    }}
  }}

  function makeAlgoHelper(name) {{
    return {{
      hash(input, encoding) {{
        return new CryptoHasher(name).update(input).digest(encoding);
      }},
    }};
  }}

  class Transpiler {{
    constructor(opts) {{
      this.loader = (opts && opts.loader) || "ts";
    }}
    transformSync(code, loader) {{
      return native.transpile(String(code), loader || this.loader);
    }}
    async transform(code, loader) {{
      return this.transformSync(code, loader);
    }}
    scan(code) {{
      const imports = [];
      const re = /\b(?:import|export)\s+(?:[^'"`]*?\bfrom\s+)?['"]([^'"]+)['"]/g;
      let m;
      while ((m = re.exec(String(code))) !== null) {{
        imports.push({{ path: m[1], kind: "import-statement" }});
      }}
      return {{ exports: [], imports }};
    }}
  }}

  function shellEscapeArg(v) {{
    if (v && typeof v === "object" && "raw" in v) return String(v.raw);
    const s = String(v ?? "");
    return `'${{s.replace(/'/g, `'\\''`)}}'`;
  }}

  function bunShell(strings, ...values) {{
    let cmdStr = strings[0] || "";
    for (let i = 0; i < values.length; i++) {{
      cmdStr += shellEscapeArg(values[i]) + (strings[i + 1] || "");
    }}
    let cwdOpt = undefined;
    let envOpt = undefined;
    let quietMode = false;
    let nothrowMode = false;
    let cachedPromise = null;
    function run() {{
      if (cachedPromise) return cachedPromise;
      cachedPromise = new Promise((resolve, reject) => {{
        const res = mod("node:child_process").spawnSync("/bin/sh", ["-c", cmdStr], {{
          cwd: cwdOpt,
          env: envOpt || process.env,
        }});
        const exitCode = typeof res.status === "number" ? res.status : 1;
        const outObj = {{
          exitCode,
          stdout: res.stdout || Buffer.alloc(0),
          stderr: res.stderr || Buffer.alloc(0),
          text() {{ return this.stdout.toString("utf8"); }},
          json() {{ return JSON.parse(this.text()); }},
          lines() {{ return this.text().split(/\r?\n/); }},
        }};
        if (!quietMode && outObj.stdout.length) process.stdout.write(outObj.stdout);
        if (!quietMode && outObj.stderr.length) process.stderr.write(outObj.stderr);
        if (exitCode !== 0 && !nothrowMode) {{
          const err = new Error(`Shell command failed with exit code ${{exitCode}}`);
          err.exitCode = exitCode;
          err.stdout = outObj.stdout;
          err.stderr = outObj.stderr;
          reject(err);
        }} else {{
          resolve(outObj);
        }}
      }});
      return cachedPromise;
    }}
    const builder = {{
      cwd(d) {{ cwdOpt = d; return builder; }},
      env(e) {{ envOpt = e; return builder; }},
      quiet(q = true) {{ quietMode = Boolean(q); return builder; }},
      nothrow() {{ nothrowMode = true; return builder; }},
      then(onF, onR) {{ return run().then(onF, onR); }},
      catch(onR) {{ return run().catch(onR); }},
      async text() {{ return (await run()).text(); }},
      async json() {{ return (await run()).json(); }},
      async lines() {{ return (await run()).lines(); }},
    }};
    return builder;
  }}

  function parseSemver(v) {{
    const m = String(v).trim().replace(/^v/, "").match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?/);
    if (!m) return null;
    return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] || ""];
  }}

  function cmpSemver(a, b) {{
    const pa = parseSemver(a);
    const pb = parseSemver(b);
    if (!pa || !pb) return String(a).localeCompare(String(b));
    for (let i = 0; i < 3; i++) {{
      if (pa[i] !== pb[i]) return pa[i] < pb[i] ? -1 : 1;
    }}
    if (pa[3] === pb[3]) return 0;
    if (!pa[3]) return 1;
    if (!pb[3]) return -1;
    return pa[3] < pb[3] ? -1 : 1;
  }}

  function satisfiesSingle(v, clause) {{
    const c = clause.trim();
    if (!c || c === "*" || c === "x") return true;
    if (c.startsWith(">=")) return cmpSemver(v, c.slice(2)) >= 0;
    if (c.startsWith("<=")) return cmpSemver(v, c.slice(2)) <= 0;
    if (c.startsWith(">")) return cmpSemver(v, c.slice(1)) > 0;
    if (c.startsWith("<")) return cmpSemver(v, c.slice(1)) < 0;
    if (c.startsWith("^")) {{
      const p = parseSemver(c.slice(1));
      const pv = parseSemver(v);
      if (!p || !pv) return false;
      if (cmpSemver(pv.slice(0, 3).join("."), p.slice(0, 3).join(".")) < 0) return false;
      if (p[0] > 0) return pv[0] === p[0];
      if (p[1] > 0) return pv[0] === 0 && pv[1] === p[1];
      return pv[0] === 0 && pv[1] === 0 && pv[2] === p[2];
    }}
    if (c.startsWith("~")) {{
      const p = parseSemver(c.slice(1));
      const pv = parseSemver(v);
      return Boolean(p && pv && pv[0] === p[0] && pv[1] === p[1] && pv[2] >= p[2]);
    }}
    return cmpSemver(v, c.replace(/^=/, "")) === 0;
  }}

  const hashFn = (input, seed) => native.hash64(input, seed);
  hashFn.wyhash = (input, seed) => native.hash64(input, seed);
  hashFn.xxHash64 = (input, seed) => native.hash64(input, seed);
  hashFn.xxHash32 = (input, seed) => Number(BigInt.asUintN(32, native.hash64(input, seed)));
  hashFn.crc32 = (input) => native.crc32(input);
  hashFn.adler32 = (input) => native.adler32(input);

  const escapeMap = {{ "&": "&amp;", "\"": "&quot;", "'": "&#x27;", "<": "&lt;", ">": "&gt;" }};

  class FileSystemRouter {{
    constructor(params) {{
      if (!params || typeof params !== "object") throw new TypeError("FileSystemRouter requires an options object");
      if (params.style !== "nextjs") throw new TypeError("FileSystemRouter only supports style: 'nextjs'");
      if (!params.dir) throw new TypeError("FileSystemRouter requires 'dir'");
      this._fs = mod("node:fs");
      this._path = mod("node:path");
      this.style = "nextjs";
      this._dir = this._path.resolve(String(params.dir));
      this.origin = params.origin != null ? String(params.origin) : null;
      this.assetPrefix = params.assetPrefix != null ? String(params.assetPrefix) : null;
      this.fileExtensions = Array.isArray(params.fileExtensions)
        ? params.fileExtensions.map((e) => (e.startsWith(".") ? e : "." + e))
        : [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs"];
      this.routes = {{}};
      this._compiled = [];
      this.reload();
    }}

    reload() {{
      const routes = {{}};
      const compiled = [];
      const fs = this._fs;
      const path = this._path;
      const exts = this.fileExtensions;
      const rootDir = this._dir;

      const walk = (dir) => {{
        if (!fs.existsSync(dir)) return;
        for (const entry of fs.readdirSync(dir, {{ withFileTypes: true }})) {{
          const full = path.join(dir, entry.name);
          if (entry.isDirectory()) {{
            walk(full);
          }} else if (entry.isFile()) {{
            const ext = path.extname(entry.name);
            if (!exts.includes(ext)) continue;
            const rel = path.relative(rootDir, full).split(path.sep).join("/");
            const noExt = rel.slice(0, rel.length - ext.length);
            const parts = noExt.split("/");
            if (parts[parts.length - 1] === "index") parts.pop();
            const routeName = "/" + parts.join("/");
            routes[routeName] = full;

            let kind = "exact";
            let priority = 0;
            const segs = parts.filter(Boolean);
            for (const s of segs) {{
              if (s.startsWith("[[...") && s.endsWith("]]")) {{
                kind = "optional-catch-all";
                priority = Math.max(priority, 3);
              }} else if (s.startsWith("[...") && s.endsWith("]")) {{
                kind = "catch-all";
                priority = Math.max(priority, 2);
              }} else if (s.startsWith("[") && s.endsWith("]")) {{
                kind = "dynamic";
                priority = Math.max(priority, 1);
              }}
            }}
            compiled.push({{ routeName, filePath: full, rel, segs, kind, priority }});
          }}
        }}
      }};

      walk(rootDir);
      compiled.sort((a, b) => a.priority - b.priority || b.segs.length - a.segs.length || a.routeName.localeCompare(b.routeName));
      this.routes = routes;
      this._compiled = compiled;
      return this;
    }}

    match(input) {{
      let raw = typeof input === "string" ? input : (input && typeof input.url === "string" ? input.url : String(input || "/"));
      let parsedUrl;
      try {{
        parsedUrl = new URL(raw, "http://localhost");
      }} catch {{
        return null;
      }}
      let pathname = parsedUrl.pathname || "/";
      if (pathname.length > 1 && pathname.endsWith("/")) pathname = pathname.slice(0, -1);
      const fullPathname = pathname + (parsedUrl.search || "");
      const query = {{}};
      for (const [k, v] of parsedUrl.searchParams.entries()) {{
        query[k] = v;
      }}
      const reqSegs = pathname === "/" ? [] : pathname.slice(1).split("/");

      for (const route of this._compiled) {{
        const params = {{}};
        let matched = true;
        let ri = 0;
        let si = 0;
        while (si < route.segs.length) {{
          const seg = route.segs[si];
          if (seg.startsWith("[[...") && seg.endsWith("]]")) {{
            const key = seg.slice(5, -2);
            params[key] = reqSegs.slice(ri).join("/");
            ri = reqSegs.length;
            si++;
            break;
          }} else if (seg.startsWith("[...") && seg.endsWith("]")) {{
            if (ri >= reqSegs.length) {{ matched = false; break; }}
            const key = seg.slice(4, -1);
            params[key] = reqSegs.slice(ri).join("/");
            ri = reqSegs.length;
            si++;
            break;
          }} else if (seg.startsWith("[") && seg.endsWith("]")) {{
            if (ri >= reqSegs.length) {{ matched = false; break; }}
            const key = seg.slice(1, -1);
            params[key] = reqSegs[ri];
            ri++;
            si++;
          }} else {{
            if (ri >= reqSegs.length || reqSegs[ri] !== seg) {{ matched = false; break; }}
            ri++;
            si++;
          }}
        }}
        if (matched && ri === reqSegs.length) {{
          const prefix = (this.origin ? this.origin.replace(/\/+$/, "") : "") + (this.assetPrefix ? "/" + this.assetPrefix.replace(/^\/+|\/+$/g, "") : "");
          const src = prefix ? prefix + "/" + route.rel : route.rel;
          const res = {{
            filePath: route.filePath,
            kind: route.kind,
            name: route.routeName,
            pathname: fullPathname,
            src,
          }};
          if (Object.keys(params).length > 0) res.params = params;
          if (Object.keys(query).length > 0) res.query = query;
          return res;
        }}
      }}
      return null;
    }}
  }}

  const BunObj = {{
    version: "1.2.0",
    revision: "eno",
    get env() {{ return process.env; }},
    get argv() {{ return process.argv; }},
    get main() {{ return process.argv[1] || ""; }},
    get enableANSIColors() {{ return Boolean(process.stdout && process.stdout.isTTY); }},
    file: createBunFile,
    write: bunWrite,
    spawn: bunSpawn,
    spawnSync: bunSpawnSync,
    which: bunWhich,
    serve: bunServe,
    sleep(msOrDate) {{
      const ms = msOrDate instanceof Date ? Math.max(0, msOrDate.getTime() - Date.now()) : Math.max(0, Number(msOrDate) || 0);
      return new Promise((r) => setTimeout(r, ms));
    }},
    sleepSync: native.sleepSync,
    nanoseconds: native.nanoseconds,
    hash: hashFn,
    password: {{
      hashSync: native.passwordHashSync,
      verifySync: native.passwordVerifySync,
      async hash(pw, opts) {{ return native.passwordHashSync(pw, opts); }},
      async verify(pw, h) {{ return native.passwordVerifySync(pw, h); }},
    }},
    CryptoHasher,
    Transpiler,
    FileSystemRouter,
    $: bunShell,
    SHA1: makeAlgoHelper("sha1"),
    SHA256: makeAlgoHelper("sha256"),
    SHA512: makeAlgoHelper("sha512"),
    MD5: makeAlgoHelper("md5"),
    gzipSync: (d, o) => mod("node:zlib").gzipSync(d, o),
    gunzipSync: (d, o) => mod("node:zlib").gunzipSync(d, o),
    deflateSync: (d, o) => mod("node:zlib").deflateSync(d, o),
    inflateSync: (d, o) => mod("node:zlib").inflateSync(d, o),
    readableStreamToText: (s) => mod("node:stream/consumers").text(s),
    readableStreamToJSON: (s) => mod("node:stream/consumers").json(s),
    readableStreamToBytes: (s) => mod("node:stream/consumers").bytes(s),
    readableStreamToArrayBuffer: (s) => mod("node:stream/consumers").arrayBuffer(s),
    readableStreamToBlob: (s) => mod("node:stream/consumers").blob(s),
    async readableStreamToArray(s) {{
      const out = [];
      const r = s.getReader();
      while (true) {{
        const {{ done, value }} = await r.read();
        if (done) break;
        out.push(value);
      }}
      return out;
    }},
    escapeHTML(v) {{
      return String(v ?? "").replace(/[&"'<>]/g, (ch) => escapeMap[ch]);
    }},
    stringWidth(s) {{
      return String(s ?? "").replace(/\x1b\[[0-9;]*m/g, "").length;
    }},
    inspect(val, opts) {{ return mod("node:util").inspect(val, opts); }},
    deepEquals(a, b, strict) {{
      try {{
        if (strict) mod("node:assert").deepStrictEqual(a, b);
        else mod("node:assert").deepEqual(a, b);
        return true;
      }} catch {{ return false; }}
    }},
    randomUUIDv7: native.randomUUIDv7,
    pathToFileURL: (p) => mod("node:url").pathToFileURL(p),
    fileURLToPath: (u) => mod("node:url").fileURLToPath(u),
    resolveSync(spec, from) {{
      const base = from ? (String(from).endsWith("/") ? from + "index.js" : from + "/index.js") : process.cwd() + "/index.js";
      return mod("node:module").createRequire(base).resolve(spec);
    }},
    async resolve(spec, from) {{ return this.resolveSync(spec, from); }},
    semver: {{
      order: cmpSemver,
      satisfies(v, range) {{
        return String(range).split("||").some((branch) => branch.trim().split(/\s+/).every((c) => satisfiesSingle(v, c)));
      }},
    }},
  }};
  return BunObj;
}})
"#
    );

    let factory_fn = vm.eval_script(&bun_factory_src, "<eno:bun-init>")?;
    let bun_obj = vm.call(factory_fn, vm.undefined(), &[native])?;
    vm.set(g, "Bun", bun_obj)?;
    Ok(bun_obj)
}

/// Registers `"bun:sqlite"` backed by `crate::sqlite::register_sqlite`.
pub fn register_bun_sqlite(vm: &JsVm) -> Result<JsValue, JsValue> {
    let sqlite_mod = crate::sqlite::register_sqlite(vm)?;
    let factory_src = r#"
(function (sqliteMod) {
  const BaseDb = sqliteMod.DatabaseSync;
  class Database extends BaseDb {
    constructor(filename = ":memory:", opts) {
      super(filename, opts);
    }
    query(sql) {
      const stmt = this.prepare(sql);
      if (typeof stmt.values !== "function") {
        stmt.values = (...params) => stmt.all(...params).map((row) => Object.values(row));
      }
      return stmt;
    }
    run(sql, ...params) {
      return this.prepare(sql).run(...params);
    }
    transaction(fn) {
      const self = this;
      return function (...args) {
        self.exec("BEGIN");
        try {
          const res = fn.apply(this, args);
          self.exec("COMMIT");
          return res;
        } catch (err) {
          try { self.exec("ROLLBACK"); } catch {}
          throw err;
        }
      };
    }
  }
  return {
    Database,
    Statement: sqliteMod.StatementSync,
    constants: sqliteMod.constants,
    default: Database,
  };
})
"#;
    let factory = vm.eval_script(factory_src, "<bun:sqlite>")?;
    vm.call(factory, vm.undefined(), &[sqlite_mod])
}

/// Registers `"bun:test"` backed by `crate::test_runner::register_test_runner` and `assert`.
pub fn register_bun_test(vm: &JsVm) -> Result<JsValue, JsValue> {
    let test_mod = crate::test_runner::register_test_runner(vm)?;
    let assert_mod = crate::util_assert::register_assert(vm, true)?;
    let factory_src = r#"
(function (nodeTest, assertStrict) {
  function deepEq(a, b, strict) {
    try {
      if (strict) assertStrict.deepStrictEqual(a, b);
      else assertStrict.deepEqual(a, b);
      return true;
    } catch { return false; }
  }
  function makeExpect(received, negated = false) {
    const check = (cond, msg) => {
      if (negated ? cond : !cond) throw new assertStrict.AssertionError({ message: msg, actual: received });
    };
    const matchers = {
      get not() { return makeExpect(received, !negated); },
      get resolves() {
        return new Proxy({}, {
          get(_, prop) {
            return async (...args) => {
              const resolved = await received;
              return makeExpect(resolved, negated)[prop](...args);
            };
          }
        });
      },
      get rejects() {
        return new Proxy({}, {
          get(_, prop) {
            return async (...args) => {
              let err;
              try {
                await received;
              } catch (e) {
                err = e;
                return makeExpect(err, negated)[prop](...args);
              }
              throw new Error("Expected promise to reject");
            };
          }
        });
      },
      toBe(expected) { check(Object.is(received, expected), `Expected ${received} to be ${expected}`); },
      toEqual(expected) { check(deepEq(received, expected, false), `Expected values to be equal`); },
      toStrictEqual(expected) { check(deepEq(received, expected, true), `Expected values to be strictly equal`); },
      toBeTruthy() { check(Boolean(received), `Expected value to be truthy`); },
      toBeFalsy() { check(!received, `Expected value to be falsy`); },
      toBeNull() { check(received === null, `Expected ${received} to be null`); },
      toBeUndefined() { check(received === undefined, `Expected ${received} to be undefined`); },
      toBeDefined() { check(received !== undefined, `Expected value to be defined`); },
      toBeNaN() { check(Number.isNaN(received), `Expected ${received} to be NaN`); },
      toBeGreaterThan(n) { check(received > n, `Expected ${received} > ${n}`); },
      toBeGreaterThanOrEqual(n) { check(received >= n, `Expected ${received} >= ${n}`); },
      toBeLessThan(n) { check(received < n, `Expected ${received} < ${n}`); },
      toBeLessThanOrEqual(n) { check(received <= n, `Expected ${received} <= ${n}`); },
      toBeCloseTo(n, digits = 2) { check(Math.abs(received - n) < Math.pow(10, -digits) / 2, `Expected ${received} close to ${n}`); },
      toBeInstanceOf(cls) { check(received instanceof cls, `Expected instance of ${cls?.name}`); },
      toHaveLength(len) { check(received && received.length === len, `Expected length ${len}, got ${received?.length}`); },
      toContain(item) {
        const has = typeof received === "string" ? received.includes(item) : Array.isArray(received) ? received.includes(item) : Boolean(received && typeof received.has === "function" && received.has(item));
        check(has, `Expected collection to contain ${item}`);
      },
      toContainEqual(item) {
        const has = Array.isArray(received) && received.some((el) => deepEq(el, item, false));
        check(has, `Expected array to contain equal element`);
      },
      toMatch(pat) {
        const ok = pat instanceof RegExp ? pat.test(String(received)) : String(received).includes(String(pat));
        check(ok, `Expected ${received} to match ${pat}`);
      },
      toHaveProperty(key, val) {
        const parts = String(key).split(".");
        let cur = received;
        let found = true;
        for (const p of parts) {
          if (cur == null || !(p in Object(cur))) { found = false; break; }
          cur = cur[p];
        }
        check(found && (arguments.length < 2 || deepEq(cur, val, false)), `Expected property ${key}`);
      },
      toThrow(expected) {
        let threw = false;
        let err;
        try { received(); } catch (e) { threw = true; err = e; }
        if (!negated && !threw) throw new Error("Expected function to throw");
        if (negated && threw) throw new Error("Expected function not to throw");
        if (!negated && expected !== undefined) {
          const msg = err && err.message ? err.message : String(err);
          const ok = typeof expected === "string" ? msg.includes(expected) : expected instanceof RegExp ? expected.test(msg) : err instanceof expected;
          if (!ok) throw new Error(`Thrown error did not match expected: ${msg}`);
        }
      },
      toHaveBeenCalled() { check((received?.mock?.calls?.length || 0) > 0, "Expected mock to be called"); },
      toHaveBeenCalledTimes(n) { check((received?.mock?.calls?.length || 0) === n, `Expected ${n} calls`); },
      toHaveBeenCalledWith(...args) {
        const calls = received?.mock?.calls || [];
        check(calls.some((c) => deepEq(c.arguments, args, false)), "Expected mock to have been called with matching args");
      },
    };
    return matchers;
  }

  function mock(impl) {
    const fn = nodeTest.mock.fn(impl);
    fn.mockReturnValue = (val) => { fn.mock.mockImplementation(() => val); return fn; };
    fn.mockResolvedValue = (val) => { fn.mock.mockImplementation(() => Promise.resolve(val)); return fn; };
    fn.mockRejectedValue = (err) => { fn.mock.mockImplementation(() => Promise.reject(err)); return fn; };
    return fn;
  }

  const spyOn = (obj, method) => nodeTest.mock.method(obj, method);

  return {
    describe: nodeTest.describe,
    it: nodeTest.it,
    test: nodeTest.test,
    expect: (val) => makeExpect(val, false),
    beforeAll: nodeTest.before,
    afterAll: nodeTest.after,
    beforeEach: nodeTest.beforeEach,
    afterEach: nodeTest.afterEach,
    mock,
    spyOn,
    jest: { fn: mock, spyOn },
    vi: { fn: mock, spyOn },
  };
})
"#;
    let factory = vm.eval_script(factory_src, "<bun:test>")?;
    vm.call(factory, vm.undefined(), &[test_mod, assert_mod])
}
