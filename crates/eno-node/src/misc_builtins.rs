use crate::events::attach_emitter_methods;
use eno_ext::host::runtime_host;
use eno_js::{JsValue, JsVm};

pub fn register_string_decoder(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  function normEnc(enc) {
    const e = String(enc || "utf8").toLowerCase().replace(/[-_]/g, "");
    if (e === "utf8") return "utf8";
    if (e === "utf16le" || e === "ucs2") return "utf16le";
    if (e === "latin1" || e === "binary") return "latin1";
    if (e === "ascii") return "ascii";
    if (e === "hex") return "hex";
    if (e === "base64") return "base64";
    if (e === "base64url") return "base64url";
    throw new TypeError("Unknown encoding: " + enc);
  }

  function expectedUtf8Len(firstByte) {
    if (firstByte < 0x80) return 1;
    if ((firstByte & 0xe0) === 0xc0) return 2;
    if ((firstByte & 0xf0) === 0xe0) return 3;
    if ((firstByte & 0xf8) === 0xf0) return 4;
    return 1;
  }

  class StringDecoder {
    constructor(encoding = "utf8") {
      this.encoding = normEnc(encoding);
      this._pending = new Uint8Array(0);
      this._td = typeof TextDecoder === "function" ? new TextDecoder("utf-8") : null;
    }

    _toBytes(buf) {
      if (buf instanceof Uint8Array) return buf;
      if (ArrayBuffer.isView(buf)) {
        return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
      }
      return Buffer.from(buf);
    }

    _concatPending(bytes) {
      if (this._pending.length === 0) return bytes;
      const out = new Uint8Array(this._pending.length + bytes.length);
      out.set(this._pending, 0);
      out.set(bytes, this._pending.length);
      this._pending = new Uint8Array(0);
      return out;
    }

    write(buffer) {
      if (typeof buffer === "string") return buffer;
      const raw = this._concatPending(this._toBytes(buffer));
      if (raw.length === 0) return "";

      if (this.encoding === "utf8") {
        // Check trailing incomplete multi-byte UTF-8 sequence
        let cut = raw.length;
        const tailStart = Math.max(0, raw.length - 3);
        for (let i = raw.length - 1; i >= tailStart; i--) {
          const b = raw[i];
          if ((b & 0xc0) !== 0x80) {
            const need = expectedUtf8Len(b);
            if (i + need > raw.length) {
              cut = i;
            }
            break;
          }
        }
        if (cut < raw.length) {
          this._pending = raw.slice(cut);
        }
        if (cut === 0) return "";
        const complete = raw.subarray(0, cut);
        if (this._td) return this._td.decode(complete);
        return Buffer.from(complete).toString("utf8");
      }

      if (this.encoding === "utf16le") {
        const evenLen = raw.length - (raw.length % 2);
        if (evenLen < raw.length) this._pending = raw.slice(evenLen);
        let out = "";
        for (let i = 0; i < evenLen; i += 2) {
          out += String.fromCharCode(raw[i] | (raw[i + 1] << 8));
        }
        return out;
      }

      if (this.encoding === "base64" || this.encoding === "base64url") {
        const rem = raw.length % 3;
        const cut = raw.length - rem;
        if (rem > 0) this._pending = raw.slice(cut);
        if (cut === 0) return "";
        return Buffer.from(raw.subarray(0, cut)).toString(this.encoding);
      }

      return Buffer.from(raw).toString(this.encoding);
    }

    end(buffer) {
      let res = "";
      if (buffer !== undefined) res += this.write(buffer);
      if (this._pending.length > 0) {
        const rem = this._pending;
        this._pending = new Uint8Array(0);
        res += Buffer.from(rem).toString(this.encoding);
      }
      return res;
    }
  }

  return { StringDecoder };
})()
"#;
    vm.eval_script(script, "<node:string_decoder>")
}

pub fn register_punycode(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  const base = 36, tMin = 1, tMax = 26, skew = 38, damp = 700, initialBias = 72, initialN = 128;

  function ucs2decode(str) {
    const out = [];
    let i = 0;
    while (i < str.length) {
      const v = str.charCodeAt(i++);
      if (v >= 0xd800 && v <= 0xdbff && i < str.length) {
        const extra = str.charCodeAt(i++);
        if ((extra & 0xfc00) === 0xdc00) {
          out.push(((v & 0x3ff) << 10) + (extra & 0x3ff) + 0x10000);
        } else {
          out.push(v);
          i--;
        }
      } else {
        out.push(v);
      }
    }
    return out;
  }

  function ucs2encode(arr) {
    return String.fromCodePoint(...arr);
  }

  function adapt(delta, numPoints, firstTime) {
    delta = firstTime ? Math.floor(delta / damp) : delta >> 1;
    delta += Math.floor(delta / numPoints);
    let k = 0;
    while (delta > ((base - tMin) * tMax) >> 1) {
      delta = Math.floor(delta / (base - tMin));
      k += base;
    }
    return Math.floor(k + ((base - tMin + 1) * delta) / (delta + skew));
  }

  function basicToDigit(cp) {
    if (cp - 0x30 < 0x0a) return cp - 0x16;
    if (cp - 0x41 < 0x1a) return cp - 0x41;
    if (cp - 0x61 < 0x1a) return cp - 0x61;
    return base;
  }

  function digitToBasic(digit) {
    return digit + 22 + 75 * (digit < 26 ? 1 : 0);
  }

  function decode(input) {
    const output = [];
    const len = input.length;
    let i = 0, n = initialN, bias = initialBias;
    let basic = input.lastIndexOf("-");
    if (basic < 0) basic = 0;
    for (let j = 0; j < basic; j++) output.push(input.charCodeAt(j));

    let index = basic > 0 ? basic + 1 : 0;
    while (index < len) {
      const oldi = i;
      for (let w = 1, k = base; ; k += base) {
        if (index >= len) throw new RangeError("Invalid punycode input");
        const digit = basicToDigit(input.charCodeAt(index++));
        if (digit >= base) throw new RangeError("Invalid punycode input");
        i += digit * w;
        const t = k <= bias ? tMin : k >= bias + tMax ? tMax : k - bias;
        if (digit < t) break;
        w *= base - t;
      }
      const outLen = output.length + 1;
      bias = adapt(i - oldi, outLen, oldi === 0);
      n += Math.floor(i / outLen);
      i %= outLen;
      output.splice(i++, 0, n);
    }
    return ucs2encode(output);
  }

  function encode(input) {
    const out = [];
    const cps = ucs2decode(input);
    let n = initialN, delta = 0, bias = initialBias;
    for (const cp of cps) {
      if (cp < 0x80) out.push(String.fromCharCode(cp));
    }
    const basicLength = out.length;
    let handled = basicLength;
    if (basicLength) out.push("-");

    while (handled < cps.length) {
      let m = 0x7fffffff;
      for (const cp of cps) if (cp >= n && cp < m) m = cp;
      const handledPlusOne = handled + 1;
      delta += (m - n) * handledPlusOne;
      n = m;
      for (const cp of cps) {
        if (cp < n) delta++;
        if (cp === n) {
          let q = delta;
          for (let k = base; ; k += base) {
            const t = k <= bias ? tMin : k >= bias + tMax ? tMax : k - bias;
            if (q < t) break;
            out.push(String.fromCharCode(digitToBasic(t + ((q - t) % (base - t)))));
            q = Math.floor((q - t) / (base - t));
          }
          out.push(String.fromCharCode(digitToBasic(q)));
          bias = adapt(delta, handledPlusOne, handled === basicLength);
          delta = 0;
          handled++;
        }
      }
      delta++;
      n++;
    }
    return out.join("");
  }

  function mapDomain(str, fn) {
    const parts = str.split("@");
    let prefix = "";
    let domain = str;
    if (parts.length > 1) {
      prefix = parts[0] + "@";
      domain = parts[1];
    }
    domain = domain.replace(/[\x2E\u3002\uFF0E\uFF61]/g, ".");
    return prefix + domain.split(".").map(fn).join(".");
  }

  const toASCII = (input) =>
    mapDomain(input, (label) => (/[^\0-\x7E]/.test(label) ? "xn--" + encode(label) : label));
  const toUnicode = (input) =>
    mapDomain(input, (label) =>
      label.toLowerCase().startsWith("xn--") ? decode(label.slice(4).toLowerCase()) : label,
    );

  return {
    version: "2.3.1",
    ucs2: { decode: ucs2decode, encode: ucs2encode },
    decode,
    encode,
    toASCII,
    toUnicode,
  };
})()
"#;
    vm.eval_script(script, "<node:punycode>")
}

pub fn register_constants(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let set_i32 = |k: &str, v: i32| vm.set(obj, k, vm.int32(v));

    // POSIX file access & open flags
    set_i32("O_RDONLY", libc::O_RDONLY)?;
    set_i32("O_WRONLY", libc::O_WRONLY)?;
    set_i32("O_RDWR", libc::O_RDWR)?;
    set_i32("O_CREAT", libc::O_CREAT)?;
    set_i32("O_EXCL", libc::O_EXCL)?;
    set_i32("O_TRUNC", libc::O_TRUNC)?;
    set_i32("O_APPEND", libc::O_APPEND)?;
    #[cfg(unix)]
    {
        set_i32("O_NOCTTY", libc::O_NOCTTY)?;
        set_i32("O_NONBLOCK", libc::O_NONBLOCK)?;
        set_i32("O_SYNC", libc::O_SYNC)?;
        set_i32("F_OK", libc::F_OK)?;
        set_i32("R_OK", libc::R_OK)?;
        set_i32("W_OK", libc::W_OK)?;
        set_i32("X_OK", libc::X_OK)?;
        set_i32("S_IFIFO", libc::S_IFIFO as i32)?;
        set_i32("S_IFLNK", libc::S_IFLNK as i32)?;
        set_i32("S_IFSOCK", libc::S_IFSOCK as i32)?;
    }
    #[cfg(not(unix))]
    {
        set_i32("F_OK", 0)?;
        set_i32("R_OK", 4)?;
        set_i32("W_OK", 2)?;
        set_i32("X_OK", 1)?;
    }
    set_i32("S_IFMT", libc::S_IFMT as i32)?;
    set_i32("S_IFREG", libc::S_IFREG as i32)?;
    set_i32("S_IFDIR", libc::S_IFDIR as i32)?;
    set_i32("S_IFCHR", libc::S_IFCHR as i32)?;

    // Errno constants
    for &(name, val) in &[
        ("EPERM", libc::EPERM),
        ("ENOENT", libc::ENOENT),
        ("ESRCH", libc::ESRCH),
        ("EINTR", libc::EINTR),
        ("EIO", libc::EIO),
        ("EACCES", libc::EACCES),
        ("EEXIST", libc::EEXIST),
        ("ENOTDIR", libc::ENOTDIR),
        ("EISDIR", libc::EISDIR),
        ("EINVAL", libc::EINVAL),
        ("ENOSPC", libc::ENOSPC),
        ("EPIPE", libc::EPIPE),
        ("EAGAIN", libc::EAGAIN),
        ("EWOULDBLOCK", libc::EWOULDBLOCK),
        ("ECONNREFUSED", libc::ECONNREFUSED),
        ("EADDRINUSE", libc::EADDRINUSE),
        ("ETIMEDOUT", libc::ETIMEDOUT),
    ] {
        set_i32(name, val)?;
    }

    // Signals
    for &(name, val) in &[
        ("SIGINT", libc::SIGINT),
        ("SIGILL", libc::SIGILL),
        ("SIGABRT", libc::SIGABRT),
        ("SIGFPE", libc::SIGFPE),
        ("SIGSEGV", libc::SIGSEGV),
        ("SIGTERM", libc::SIGTERM),
    ] {
        set_i32(name, val)?;
    }
    #[cfg(unix)]
    for &(name, val) in &[
        ("SIGHUP", libc::SIGHUP),
        ("SIGQUIT", libc::SIGQUIT),
        ("SIGKILL", libc::SIGKILL),
        ("SIGPIPE", libc::SIGPIPE),
        ("SIGALRM", libc::SIGALRM),
        ("SIGUSR1", libc::SIGUSR1),
        ("SIGUSR2", libc::SIGUSR2),
        ("SIGCHLD", libc::SIGCHLD),
    ] {
        set_i32(name, val)?;
    }

    // dlopen & priority
    #[cfg(unix)]
    {
        set_i32("RTLD_LAZY", libc::RTLD_LAZY)?;
        set_i32("RTLD_NOW", libc::RTLD_NOW)?;
        set_i32("RTLD_GLOBAL", libc::RTLD_GLOBAL)?;
        set_i32("RTLD_LOCAL", libc::RTLD_LOCAL)?;
    }
    set_i32("PRIORITY_LOW", 19)?;
    set_i32("PRIORITY_BELOW_NORMAL", 10)?;
    set_i32("PRIORITY_NORMAL", 0)?;
    set_i32("PRIORITY_ABOVE_NORMAL", -7)?;
    set_i32("PRIORITY_HIGH", -14)?;
    set_i32("PRIORITY_HIGHEST", -20)?;

    Ok(obj)
}

pub fn register_v8(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "getHeapStatistics", 0, |vm, _, _| {
        let rss = read_rss_bytes();
        let st = vm.create_object();
        vm.set(st, "total_heap_size", vm.number(rss as f64))?;
        vm.set(st, "total_heap_size_executable", vm.number(0.0))?;
        vm.set(st, "total_physical_size", vm.number(rss as f64))?;
        vm.set(st, "total_available_size", vm.number((rss * 4) as f64))?;
        vm.set(st, "used_heap_size", vm.number((rss / 2) as f64))?;
        vm.set(st, "heap_size_limit", vm.number(2.0 * 1024.0 * 1024.0 * 1024.0))?;
        vm.set(st, "malloced_memory", vm.number((rss / 4) as f64))?;
        vm.set(st, "peak_malloced_memory", vm.number(rss as f64))?;
        vm.set(st, "does_zap_garbage", vm.int32(0))?;
        vm.set(st, "number_of_native_contexts", vm.int32(1))?;
        vm.set(st, "number_of_detached_contexts", vm.int32(0))?;
        Ok(st)
    })?;

    vm.set_method(obj, "getHeapSpaceStatistics", 0, |vm, _, _| {
        let space = vm.create_object();
        vm.set_str(space, "space_name", "old_space")?;
        vm.set(space, "space_size", vm.number(0.0))?;
        vm.set(space, "space_used_size", vm.number(0.0))?;
        vm.set(space, "space_available_size", vm.number(0.0))?;
        vm.set(space, "physical_space_size", vm.number(0.0))?;
        Ok(vm.create_array(&[space]))
    })?;

    vm.set_method(obj, "getHeapCodeStatistics", 0, |vm, _, _| {
        let st = vm.create_object();
        vm.set(st, "code_and_metadata_size", vm.int32(0))?;
        vm.set(st, "bytecode_and_metadata_size", vm.int32(0))?;
        vm.set(st, "external_script_source_size", vm.int32(0))?;
        Ok(st)
    })?;

    vm.set_method(obj, "cachedDataVersionTag", 0, |vm, _, _| Ok(vm.int32(0x1337_0001)))?;
    vm.set_method(obj, "setFlagsFromString", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "serialize", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let payload = crate::web_codec::encode_js_value(vm, val)?;
        // Eno's structured-clone format is not V8's binary wire format.
        let mut bytes = b"ENOv8\0\x01".to_vec();
        bytes.extend_from_slice(&payload);
        crate::stream_net_http::make_buffer(vm, &bytes)
    })?;

    vm.set_method(obj, "deserialize", 1, |vm, _, args| {
        let Some(&buf) = args.first() else {
            return Ok(vm.undefined());
        };
        let bytes = vm.extract_bytes(buf).unwrap_or_default();
        if let Some(payload) = bytes.strip_prefix(b"ENOv8\0\x01") {
            return crate::web_codec::decode_js_value(vm, payload);
        }
        // Preserve compatibility with Eno's older JSON-based serialization.
        let slice = if bytes.starts_with(&[0xff, 0x0f]) {
            &bytes[2..]
        } else {
            &bytes[..]
        };
        let json = String::from_utf8_lossy(slice);
        vm.json_parse(&json)
    })?;

    let ser_ctor = vm.create_constructor("Serializer", 0, |vm, this, _| {
        vm.eval_script("(function(s){ s._chunks = []; })", "<v8_ser>")
            .and_then(|f| vm.call(f, vm.undefined(), &[this]))?;
        vm.set_method(this, "writeHeader", 0, |vm, _, _| Ok(vm.undefined()))?;
        vm.set_method(this, "writeValue", 1, |vm, this, args| {
            let val = args.first().copied().unwrap_or_else(JsValue::undefined);
            let json = vm
                .json_stringify(val, JsValue::undefined(), JsValue::undefined())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| "null".to_string());
            let chunks = vm.get(this, "_chunks")?;
            let push = vm.get(chunks, "push")?;
            vm.call(push, chunks, &[vm.string(&json)])?;
            Ok(vm.undefined())
        })?;
        vm.set_method(this, "releaseBuffer", 0, |vm, this, _| {
            let chunks = vm.get(this, "_chunks")?;
            let join = vm.get(chunks, "join")?;
            let joined = vm.call(join, chunks, &[vm.string("")])?;
            let s = joined.as_string().unwrap_or_default();
            crate::stream_net_http::make_buffer(vm, s.as_bytes())
        })?;
        Ok(this)
    })?;
    vm.set(obj, "Serializer", ser_ctor)?;

    let deser_ctor = vm.create_constructor("Deserializer", 1, |vm, this, args| {
        let buf = args.first().copied().unwrap_or_else(JsValue::undefined);
        vm.set(this, "_buf", buf)?;
        vm.set_method(this, "readHeader", 0, |vm, _, _| Ok(vm.bool(true)))?;
        vm.set_method(this, "readValue", 0, |vm, this, _| {
            let buf = vm.get(this, "_buf")?;
            let bytes = vm.extract_bytes(buf).unwrap_or_default();
            vm.json_parse(&String::from_utf8_lossy(&bytes))
        })?;
        Ok(this)
    })?;
    vm.set(obj, "Deserializer", deser_ctor)?;

    Ok(obj)
}

fn read_rss_bytes() -> u64 {
    if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
        if let Some(pages) = statm.split_whitespace().nth(1).and_then(|s| s.parse::<u64>().ok()) {
            return pages * 4096;
        }
    }
    0
}

pub fn register_domain(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let init_domain = |vm: &JsVm, d: JsValue| -> Result<JsValue, JsValue> {
        attach_emitter_methods(vm, d)?;
        vm.eval_script(
            r#"(function(d) {
                d.members = [];
                d.add = function(e) { if (!d.members.includes(e)) d.members.push(e); };
                d.remove = function(e) { const i = d.members.indexOf(e); if (i !== -1) d.members.splice(i, 1); };
                d.enter = function() { d._active = true; };
                d.exit = function() { d._active = false; };
                d.run = function(fn, ...args) {
                    d.enter();
                    try { return fn.apply(d, args); }
                    catch (err) { d.emit("error", err); }
                    finally { d.exit(); }
                };
                d.bind = function(cb) {
                    return function(...args) { return d.run(() => cb.apply(this, args)); };
                };
                d.intercept = function(cb) {
                    return function(err, ...args) {
                        if (err) { d.emit("error", err); return; }
                        return d.run(() => cb.apply(this, args));
                    };
                };
                d.dispose = function() { d.members.length = 0; d.emit("dispose"); };
            })"#,
            "<node:domain>",
        )
        .and_then(|f| vm.call(f, vm.undefined(), &[d]))?;
        Ok(d)
    };

    let ctor = vm.create_constructor("Domain", 0, move |vm, this, _| init_domain(vm, this))?;
    vm.set(obj, "Domain", ctor)?;
    vm.set_method(obj, "create", 0, move |vm, _, _| {
        let d = vm.create_object();
        init_domain(vm, d)
    })?;

    Ok(obj)
}

pub fn register_inspector(vm: &JsVm, promises_mode: bool) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let session_ctor = vm.create_constructor("Session", 0, move |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        vm.set_method(this, "connect", 0, |vm, _, _| Ok(vm.undefined()))?;
        vm.set_method(this, "connectToMainThread", 0, |vm, _, _| Ok(vm.undefined()))?;
        vm.set_method(this, "disconnect", 0, |vm, _, _| Ok(vm.undefined()))?;
        vm.set_method(this, "post", 1, move |vm, _, args| {
            let cb = args.last().filter(|v| v.is_function());
            if let Some(c) = cb {
                let _ = vm.call(*c, vm.undefined(), &[vm.null(), vm.create_object()]);
                return Ok(vm.undefined());
            }
            if promises_mode {
                let cap = vm.create_promise()?;
                let p = cap.promise();
                let _ = cap.resolve(vm, vm.create_object());
                return Ok(p);
            }
            Ok(vm.undefined())
        })?;
        Ok(this)
    })?;
    vm.set(obj, "Session", session_ctor)?;
    vm.set_method(obj, "open", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "close", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "url", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "waitForDebugger", 0, |vm, _, _| Ok(vm.undefined()))?;
    if let Ok(c) = vm.get(vm.global(), "console") {
        vm.set(obj, "console", c)?;
    }

    Ok(obj)
}

pub fn register_trace_events(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  const active = new Set();
  return {
    createTracing(options = {}) {
      const cats = Array.isArray(options.categories) ? options.categories.map(String) : [];
      let enabled = false;
      return {
        get categories() { return cats.join(","); },
        get enabled() { return enabled; },
        enable() {
          enabled = true;
          for (const c of cats) active.add(c);
        },
        disable() {
          enabled = false;
          for (const c of cats) active.delete(c);
        },
      };
    },
    getEnabledCategories() {
      return active.size === 0 ? undefined : Array.from(active).join(",");
    },
  };
})()
"#;
    vm.eval_script(script, "<node:trace_events>")
}

pub fn register_repl(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let builtins: Vec<JsValue> = runtime_host(vm)
        .map(|h| h.builtin_specifiers())
        .unwrap_or_default()
        .into_iter()
        .map(|s| vm.string(&s))
        .collect();
    vm.set(obj, "builtinModules", vm.create_array(&builtins))?;

    let start_fn = vm.create_function("start", 0, |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let rl_mod = crate::readline_tty::register_readline(vm, false)?;
        let create_if = vm.get(rl_mod, "createInterface")?;
        let srv = vm.call(create_if, rl_mod, &[opts])?;
        let on_fn = vm.get(srv, "on")?;
        let srv_r = srv.root();
        let line_handler = vm.create_function("replLine", 1, move |vm, _, a| {
            let line = a.first().and_then(|v| v.as_string()).unwrap_or_default();
            if line.trim() == ".exit" {
                if let Ok(c) = vm.get(srv_r.value(), "close") {
                    let _ = vm.call(c, srv_r.value(), &[]);
                }
                return Ok(vm.undefined());
            }
            if !line.trim().is_empty() {
                match vm.eval_script(&line, "<repl>") {
                    Ok(v) => {
                        let s = eno_console::inspect_value(
                            vm,
                            v,
                            eno_console::InspectOptions::default(),
                        );
                        println!("{s}");
                    }
                    Err(e) => {
                        eprintln!("{}", vm.format_error(e));
                    }
                }
            }
            if let Ok(p) = vm.get(srv_r.value(), "prompt") {
                let _ = vm.call(p, srv_r.value(), &[]);
            }
            Ok(vm.undefined())
        })?;
        vm.call(on_fn, srv, &[vm.string("line"), line_handler])?;
        if let Ok(p) = vm.get(srv, "prompt") {
            let _ = vm.call(p, srv, &[]);
        }
        Ok(srv)
    })?;
    vm.set(obj, "start", start_fn)?;
    vm.set(obj, "REPLServer", start_fn)?;

    Ok(obj)
}

pub fn register_wasi(vm: &JsVm) -> Result<JsValue, JsValue> {
    let script = r#"
(function () {
  class WASI {
    constructor(options = {}) {
      this.options = options;
      this.wasiImport = {};
    }
    start() {}
    initialize() {}
    getImportObject() {
      return { wasi_snapshot_preview1: this.wasiImport };
    }
  }
  return { WASI };
})()
"#;
    vm.eval_script(script, "<node:wasi>")
}
