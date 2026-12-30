mod buffer;
mod bun_api;
mod child_process;
mod cluster;
mod crypto_zlib;
mod deno_api;
mod dgram;
mod events;
#[cfg(unix)]
mod fork_ipc;
mod fs;
mod http2;
mod indexeddb;
mod kv_storage;
mod misc_builtins;
pub mod napi;
mod opfs;
mod os;
mod path;
mod perf_diagnostics_async;
mod process;
mod querystring;
mod readline_tty;
mod sqlite;
mod stream_net_http;
mod test_runner;
mod tls;
mod url;
mod util_assert;
mod vm_api;
mod wasm;
mod web_codec;
mod worker_threads;

use eno_console::ConsoleConfig;
use eno_ext::{BuiltinModuleFactory, EnoSubsystem, ModuleFnFactory, SubsystemId, SubsystemMetadata, host::runtime_host};
use eno_js::{JsValue, JsVm};

pub struct EnoNodeSubsystem {
    pub console_config: ConsoleConfig,
}

impl EnoSubsystem for EnoNodeSubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        SubsystemMetadata {
            id: SubsystemId::NodeStd,
            name: "eno-node",
            specifier: "node:*",
            phase: 1,
            engine: "eno-rust",
            feature_flag: Some("node-std"),
            compile_enabled: true,
            implemented: true,
            summary: "Phase 1 Node.js standard library & Web/Node globals",
        }
    }

    fn modules(&self) -> Vec<Box<dyn BuiltinModuleFactory>> {
        let console_cfg = self.console_config;
        vec![
            Box::new(ModuleFnFactory::new("node:fs", &["fs"], fs::register_fs)),
            Box::new(ModuleFnFactory::new("node:fs/promises", &["fs/promises"], fs::register_fs_promises)),
            Box::new(ModuleFnFactory::new("node:path", &["path"], path::register_path)),
            Box::new(ModuleFnFactory::new("node:path/posix", &["path/posix"], path::register_path_posix)),
            Box::new(ModuleFnFactory::new("node:path/win32", &["path/win32"], path::register_path_win32)),
            Box::new(ModuleFnFactory::new("node:os", &["os"], os::register_os)),
            Box::new(ModuleFnFactory::new("node:process", &["process"], process::register_process)),
            Box::new(ModuleFnFactory::new("node:url", &["url"], url::register_url)),
            Box::new(ModuleFnFactory::new("node:querystring", &["querystring"], querystring::register_querystring)),
            Box::new(ModuleFnFactory::new("node:buffer", &["buffer"], buffer::install_buffer_and_encoding_globals)),
            Box::new(ModuleFnFactory::new("node:events", &["events"], events::register_events)),
            Box::new(ModuleFnFactory::new("node:timers", &["timers"], |vm| util_assert::register_timers(vm, false))),
            Box::new(ModuleFnFactory::new("node:timers/promises", &["timers/promises"], |vm| util_assert::register_timers(vm, true))),
            Box::new(ModuleFnFactory::new("node:http", &["http"], |vm| stream_net_http::register_http(vm, false))),
            Box::new(ModuleFnFactory::new("node:https", &["https"], |vm| stream_net_http::register_http(vm, true))),
            Box::new(ModuleFnFactory::new("node:net", &["net"], stream_net_http::register_net)),
            Box::new(ModuleFnFactory::new("node:dns", &["dns"], |vm| stream_net_http::register_dns(vm, false))),
            Box::new(ModuleFnFactory::new("node:dns/promises", &["dns/promises"], |vm| stream_net_http::register_dns(vm, true))),
            Box::new(ModuleFnFactory::new("node:crypto", &["crypto"], crypto_zlib::register_crypto)),
            Box::new(ModuleFnFactory::new("node:zlib", &["zlib"], crypto_zlib::register_zlib)),
            Box::new(ModuleFnFactory::new("node:stream", &["stream"], |vm| stream_net_http::register_stream(vm, false))),
            Box::new(ModuleFnFactory::new("node:stream/promises", &["stream/promises"], |vm| stream_net_http::register_stream(vm, true))),
            Box::new(ModuleFnFactory::new("node:stream/web", &["stream/web"], stream_net_http::register_stream_web)),
            Box::new(ModuleFnFactory::new("node:stream/consumers", &["stream/consumers"], stream_net_http::register_stream_consumers)),
            Box::new(ModuleFnFactory::new("node:util", &["util"], util_assert::register_util)),
            Box::new(ModuleFnFactory::new("node:util/types", &["util/types"], util_assert::register_util_types)),
            Box::new(ModuleFnFactory::new("node:sys", &["sys"], util_assert::register_util)),
            Box::new(ModuleFnFactory::new("node:child_process", &["child_process"], child_process::register_child_process)),
            Box::new(ModuleFnFactory::new("node:assert", &["assert"], |vm| util_assert::register_assert(vm, false))),
            Box::new(ModuleFnFactory::new("node:assert/strict", &["assert/strict"], |vm| util_assert::register_assert(vm, true))),
            Box::new(ModuleFnFactory::new("node:console", &["console"], move |vm| util_assert::register_console(vm, console_cfg))),
            Box::new(ModuleFnFactory::new("node:module", &["module"], util_assert::register_module)),
            Box::new(ModuleFnFactory::new("node:dgram", &["dgram"], dgram::register_dgram)),
            Box::new(ModuleFnFactory::new("node:tls", &["tls"], tls::register_tls)),
            Box::new(ModuleFnFactory::new("node:http2", &["http2"], http2::register_http2)),
            Box::new(ModuleFnFactory::new("node:sqlite", &["sqlite"], sqlite::register_sqlite)),
            Box::new(ModuleFnFactory::new("node:vm", &["vm"], vm_api::register_vm)),
            Box::new(ModuleFnFactory::new("node:wasi", &["wasi"], wasm::register_node_wasi)),
            Box::new(ModuleFnFactory::new("node:worker_threads", &["worker_threads"], worker_threads::register_worker_threads)),
            Box::new(ModuleFnFactory::new("node:cluster", &["cluster"], cluster::register_cluster)),
            Box::new(ModuleFnFactory::new("node:readline", &["readline"], |vm| readline_tty::register_readline(vm, false))),
            Box::new(ModuleFnFactory::new("node:readline/promises", &["readline/promises"], |vm| readline_tty::register_readline(vm, true))),
            Box::new(ModuleFnFactory::new("node:tty", &["tty"], readline_tty::register_tty)),
            Box::new(ModuleFnFactory::new("node:perf_hooks", &["perf_hooks"], perf_diagnostics_async::register_perf_hooks)),
            Box::new(ModuleFnFactory::new("node:diagnostics_channel", &["diagnostics_channel"], perf_diagnostics_async::register_diagnostics_channel)),
            Box::new(ModuleFnFactory::new("node:async_hooks", &["async_hooks"], perf_diagnostics_async::register_async_hooks)),
            Box::new(ModuleFnFactory::new("node:test", &["test"], test_runner::register_test_runner)),
            Box::new(ModuleFnFactory::new("node:string_decoder", &["string_decoder"], misc_builtins::register_string_decoder)),
            Box::new(ModuleFnFactory::new("node:punycode", &["punycode"], misc_builtins::register_punycode)),
            Box::new(ModuleFnFactory::new("node:constants", &["constants"], misc_builtins::register_constants)),
            Box::new(ModuleFnFactory::new("node:v8", &["v8"], misc_builtins::register_v8)),
            Box::new(ModuleFnFactory::new("node:domain", &["domain"], misc_builtins::register_domain)),
            Box::new(ModuleFnFactory::new("node:inspector", &["inspector"], |vm| misc_builtins::register_inspector(vm, false))),
            Box::new(ModuleFnFactory::new("node:inspector/promises", &["inspector/promises"], |vm| misc_builtins::register_inspector(vm, true))),
            Box::new(ModuleFnFactory::new("node:trace_events", &["trace_events"], misc_builtins::register_trace_events)),
            Box::new(ModuleFnFactory::new("node:repl", &["repl"], misc_builtins::register_repl)),
            Box::new(ModuleFnFactory::new("bun", &[], bun_api::install_bun_global)),
            Box::new(ModuleFnFactory::new("bun:sqlite", &[], bun_api::register_bun_sqlite)),
            Box::new(ModuleFnFactory::new("bun:test", &[], bun_api::register_bun_test)),
            Box::new(ModuleFnFactory::new("eno:kv", &[], kv_storage::register_eno_kv)),
        ]
    }

    fn install_globals(&self, vm: &JsVm) -> Result<(), JsValue> {
        let g = vm.global();
        let _ = vm.set(g, "global", g);
        process::register_process(vm)?;
        napi::ensure_napi_symbols_linked();
        buffer::install_buffer_and_encoding_globals(vm)?;
        url::register_url(vm)?;
        events::install_event_abort_globals(vm)?;
        crypto_zlib::register_crypto(vm)?;
        stream_net_http::install_fetch_globals(vm)?;
        web_codec::install_structured_clone(vm)?;

        // performance.now() / performance.timeOrigin
        let perf = vm.create_object();
        let origin_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        vm.set(perf, "timeOrigin", vm.number(origin_ms))?;
        vm.set_method(perf, "now", 0, |vm, _, _| {
            let ms = runtime_host(vm).map_or(0.0, |h| h.start_time_instant().elapsed().as_secs_f64() * 1000.0);
            Ok(vm.number(ms))
        })?;
        vm.set(g, "performance", perf)?;

        // queueMicrotask(fn) -> Promise.resolve().then(() => fn())
        vm.eval_script(
            r#"globalThis.queueMicrotask = function queueMicrotask(callback) {
                if (typeof callback !== "function") {
                    throw new TypeError("Argument must be a function");
                }
                Promise.resolve().then(() => callback());
            };"#,
            "<queueMicrotask>",
        )?;

        install_v8_stack_trace_api(vm)?;
        install_lazy_web_and_runtime_globals(vm)?;

        Ok(())
    }
}

fn install_lazy_web_and_runtime_globals(vm: &JsVm) -> Result<(), JsValue> {
    let init_fn = vm.create_function("__enoLazyGlobalInit", 1, |vm, _, args| {
        let group = args
            .first()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        match group.as_str() {
            "bun" => {
                bun_api::install_bun_global(vm)?;
            }
            "deno" => {
                deno_api::install_deno_global(vm)?;
            }
            "wasm" => {
                wasm::install_wasm_global(vm)?;
            }
            "comp" => {
                crypto_zlib::install_compression_streams(vm)?;
            }
            "opfs" => {
                opfs::install_opfs_globals(vm)?;
            }
            "idb" => {
                indexeddb::install_indexeddb_globals(vm)?;
            }
            "kv" => {
                kv_storage::install_web_storage_and_caches(vm)?;
            }
            "worker" => {
                worker_threads::install_worker_globals(vm)?;
            }
            "perf" => {
                perf_diagnostics_async::install_perf_globals(vm)?;
            }
            _ => {}
        }
        Ok(vm.undefined())
    })?;

    let script = r#"(function(initGroup) {
  function defLazy(group, props) {
    let loaded = false;
    function load() {
      if (loaded) return;
      loaded = true;
      for (const p of props) {
        try { delete globalThis[p]; } catch {}
      }
      initGroup(group);
    }
    for (const p of props) {
      if (Object.prototype.hasOwnProperty.call(globalThis, p)) continue;
      Object.defineProperty(globalThis, p, {
        configurable: true,
        enumerable: true,
        get() {
          load();
          return globalThis[p];
        },
        set(v) {
          load();
          Object.defineProperty(globalThis, p, { value: v, configurable: true, enumerable: true, writable: true });
        },
      });
    }
  }

  defLazy("bun", ["Bun"]);
  defLazy("deno", ["Deno"]);
  defLazy("wasm", ["WebAssembly"]);
  defLazy("comp", ["CompressionStream", "DecompressionStream"]);
  defLazy("opfs", ["navigator", "FileSystemHandle", "FileSystemFileHandle", "FileSystemDirectoryHandle", "FileSystemWritableFileStream"]);
  defLazy("idb", ["indexedDB", "IDBFactory", "IDBRequest", "IDBOpenDBRequest", "IDBDatabase", "IDBObjectStore", "IDBIndex", "IDBCursor", "IDBCursorWithValue", "IDBKeyRange", "IDBTransaction"]);
  defLazy("kv", ["localStorage", "sessionStorage", "Storage", "caches", "CacheStorage", "Cache", "StorageEvent"]);
  defLazy("worker", ["Worker", "MessageChannel", "MessagePort", "BroadcastChannel"]);
  defLazy("perf", ["PerformanceObserver", "PerformanceEntry", "PerformanceMark", "PerformanceMeasure"]);
})"#;

    let setup_fn = vm.eval_script(script, "<eno:lazy-globals>")?;
    vm.call(setup_fn, vm.undefined(), &[init_fn])?;
    Ok(())
}

/// Installs V8-compatible `Error.prepareStackTrace`, `Error.stackTraceLimit`, and `CallSite`
/// frames on `Error.captureStackTrace` and `Error.prototype.stack`.
fn install_v8_stack_trace_api(vm: &JsVm) -> Result<(), JsValue> {
    let script = r#"
(function () {
  if (Error.__enoV8StackInstalled) return;
  Error.__enoV8StackInstalled = true;
  if (typeof Error.stackTraceLimit !== "number") {
    Error.stackTraceLimit = 10;
  }

  const origCapture = Error.captureStackTrace;
  const origDesc = Object.getOwnPropertyDescriptor(Error.prototype, "stack");

  function parseFrameLine(line) {
    const trimmed = line.trim();
    let body = trimmed.startsWith("at ") ? trimmed.slice(3).trim() : trimmed;
    let isAsync = false;
    if (body.startsWith("async ")) {
      isAsync = true;
      body = body.slice(6).trim();
    }
    let isConstructor = false;
    if (body.startsWith("new ")) {
      isConstructor = true;
      body = body.slice(4).trim();
    }

    let fnName = null;
    let loc = body;
    const lp = body.lastIndexOf("(");
    const rp = body.endsWith(")") ? body.length - 1 : -1;
    if (lp > 0 && rp > lp) {
      fnName = body.slice(0, lp).trim() || null;
      loc = body.slice(lp + 1, rp).trim();
    } else if (body && !body.includes(":") && !body.includes("/") && !body.includes("\\")) {
      fnName = body;
      loc = "";
    }

    let file = null;
    let lineNo = null;
    let colNo = null;
    const isEval = loc.includes("eval at ");
    const isNative = loc === "<native>" || loc === "[native code]";
    if (loc && !isNative) {
      let parseLoc = loc;
      if (isEval) {
        const comma = loc.lastIndexOf(", ");
        if (comma !== -1) parseLoc = loc.slice(comma + 2).trim();
      }
      const m = /^(.*):(\d+):(\d+)$/.exec(parseLoc);
      if (m) {
        file = m[1] || null;
        lineNo = Number(m[2]);
        colNo = Number(m[3]);
      } else {
        file = parseLoc || null;
      }
    }

    let typeName = null;
    let methodName = null;
    if (fnName && fnName.includes(".")) {
      const dot = fnName.lastIndexOf(".");
      typeName = fnName.slice(0, dot) || null;
      methodName = fnName.slice(dot + 1) || null;
    }

    return {
      getThis() { return undefined; },
      getTypeName() { return typeName; },
      getFunction() { return undefined; },
      getFunctionName() { return fnName; },
      getMethodName() { return methodName; },
      getFileName() { return file; },
      getScriptNameOrSourceURL() { return file; },
      getLineNumber() { return lineNo; },
      getColumnNumber() { return colNo; },
      getEvalOrigin() { return isEval ? loc : undefined; },
      isToplevel() { return !fnName; },
      isEval() { return isEval; },
      isNative() { return isNative; },
      isConstructor() { return isConstructor; },
      isAsync() { return isAsync; },
      toString() { return body || trimmed; }
    };
  }

  function extractRawLines(raw) {
    const all = String(raw || "").split("\n");
    const frameLines = [];
    for (let i = 0; i < all.length; i++) {
      if (all[i].startsWith("    at ") || all[i].trimStart().startsWith("at ")) {
        frameLines.push(all[i]);
      }
    }
    const lim = Error.stackTraceLimit === Infinity
      ? frameLines.length
      : (typeof Error.stackTraceLimit === "number" && Number.isFinite(Error.stackTraceLimit)
        ? Math.max(0, Math.floor(Error.stackTraceLimit))
        : 0);
    return frameLines.slice(0, lim);
  }

  let preparing = false;
  function formatStack(target, rawString) {
    const frameLines = extractRawLines(rawString);
    if (!preparing && typeof Error.prepareStackTrace === "function") {
      preparing = true;
      try {
        const callsites = frameLines.map(parseFrameLine);
        return Error.prepareStackTrace(target, callsites);
      } finally {
        preparing = false;
      }
    }
    const name = target && target.name ? String(target.name) : "Error";
    const msg = target && target.message ? String(target.message) : "";
    const header = msg ? name + ": " + msg : name;
    if (frameLines.length === 0) return header + "\n";
    return header + "\n" + frameLines.join("\n") + "\n";
  }

  function enoCaptureStackTrace(targetObject, constructorOpt) {
    if (!targetObject || (typeof targetObject !== "object" && typeof targetObject !== "function")) {
      throw new TypeError("invalid_argument");
    }
    let raw = "";
    if (typeof origCapture === "function") {
      const tmp = {};
      origCapture.call(Error, tmp, constructorOpt || enoCaptureStackTrace);
      raw = String(tmp.stack || "");
    } else {
      raw = String(new Error().stack || "");
    }
    let cached;
    let computed = false;
    Object.defineProperty(targetObject, "stack", {
      configurable: true,
      enumerable: false,
      get() {
        if (!computed) {
          computed = true;
          cached = formatStack(targetObject, raw);
        }
        return cached;
      },
      set(val) {
        computed = true;
        cached = val;
      }
    });
  }

  Error.captureStackTrace = enoCaptureStackTrace;

  if (origDesc && typeof origDesc.get === "function" && origDesc.configurable) {
    Object.defineProperty(Error.prototype, "stack", {
      configurable: true,
      enumerable: origDesc.enumerable,
      get() {
        const raw = origDesc.get.call(this);
        if (!preparing && typeof Error.prepareStackTrace === "function") {
          const val = formatStack(this, raw);
          if (this !== Error.prototype) {
            Object.defineProperty(this, "stack", {
              value: val,
              writable: true,
              enumerable: false,
              configurable: true
            });
          }
          return val;
        }
        return raw;
      },
      set(val) {
        Object.defineProperty(this, "stack", {
          value: val,
          writable: true,
          enumerable: false,
          configurable: true
        });
      }
    });
  }
})();
"#;
    vm.eval_script(script, "<v8_stack_trace>").map(|_| ())
}
