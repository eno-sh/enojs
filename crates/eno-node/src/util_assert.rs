use eno_console::{ConsoleConfig, InspectOptions, build_console_object, format_with_specifiers, inspect_value};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm, ValueKind};
use std::collections::HashSet;

pub fn register_console(vm: &JsVm, cfg: ConsoleConfig) -> Result<JsValue, JsValue> {
    let console = build_console_object(vm, cfg)?;
    let obj = vm.create_object();
    vm.set(obj, "Console", vm.create_constructor("Console", 0, move |vm, _, _| {
        build_console_object(vm, cfg)
    })?)?;
    for k in vm.keys(console)? {
        vm.set(obj, &k, vm.get(console, &k)?)?;
    }
    Ok(obj)
}

pub fn register_util(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "format", 1, |vm, _, args| {
        let s = format_with_specifiers(vm, args, false, None);
        Ok(vm.string(&s))
    })?;

    vm.set_method(obj, "formatWithOptions", 2, |vm, _, args| {
        let colors = args
            .first()
            .and_then(|o| vm.get(*o, "colors").ok())
            .is_some_and(|v| v.to_bool());
        let s = if args.len() > 1 {
            format_with_specifiers(vm, &args[1..], colors, None)
        } else {
            String::new()
        };
        Ok(vm.string(&s))
    })?;

    vm.set_method(obj, "inspect", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut opts = InspectOptions::default();
        if let Some(&o) = args.get(1) {
            if o.is_object_like() {
                if let Ok(c) = vm.get(o, "colors") {
                    if !c.is_undefined() {
                        opts.colors = c.to_bool();
                    }
                }
                if let Ok(d) = vm.get(o, "depth") {
                    if d.is_null() {
                        opts.depth = usize::MAX;
                    } else if let Some(n) = d.as_f64() {
                        opts.depth = n.max(0.0) as usize;
                    }
                }
            }
        }
        Ok(vm.string(&inspect_value(vm, val, opts)))
    })?;

    vm.set_method(obj, "promisify", 1, |vm, _, args| {
        let Some(&orig_fn) = args.first() else {
            return vm.throw_type_error("promisify requires a function");
        };
        if !orig_fn.is_function() {
            return vm.throw_type_error("The 'original' argument must be of type Function");
        }
        let orig_root = orig_fn.root();
        vm.create_function("promisified", 0, move |vm, this, call_args| {
            let cap = std::rc::Rc::new(std::cell::RefCell::new(Some(vm.create_promise()?)));
            let promise = cap.borrow().as_ref().unwrap().promise();
            let cap_cb = cap.clone();
            let cb = vm.create_function("promisifyCb", 2, move |vm, _, cb_args| {
                if let Some(c) = cap_cb.borrow_mut().take() {
                    let err = cb_args.first().copied().unwrap_or_else(JsValue::undefined);
                    if !err.is_nullish() {
                        let _ = c.reject(vm, err);
                    } else {
                        let val = cb_args.get(1).copied().unwrap_or_else(JsValue::undefined);
                        let _ = c.resolve(vm, val);
                    }
                }
                Ok(vm.undefined())
            })?;
            let mut full_args = call_args.to_vec();
            full_args.push(cb);
            if let Err(e) = vm.call(orig_root.value(), this, &full_args) {
                if let Some(c) = cap.borrow_mut().take() {
                    let _ = c.reject(vm, e);
                }
            }
            Ok(promise)
        })
    })?;

    vm.set_method(obj, "callbackify", 1, |vm, _, args| {
        let Some(&orig_fn) = args.first() else {
            return vm.throw_type_error("callbackify requires a function");
        };
        if !orig_fn.is_function() {
            return vm.throw_type_error("The 'original' argument must be of type Function");
        }
        let orig_root = orig_fn.root();
        vm.create_function("callbackified", 0, move |vm, this, call_args| {
            let Some(&cb) = call_args.last() else {
                return vm.throw_type_error("Last argument must be a callback");
            };
            if !cb.is_function() {
                return vm.throw_type_error("Last argument must be a callback");
            }
            let promise = vm.call(orig_root.value(), this, &call_args[..call_args.len() - 1])?;
            let then_fn = vm.get(promise, "then")?;
            let cb_ok = cb.root();
            let cb_err = cb.root();
            let on_ok = vm.create_function("onFulfilled", 1, move |vm, _, a| {
                let val = a.first().copied().unwrap_or_else(JsValue::undefined);
                vm.call(cb_ok.value(), vm.undefined(), &[vm.null(), val])
            })?;
            let on_err = vm.create_function("onRejected", 1, move |vm, _, a| {
                let err = a.first().copied().unwrap_or_else(JsValue::undefined);
                vm.call(cb_err.value(), vm.undefined(), &[err])
            })?;
            vm.call(then_fn, promise, &[on_ok, on_err])?;
            Ok(vm.undefined())
        })
    })?;

    vm.set_method(obj, "deprecate", 2, |_vm, _, args| {
        Ok(args.first().copied().unwrap_or_else(JsValue::undefined))
    })?;

    vm.set_method(obj, "isDeepStrictEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashSet::new();
        Ok(vm.bool(deep_equal(vm, a, b, true, &mut seen)))
    })?;

    vm.set(obj, "types", register_util_types(vm)?)?;

    let g = vm.global();
    if let Ok(te) = vm.get(g, "TextEncoder") {
        vm.set(obj, "TextEncoder", te)?;
    }
    if let Ok(td) = vm.get(g, "TextDecoder") {
        vm.set(obj, "TextDecoder", td)?;
    }

    vm.set_method(obj, "stripVTControlCharacters", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return vm.throw_type_error("The \"str\" argument must be of type string");
        };
        if !val.is_string() {
            return vm.throw_type_error("The \"str\" argument must be of type string");
        }
        let s = vm.to_utf8(val)?;
        Ok(vm.string(&strip_vt_control_chars(&s)))
    })?;

    vm.set_method(obj, "parseEnv", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return vm.throw_type_error("The \"content\" argument must be of type string");
        };
        let s = vm.to_utf8(val)?;
        parse_dotenv_into_object(vm, &s)
    })?;

    vm.set_method(obj, "styleText", 2, |vm, _, args| {
        let fmt_arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let text_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let text = vm.to_utf8(text_val)?;
        let styled = apply_style_text(vm, fmt_arg, &text);
        Ok(vm.string(&styled))
    })?;

    let debuglog_fn = vm.create_function("debuglog", 1, |vm, _, args| {
        let section = args
            .first()
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let enabled = std::env::var("NODE_DEBUG")
            .ok()
            .is_some_and(|env_val| {
                env_val
                    .split(',')
                    .map(str::trim)
                    .any(|p| p.eq_ignore_ascii_case(&section) || p == "*")
            });
        let sec_log = section.clone();
        let log_fn = vm.create_function("debug", 0, move |vm, _, log_args| {
            if enabled {
                let msg = format_with_specifiers(vm, log_args, false, None);
                eprintln!("{sec_log} {}: {msg}", std::process::id());
            }
            Ok(vm.undefined())
        })?;
        vm.set(log_fn, "enabled", vm.bool(enabled))?;
        if let Some(&cb) = args.get(1).filter(|v| v.is_function()) {
            let _ = vm.call(cb, vm.undefined(), &[log_fn]);
        }
        Ok(log_fn)
    })?;
    vm.set(obj, "debuglog", debuglog_fn)?;
    vm.set(obj, "debug", debuglog_fn)?;

    let helpers = vm.eval_script(
        r#"(function () {
  function inherits(ctor, superCtor) {
    if (ctor == null || superCtor == null) throw new TypeError("inherits requires constructors");
    ctor.super_ = superCtor;
    Object.setPrototypeOf(ctor.prototype, superCtor.prototype);
  }
  function parseArgs(config = {}) {
    const argv = Array.isArray(config.args) ? config.args.slice() : (globalThis.process?.argv?.slice(2) || []);
    const options = config.options || {};
    const strict = config.strict !== undefined ? Boolean(config.strict) : true;
    const allowPositionals = config.allowPositionals !== undefined ? Boolean(config.allowPositionals) : !strict;
    const allowNegative = Boolean(config.allowNegative);
    const values = Object.create(null);
    const positionals = [];
    const tokens = [];
    const shortMap = new Map();
    for (const [name, spec] of Object.entries(options)) {
      if (spec && spec.short) shortMap.set(spec.short, name);
      if (spec && spec.default !== undefined) {
        values[name] = Array.isArray(spec.default) ? spec.default.slice() : spec.default;
      }
    }
    const pushVal = (name, spec, val) => {
      if (spec && spec.multiple) {
        if (!Array.isArray(values[name])) values[name] = [];
        values[name].push(val);
      } else {
        values[name] = val;
      }
    };
    let i = 0;
    while (i < argv.length) {
      const arg = argv[i];
      if (arg === "--") {
        tokens.push({ kind: "option-terminator", index: i });
        i++;
        while (i < argv.length) {
          if (!allowPositionals && strict) throw new TypeError("Unexpected positional: " + argv[i]);
          positionals.push(argv[i]);
          tokens.push({ kind: "positional", index: i, value: argv[i] });
          i++;
        }
        break;
      }
      if (arg.startsWith("--") && arg.length > 2) {
        const eq = arg.indexOf("=");
        let rawName = eq >= 0 ? arg.slice(2, eq) : arg.slice(2);
        let inlineVal = eq >= 0 ? arg.slice(eq + 1) : undefined;
        let isNeg = false;
        if (allowNegative && rawName.startsWith("no-") && !options[rawName] && options[rawName.slice(3)]?.type === "boolean") {
          rawName = rawName.slice(3);
          isNeg = true;
        }
        const spec = options[rawName];
        if (!spec && strict) throw new TypeError("Unknown option --" + rawName);
        if (spec && spec.type === "string") {
          const v = inlineVal !== undefined ? inlineVal : argv[++i];
          if (v === undefined && strict) throw new TypeError("Option --" + rawName + " requires an argument");
          pushVal(rawName, spec, v ?? "");
          tokens.push({ kind: "option", index: i, name: rawName, rawName: "--" + rawName, value: v, inlineValue: inlineVal !== undefined });
        } else {
          const val = isNeg ? false : (inlineVal !== undefined ? inlineVal : true);
          pushVal(rawName, spec, val);
          tokens.push({ kind: "option", index: i, name: rawName, rawName: "--" + rawName, value: undefined, inlineValue: false });
        }
        i++;
        continue;
      }
      if (arg.startsWith("-") && arg.length > 1) {
        for (let k = 1; k < arg.length; k++) {
          const ch = arg[k];
          const longName = shortMap.get(ch) || ch;
          const spec = options[longName];
          if (!spec && !shortMap.has(ch) && strict) throw new TypeError("Unknown option -" + ch);
          if (spec && spec.type === "string") {
            let v;
            if (k + 1 < arg.length) { v = arg.slice(k + 1); k = arg.length; }
            else { v = argv[++i]; }
            if (v === undefined && strict) throw new TypeError("Option -" + ch + " requires an argument");
            pushVal(longName, spec, v ?? "");
            tokens.push({ kind: "option", index: i, name: longName, rawName: "-" + ch, value: v });
          } else {
            pushVal(longName, spec, true);
            tokens.push({ kind: "option", index: i, name: longName, rawName: "-" + ch, value: undefined });
          }
        }
        i++;
        continue;
      }
      if (!allowPositionals && strict) throw new TypeError("Unexpected argument: " + arg);
      positionals.push(arg);
      tokens.push({ kind: "positional", index: i, value: arg });
      i++;
    }
    return config.tokens ? { values, positionals, tokens } : { values, positionals };
  }
  return { inherits, parseArgs };
})()"#,
        "<util_parseArgs>",
    )?;
    vm.set(obj, "inherits", vm.get(helpers, "inherits")?)?;
    vm.set(obj, "parseArgs", vm.get(helpers, "parseArgs")?)?;

    Ok(obj)
}

fn object_to_string_tag(vm: &JsVm, val: JsValue) -> Result<Option<String>, JsValue> {
    let g = vm.global();
    let obj_ctor = vm.get(g, "Object")?;
    let proto = vm.get(obj_ctor, "prototype")?;
    let to_str = vm.get(proto, "toString")?;
    let res = vm.call(to_str, val, &[])?;
    Ok(res.as_string())
}

/// Registers `node:util/types` type-checking predicates.
pub fn register_util_types(vm: &JsVm) -> Result<JsValue, JsValue> {
    let types = vm.create_object();

    vm.set_method(types, "isUint8Array", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return Ok(vm.bool(false));
        };
        if val.kind() != ValueKind::TypedArray {
            return Ok(vm.bool(false));
        }
        Ok(vm.bool(object_to_string_tag(vm, val)?.as_deref() == Some("[object Uint8Array]")))
    })?;
    vm.set_method(types, "isTypedArray", 1, |vm, _, args| {
        Ok(vm.bool(args.first().is_some_and(|v| v.kind() == ValueKind::TypedArray)))
    })?;
    vm.set_method(types, "isArrayBuffer", 1, |vm, _, args| {
        Ok(vm.bool(args.first().is_some_and(|v| v.kind() == ValueKind::ArrayBuffer)))
    })?;
    vm.set_method(types, "isAnyArrayBuffer", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return Ok(vm.bool(false));
        };
        Ok(vm.bool(
            val.kind() == ValueKind::ArrayBuffer
                || object_to_string_tag(vm, val)?.as_deref() == Some("[object SharedArrayBuffer]"),
        ))
    })?;
    vm.set_method(types, "isArrayBufferView", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return Ok(vm.bool(false));
        };
        let g = vm.global();
        let ab_ctor = vm.get(g, "ArrayBuffer")?;
        let is_view = vm.get(ab_ctor, "isView")?;
        let res = vm.call(is_view, ab_ctor, &[val])?;
        Ok(vm.bool(res.to_bool()))
    })?;
    vm.set_method(types, "isPromise", 1, |vm, _, args| {
        Ok(vm.bool(args.first().is_some_and(|v| v.kind() == ValueKind::Promise)))
    })?;
    vm.set_method(types, "isNativeError", 1, |vm, _, args| {
        Ok(vm.bool(args.first().is_some_and(|v| v.kind() == ValueKind::Error)))
    })?;
    vm.set_method(types, "isProxy", 1, |vm, _, _args| Ok(vm.bool(false)))?;
    vm.set_method(types, "isExternal", 1, |vm, _, _args| Ok(vm.bool(false)))?;

    for &(fn_name, tag_name) in &[
        ("isDate", "[object Date]"),
        ("isRegExp", "[object RegExp]"),
        ("isMap", "[object Map]"),
        ("isSet", "[object Set]"),
        ("isWeakMap", "[object WeakMap]"),
        ("isWeakSet", "[object WeakSet]"),
        ("isAsyncFunction", "[object AsyncFunction]"),
        ("isGeneratorFunction", "[object GeneratorFunction]"),
        ("isGeneratorObject", "[object Generator]"),
        ("isArgumentsObject", "[object Arguments]"),
        ("isDataView", "[object DataView]"),
        ("isSharedArrayBuffer", "[object SharedArrayBuffer]"),
        ("isInt8Array", "[object Int8Array]"),
        ("isUint8ClampedArray", "[object Uint8ClampedArray]"),
        ("isInt16Array", "[object Int16Array]"),
        ("isUint16Array", "[object Uint16Array]"),
        ("isInt32Array", "[object Int32Array]"),
        ("isUint32Array", "[object Uint32Array]"),
        ("isFloat32Array", "[object Float32Array]"),
        ("isFloat64Array", "[object Float64Array]"),
        ("isBigInt64Array", "[object BigInt64Array]"),
        ("isBigUint64Array", "[object BigUint64Array]"),
        ("isMapIterator", "[object Map Iterator]"),
        ("isSetIterator", "[object Set Iterator]"),
        ("isModuleNamespaceObject", "[object Module]"),
    ] {
        vm.set_method(types, fn_name, 1, move |vm, _, args| {
            let Some(&val) = args.first() else {
                return Ok(vm.bool(false));
            };
            Ok(vm.bool(object_to_string_tag(vm, val)?.as_deref() == Some(tag_name)))
        })?;
    }

    for &(fn_name, tag_name) in &[
        ("isBooleanObject", "[object Boolean]"),
        ("isNumberObject", "[object Number]"),
        ("isStringObject", "[object String]"),
        ("isSymbolObject", "[object Symbol]"),
        ("isBigIntObject", "[object BigInt]"),
    ] {
        vm.set_method(types, fn_name, 1, move |vm, _, args| {
            let Some(&val) = args.first() else {
                return Ok(vm.bool(false));
            };
            Ok(vm.bool(
                val.is_object_like() && object_to_string_tag(vm, val)?.as_deref() == Some(tag_name),
            ))
        })?;
    }

    vm.set_method(types, "isBoxedPrimitive", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return Ok(vm.bool(false));
        };
        if !val.is_object_like() {
            return Ok(vm.bool(false));
        }
        let tag = object_to_string_tag(vm, val)?;
        Ok(vm.bool(matches!(
            tag.as_deref(),
            Some(
                "[object Boolean]"
                    | "[object Number]"
                    | "[object String]"
                    | "[object Symbol]"
                    | "[object BigInt]"
            )
        )))
    })?;

    Ok(types)
}

pub fn register_assert(vm: &JsVm, default_strict: bool) -> Result<JsValue, JsValue> {
    let assert_error_ctor = vm.create_constructor("AssertionError", 1, |vm, this, args| {
        let msg = if let Some(&opts) = args.first() {
            if opts.is_object_like() {
                let m = vm.get(opts, "message")?;
                if !m.is_undefined() {
                    vm.to_utf8(m)?
                } else {
                    let act = vm.get(opts, "actual").ok().unwrap_or_else(JsValue::undefined);
                    let exp = vm.get(opts, "expected").ok().unwrap_or_else(JsValue::undefined);
                    let op = vm.get(opts, "operator").ok().and_then(|v| v.as_string()).unwrap_or_else(|| "==".to_string());
                    format!(
                        "{} {op} {}",
                        inspect_value(vm, act, InspectOptions::default()),
                        inspect_value(vm, exp, InspectOptions::default())
                    )
                }
            } else {
                vm.to_utf8(opts)?
            }
        } else {
            "Assertion failed".to_string()
        };
        let err = vm.create_error(ErrorKind::Error, &msg, Some("ERR_ASSERTION"));
        vm.set_str(err, "name", "AssertionError")?;
        if let Some(&opts) = args.first() {
            if opts.is_object_like() {
                for k in ["actual", "expected", "operator"] {
                    if let Ok(v) = vm.get(opts, k) {
                        let _ = vm.set(err, k, v);
                    }
                }
            }
        }
        let _ = this;
        Ok(err)
    })?;

    let ok_fn = vm.create_function("ok", 1, |vm, _, args| {
        let passed = args.first().is_some_and(|v| v.to_bool());
        if !passed {
            let msg = args
                .get(1)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| "The expression evaluated to a falsy value".to_string());
            return vm.throw_code_error("ERR_ASSERTION", &msg);
        }
        Ok(vm.undefined())
    })?;

    let assert_fn = vm.create_function("assert", 1, move |vm, _, args| {
        vm.call(ok_fn, vm.undefined(), args)
    })?;
    vm.set(assert_fn, "ok", ok_fn)?;
    vm.set(assert_fn, "AssertionError", assert_error_ctor)?;

    let strict_eq = vm.create_function("strictEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if !js_strict_equals(vm, a, b) {
            let msg = args
                .get(2)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| {
                    format!(
                        "Expected strictly equal:\n+ actual - expected\n+ {}\n- {}",
                        inspect_value(vm, a, InspectOptions::default()),
                        inspect_value(vm, b, InspectOptions::default()),
                    )
                });
            return vm.throw_code_error("ERR_ASSERTION", &msg);
        }
        Ok(vm.undefined())
    })?;

    let not_strict_eq = vm.create_function("notStrictEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if js_strict_equals(vm, a, b) {
            let msg = args
                .get(2)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| "Expected values to be strictly unequal".to_string());
            return vm.throw_code_error("ERR_ASSERTION", &msg);
        }
        Ok(vm.undefined())
    })?;

    let deep_strict_eq = vm.create_function("deepStrictEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashSet::new();
        if !deep_equal(vm, a, b, true, &mut seen) {
            let msg = args
                .get(2)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| {
                    format!(
                        "Expected deep strict equality:\n+ {}\n- {}",
                        inspect_value(vm, a, InspectOptions::default()),
                        inspect_value(vm, b, InspectOptions::default()),
                    )
                });
            return vm.throw_code_error("ERR_ASSERTION", &msg);
        }
        Ok(vm.undefined())
    })?;

    let not_deep_strict_eq = vm.create_function("notDeepStrictEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashSet::new();
        if deep_equal(vm, a, b, true, &mut seen) {
            return vm.throw_code_error("ERR_ASSERTION", "Expected values to be not deep-strictly equal");
        }
        Ok(vm.undefined())
    })?;

    let deep_loose_eq = vm.create_function("deepEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashSet::new();
        if !deep_equal(vm, a, b, false, &mut seen) {
            return vm.throw_code_error("ERR_ASSERTION", "Expected values to be deeply equal");
        }
        Ok(vm.undefined())
    })?;

    let not_deep_loose_eq = vm.create_function("notDeepEqual", 2, |vm, _, args| {
        let a = args.first().copied().unwrap_or_else(JsValue::undefined);
        let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashSet::new();
        if deep_equal(vm, a, b, false, &mut seen) {
            return vm.throw_code_error("ERR_ASSERTION", "Expected values to be not deeply equal");
        }
        Ok(vm.undefined())
    })?;

    vm.set(assert_fn, "strictEqual", strict_eq)?;
    vm.set(assert_fn, "notStrictEqual", not_strict_eq)?;
    vm.set(assert_fn, "deepStrictEqual", deep_strict_eq)?;
    vm.set(assert_fn, "notDeepStrictEqual", not_deep_strict_eq)?;
    vm.set(assert_fn, "equal", if default_strict { strict_eq } else {
        vm.create_function("equal", 2, |vm, _, args| {
            let a = args.first().copied().unwrap_or_else(JsValue::undefined);
            let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            if !js_loose_equals(vm, a, b) {
                return vm.throw_code_error("ERR_ASSERTION", "Expected values to be equal");
            }
            Ok(vm.undefined())
        })?
    })?;
    vm.set(assert_fn, "notEqual", if default_strict { not_strict_eq } else {
        vm.create_function("notEqual", 2, |vm, _, args| {
            let a = args.first().copied().unwrap_or_else(JsValue::undefined);
            let b = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            if js_loose_equals(vm, a, b) {
                return vm.throw_code_error("ERR_ASSERTION", "Expected values not to be equal");
            }
            Ok(vm.undefined())
        })?
    })?;
    vm.set(assert_fn, "deepEqual", if default_strict { deep_strict_eq } else { deep_loose_eq })?;
    vm.set(assert_fn, "notDeepEqual", if default_strict { not_deep_strict_eq } else { not_deep_loose_eq })?;

    vm.set_method(assert_fn, "throws", 1, |vm, _, args| {
        let Some(&block) = args.first() else {
            return vm.throw_type_error("assert.throws requires a function");
        };
        match vm.call(block, vm.undefined(), &[]) {
            Ok(_) => vm.throw_code_error("ERR_ASSERTION", "Missing expected exception"),
            Err(err) => {
                if let Some(&matcher) = args.get(1) {
                    if !matches_error(vm, err, matcher)? {
                        return vm.throw_code_error("ERR_ASSERTION", "Thrown error did not match expectation");
                    }
                }
                Ok(vm.undefined())
            }
        }
    })?;

    vm.set_method(assert_fn, "doesNotThrow", 1, |vm, _, args| {
        let Some(&block) = args.first() else {
            return vm.throw_type_error("assert.doesNotThrow requires a function");
        };
        if let Err(err) = vm.call(block, vm.undefined(), &[]) {
            return vm.throw_code_error("ERR_ASSERTION", &format!("Got unwanted exception: {}", vm.format_error(err)));
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(assert_fn, "rejects", 1, |vm, _, args| {
        let Some(&target) = args.first() else {
            return vm.throw_type_error("assert.rejects requires a Promise or async fn");
        };
        let promise = if target.is_function() {
            match vm.call(target, vm.undefined(), &[]) {
                Ok(p) => p,
                Err(err) => {
                    let cap = vm.create_promise()?;
                    let p = cap.promise();
                    let _ = cap.resolve(vm, vm.undefined());
                    let _ = err;
                    return Ok(p);
                }
            }
        } else {
            target
        };
        let matcher = args.get(1).copied().map(|v| v.root());
        let cap = vm.create_promise()?;
        let cap_rc = std::rc::Rc::new(std::cell::RefCell::new(Some(cap)));
        let out_p = cap_rc.borrow().as_ref().unwrap().promise();

        let cap_ok = cap_rc.clone();
        let on_ok = vm.create_function("rejectsUnexpectedResolve", 1, move |vm, _, _| {
            if let Some(c) = cap_ok.borrow_mut().take() {
                let err = vm.create_error(ErrorKind::Error, "Missing expected rejection", Some("ERR_ASSERTION"));
                let _ = c.reject(vm, err);
            }
            Ok(vm.undefined())
        })?;
        let cap_err = cap_rc;
        let on_err = vm.create_function("rejectsExpectedReject", 1, move |vm, _, a| {
            if let Some(c) = cap_err.borrow_mut().take() {
                let err = a.first().copied().unwrap_or_else(JsValue::undefined);
                if let Some(m) = &matcher {
                    match matches_error(vm, err, m.value()) {
                        Ok(true) => {
                            let _ = c.resolve(vm, vm.undefined());
                        }
                        _ => {
                            let ae = vm.create_error(ErrorKind::Error, "Rejected error did not match expectation", Some("ERR_ASSERTION"));
                            let _ = c.reject(vm, ae);
                        }
                    }
                } else {
                    let _ = c.resolve(vm, vm.undefined());
                }
            }
            Ok(vm.undefined())
        })?;
        let then_fn = vm.get(promise, "then")?;
        vm.call(then_fn, promise, &[on_ok, on_err])?;
        Ok(out_p)
    })?;

    vm.set_method(assert_fn, "doesNotReject", 1, |vm, _, args| {
        let Some(&target) = args.first() else {
            return vm.throw_type_error("assert.doesNotReject requires a Promise or async fn");
        };
        let promise = if target.is_function() {
            vm.call(target, vm.undefined(), &[])?
        } else {
            target
        };
        let cap = vm.create_promise()?;
        let cap_rc = std::rc::Rc::new(std::cell::RefCell::new(Some(cap)));
        let out_p = cap_rc.borrow().as_ref().unwrap().promise();
        let cap_ok = cap_rc.clone();
        let on_ok = vm.create_function("dnrOk", 1, move |vm, _, _| {
            if let Some(c) = cap_ok.borrow_mut().take() {
                let _ = c.resolve(vm, vm.undefined());
            }
            Ok(vm.undefined())
        })?;
        let cap_err = cap_rc;
        let on_err = vm.create_function("dnrErr", 1, move |vm, _, a| {
            if let Some(c) = cap_err.borrow_mut().take() {
                let e = a.first().copied().unwrap_or_else(JsValue::undefined);
                let _ = c.reject(vm, e);
            }
            Ok(vm.undefined())
        })?;
        let then_fn = vm.get(promise, "then")?;
        vm.call(then_fn, promise, &[on_ok, on_err])?;
        Ok(out_p)
    })?;

    vm.set_method(assert_fn, "fail", 0, |vm, _, args| {
        let msg = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| "Failed".to_string());
        vm.throw_code_error("ERR_ASSERTION", &msg)
    })?;

    vm.set_method(assert_fn, "ifError", 1, |vm, _, args| {
        let err = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !err.is_nullish() {
            return Err(err);
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(assert_fn, "match", 2, |vm, _, args| {
        let s = vm.to_utf8(args[0])?;
        let re_fn = vm.get(args[1], "test")?;
        if !vm.call(re_fn, args[1], &[vm.string(&s)])?.to_bool() {
            return vm.throw_code_error("ERR_ASSERTION", "String did not match regular expression");
        }
        Ok(vm.undefined())
    })?;

    if !default_strict {
        let strict_ver = register_assert(vm, true)?;
        vm.set(assert_fn, "strict", strict_ver)?;
    }

    Ok(assert_fn)
}

fn matches_error(vm: &JsVm, err: JsValue, matcher: JsValue) -> Result<bool, JsValue> {
    if matcher.is_function() {
        if vm.instance_of(err, matcher).unwrap_or(false) {
            return Ok(true);
        }
        let r = vm.call(matcher, vm.undefined(), &[err]);
        return Ok(r.map(|v| v.to_bool()).unwrap_or(false));
    }
    if matcher.is_object_like() {
        if let Ok(test_fn) = vm.get(matcher, "test") {
            if test_fn.is_function() {
                let s = vm.format_error(err);
                return Ok(vm.call(test_fn, matcher, &[vm.string(&s)])?.to_bool());
            }
        }
        for k in vm.keys(matcher)? {
            let exp = vm.get(matcher, &k)?;
            let act = vm.get(err, &k).unwrap_or_else(|_| JsValue::undefined());
            let mut seen = HashSet::new();
            if !deep_equal(vm, act, exp, true, &mut seen) {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(err == matcher)
}

fn js_strict_equals(vm: &JsVm, a: JsValue, b: JsValue) -> bool {
    if a == b {
        return true;
    }
    if a.is_number() && b.is_number() {
        let da = a.as_f64().unwrap_or(f64::NAN);
        let db = b.as_f64().unwrap_or(f64::NAN);
        if da.is_nan() && db.is_nan() {
            return true;
        }
        return da.to_bits() == db.to_bits();
    }
    if a.kind() == ValueKind::String && b.kind() == ValueKind::String {
        return a.as_string() == b.as_string();
    }
    if a.kind() == ValueKind::BigInt && b.kind() == ValueKind::BigInt {
        return vm.to_utf8(a).ok() == vm.to_utf8(b).ok();
    }
    false
}

fn js_loose_equals(vm: &JsVm, a: JsValue, b: JsValue) -> bool {
    if js_strict_equals(vm, a, b) {
        return true;
    }
    if a.is_nullish() && b.is_nullish() {
        return true;
    }
    if a.is_number() && b.is_number() {
        return a.as_f64() == b.as_f64();
    }
    !a.is_object_like() && !b.is_object_like() && vm.to_utf8(a).ok() == vm.to_utf8(b).ok()
}

pub fn deep_equal(
    vm: &JsVm,
    a: JsValue,
    b: JsValue,
    strict: bool,
    seen: &mut HashSet<(u64, u64)>,
) -> bool {
    if js_strict_equals(vm, a, b) {
        return true;
    }
    if a.is_number() && b.is_number() {
        let da = a.as_f64().unwrap_or(f64::NAN);
        let db = b.as_f64().unwrap_or(f64::NAN);
        if da.is_nan() && db.is_nan() {
            return true;
        }
        return if strict {
            da.to_bits() == db.to_bits()
        } else {
            da == db
        };
    }
    if !strict && (!a.is_object_like() || !b.is_object_like()) {
        return js_loose_equals(vm, a, b);
    }
    if a.kind() != b.kind() {
        return false;
    }
    if !a.is_object_like() {
        return false;
    }

    let pair = (a.raw_bits(), b.raw_bits());
    if seen.contains(&pair) {
        return true;
    }
    seen.insert(pair);

    let eq = match a.kind() {
        ValueKind::TypedArray | ValueKind::ArrayBuffer => {
            vm.extract_bytes(a) == vm.extract_bytes(b)
        }
        ValueKind::Array => {
            let la = vm.array_len(a).unwrap_or(0);
            let lb = vm.array_len(b).unwrap_or(0);
            la == lb
                && (0..la).all(|i| {
                    let va = vm.get_index(a, i as u32).unwrap_or_else(|_| JsValue::undefined());
                    let vb = vm.get_index(b, i as u32).unwrap_or_else(|_| JsValue::undefined());
                    deep_equal(vm, va, vb, strict, seen)
                })
        }
        _ => {
            let ka = vm.keys(a).unwrap_or_default();
            let kb = vm.keys(b).unwrap_or_default();
            ka.len() == kb.len()
                && ka.iter().all(|k| {
                    kb.contains(k)
                        && vm.get(a, k).is_ok_and(|va| {
                            vm.get(b, k)
                                .is_ok_and(|vb| deep_equal(vm, va, vb, strict, seen))
                        })
                })
        }
    };
    seen.remove(&pair);
    eq
}

pub fn register_module(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let builtins: Vec<JsValue> = runtime_host(vm)
        .map(|h| h.builtin_specifiers())
        .unwrap_or_default()
        .into_iter()
        .map(|s| vm.string(&s))
        .collect();
    vm.set(obj, "builtinModules", vm.create_array(&builtins))?;

    vm.set_method(obj, "isBuiltin", 1, |vm, _, args| {
        let Some(spec) = args.first().and_then(|v| v.as_string()) else {
            return Ok(vm.bool(false));
        };
        let found = runtime_host(vm).is_some_and(|h| {
            h.builtin_specifiers()
                .iter()
                .any(|s| s == &spec || s.strip_prefix("node:") == Some(spec.as_str()))
        });
        Ok(vm.bool(found))
    })?;

    vm.set_method(obj, "createRequire", 1, |vm, _, args| {
        let base_arg = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."))
                    .join("index.js")
                    .to_string_lossy()
                    .into_owned()
            });
        let parent_dir = if let Some(stripped) = base_arg.strip_prefix("file://") {
            std::path::Path::new(stripped)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".to_string())
        } else {
            std::path::Path::new(&base_arg)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| ".".to_string())
        };
        eno_ext::create_require_function(vm, parent_dir)
    })?;

    let builtin_arr = vm.get(obj, "builtinModules")?;
    let is_builtin_fn = vm.get(obj, "isBuiltin")?;
    let create_req_fn = vm.get(obj, "createRequire")?;

    let module_ctor = vm.create_constructor("Module", 2, |vm, this, args| {
        let id = args
            .first()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let path_s = std::path::Path::new(&id)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        vm.set_str(this, "id", &id)?;
        vm.set_str(this, "path", &path_s)?;
        vm.set(this, "exports", vm.create_object())?;
        vm.set(this, "parent", args.get(1).copied().unwrap_or_else(|| vm.null()))?;
        vm.set_str(this, "filename", &id)?;
        vm.set(this, "loaded", vm.bool(false))?;
        vm.set(this, "children", vm.create_array(&[]))?;
        Ok(this)
    })?;
    let module_proto = vm.get(module_ctor, "prototype")?;
    vm.set_method(module_proto, "require", 1, |vm, this, args| {
        let spec = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let parent_dir = vm
            .get(this, "path")
            .ok()
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."))
                    .to_string_lossy()
                    .into_owned()
            });
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        host.require_module(&parent_dir, &spec)
    })?;

    vm.set(module_ctor, "builtinModules", builtin_arr)?;
    vm.set(module_ctor, "isBuiltin", is_builtin_fn)?;
    vm.set(module_ctor, "createRequire", create_req_fn)?;
    vm.set(module_ctor, "_cache", vm.create_object())?;
    vm.set(module_ctor, "globalPaths", vm.create_array(&[]))?;
    let exts = vm.create_object();
    vm.set_method(exts, ".node", 2, |vm, _, args| {
        let Some(&m_obj) = args.first() else {
            return vm.throw_type_error("Module._extensions['.node'] requires (module, filename)");
        };
        let fname = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        crate::napi::load_napi_module(vm, m_obj, &fname)
    })?;
    vm.set(module_ctor, "_extensions", exts)?;
    vm.set_method(module_ctor, "_nodeModulePaths", 1, |vm, _, args| {
        let from = args
            .first()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| ".".to_string());
        let mut list = Vec::new();
        let mut cur = Some(std::path::PathBuf::from(from));
        while let Some(dir) = cur {
            if dir.file_name().and_then(|n| n.to_str()) != Some("node_modules") {
                list.push(vm.string(&dir.join("node_modules").to_string_lossy()));
            }
            cur = dir.parent().map(std::path::Path::to_path_buf);
        }
        Ok(vm.create_array(&list))
    })?;
    vm.set_method(module_ctor, "_resolveFilename", 2, |vm, _, args| {
        let req = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        if std::path::Path::new(&req).is_absolute() {
            return Ok(vm.string(&req));
        }
        let parent_dir = args
            .get(1)
            .and_then(|p| vm.get(*p, "filename").ok())
            .and_then(|v| v.as_string())
            .and_then(|s| std::path::Path::new(&s).parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
            });
        Ok(vm.string(&parent_dir.join(&req).to_string_lossy()))
    })?;

    vm.set_method(obj, "register", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "syncBuiltinESMExports", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "stripTypeScriptTypes", 1, |vm, _, args| {
        let Some(&code_val) = args.first().filter(|v| v.is_string()) else {
            let err = vm.create_error(
                ErrorKind::TypeError,
                "The \"code\" argument must be of type string",
                None,
            );
            let _ = vm.set_str(err, "code", "ERR_INVALID_ARG_TYPE");
            return Err(err);
        };
        let code = vm.to_utf8(code_val)?;
        let mut mode = eno_ext::ts::StripMode::Strip;
        let mut source_url: Option<String> = None;
        if let Some(&opts) = args.get(1).filter(|v| !v.is_undefined()) {
            if !opts.is_object_like() {
                return vm.throw_type_error("The \"options\" argument must be of type object");
            }
            if let Ok(m) = vm.get(opts, "mode") {
                if !m.is_undefined() {
                    let ms = vm.to_utf8(m)?;
                    mode = match ms.as_str() {
                        "strip" => eno_ext::ts::StripMode::Strip,
                        "transform" => eno_ext::ts::StripMode::Transform,
                        _ => {
                            let err = vm.create_error(
                                ErrorKind::TypeError,
                                &format!("Invalid mode '{ms}'"),
                                None,
                            );
                            let _ = vm.set_str(err, "code", "ERR_INVALID_ARG_VALUE");
                            return Err(err);
                        }
                    };
                }
            }
            if let Ok(u) = vm.get(opts, "sourceUrl") {
                if !u.is_undefined() {
                    source_url = Some(vm.to_utf8(u)?);
                }
            }
        }
        let mut out = eno_ext::ts::strip_typescript_types(&code, mode).map_err(|msg| {
            let err = vm.create_error(ErrorKind::SyntaxError, &msg, None);
            let _ = vm.set_str(err, "code", "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX");
            err
        })?;
        if let Some(url) = source_url {
            out.push_str("\n//# sourceURL=");
            out.push_str(&url);
        }
        Ok(vm.string(&out))
    })?;
    vm.set(module_ctor, "register", vm.get(obj, "register")?)?;
    vm.set(module_ctor, "syncBuiltinESMExports", vm.get(obj, "syncBuiltinESMExports")?)?;
    vm.set(module_ctor, "stripTypeScriptTypes", vm.get(obj, "stripTypeScriptTypes")?)?;

    vm.set(obj, "Module", module_ctor)?;

    Ok(obj)
}

pub fn register_timers(vm: &JsVm, promises_only: bool) -> Result<JsValue, JsValue> {
    let g = vm.global();
    let obj = vm.create_object();
    if !promises_only {
        for name in [
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "setImmediate",
            "clearImmediate",
        ] {
            if let Ok(v) = vm.get(g, name) {
                vm.set(obj, name, v)?;
            }
        }
        let promises_ns = register_timers(vm, true)?;
        vm.set(obj, "promises", promises_ns)?;
        return Ok(obj);
    }

    vm.set_method(obj, "setTimeout", 0, |vm, _, args| {
        let ms = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0u64, |n| n.max(0.0) as u64);
        let ret_val = args.get(1).copied().unwrap_or_else(JsValue::undefined).root();
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            host_c.release_handle(h);
            let _ = cap.resolve(&vm_c, ret_val.value());
            vm_c.drain_microtasks();
        }));
        Ok(p)
    })?;

    vm.set_method(obj, "setImmediate", 0, |vm, _, args| {
        let ret_val = args.first().copied().unwrap_or_else(JsValue::undefined).root();
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            tokio::task::yield_now().await;
            host_c.release_handle(h);
            let _ = cap.resolve(&vm_c, ret_val.value());
            vm_c.drain_microtasks();
        }));
        Ok(p)
    })?;

    Ok(obj)
}

fn strip_vt_control_chars(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // CSI (ESC [) / OSC (ESC ]) / ESC sequences
        if b == 0x1B && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'[' {
                i += 2;
                while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            } else if next == b']' || next == b'P' || next == b'_' || next == b'^' {
                i += 2;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
                continue;
            } else {
                i += 2;
                continue;
            }
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_dotenv_into_object(vm: &JsVm, content: &str) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let lines: Vec<&str> = content.split('\n').collect();
    let mut idx = 0;
    while idx < lines.len() {
        let mut line = lines[idx].trim_end_matches('\r').trim();
        idx += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export") {
            if rest.starts_with(char::is_whitespace) {
                line = rest.trim_start();
            }
        }
        let Some((raw_k, raw_v)) = line.split_once('=') else {
            continue;
        };
        let key = raw_k.trim();
        if key.is_empty() {
            continue;
        }
        let v_trim = raw_v.trim_start();
        let value = if let Some(first) = v_trim.chars().next() {
            if first == '"' || first == '\'' || first == '`' {
                let mut collected = String::new();
                let mut rest = &v_trim[first.len_utf8()..];
                loop {
                    if let Some(end_pos) = rest.find(first) {
                        collected.push_str(&rest[..end_pos]);
                        break;
                    }
                    collected.push_str(rest);
                    if idx >= lines.len() {
                        break;
                    }
                    collected.push('\n');
                    rest = lines[idx].trim_end_matches('\r');
                    idx += 1;
                }
                if first == '"' {
                    collected
                        .replace("\\n", "\n")
                        .replace("\\r", "\r")
                        .replace("\\t", "\t")
                } else {
                    collected
                }
            } else {
                let no_comment = v_trim.split(" #").next().unwrap_or(v_trim);
                let no_comment = if let Some(p) = no_comment.find('#') {
                    if p == 0 { "" } else { &no_comment[..p] }
                } else {
                    no_comment
                };
                no_comment.trim_end().to_string()
            }
        } else {
            String::new()
        };
        vm.set_str(obj, key, &value)?;
    }
    Ok(obj)
}

fn style_code(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "reset" => ("\x1b[0m", "\x1b[0m"),
        "bold" => ("\x1b[1m", "\x1b[22m"),
        "dim" => ("\x1b[2m", "\x1b[22m"),
        "italic" => ("\x1b[3m", "\x1b[23m"),
        "underline" => ("\x1b[4m", "\x1b[24m"),
        "inverse" => ("\x1b[7m", "\x1b[27m"),
        "hidden" => ("\x1b[8m", "\x1b[28m"),
        "strikethrough" => ("\x1b[9m", "\x1b[29m"),
        "black" => ("\x1b[30m", "\x1b[39m"),
        "red" => ("\x1b[31m", "\x1b[39m"),
        "green" => ("\x1b[32m", "\x1b[39m"),
        "yellow" => ("\x1b[33m", "\x1b[39m"),
        "blue" => ("\x1b[34m", "\x1b[39m"),
        "magenta" => ("\x1b[35m", "\x1b[39m"),
        "cyan" => ("\x1b[36m", "\x1b[39m"),
        "white" => ("\x1b[37m", "\x1b[39m"),
        "gray" | "grey" | "blackBright" => ("\x1b[90m", "\x1b[39m"),
        "redBright" => ("\x1b[91m", "\x1b[39m"),
        "greenBright" => ("\x1b[92m", "\x1b[39m"),
        "yellowBright" => ("\x1b[93m", "\x1b[39m"),
        "blueBright" => ("\x1b[94m", "\x1b[39m"),
        "magentaBright" => ("\x1b[95m", "\x1b[39m"),
        "cyanBright" => ("\x1b[96m", "\x1b[39m"),
        "whiteBright" => ("\x1b[97m", "\x1b[39m"),
        "bgBlack" => ("\x1b[40m", "\x1b[49m"),
        "bgRed" => ("\x1b[41m", "\x1b[49m"),
        "bgGreen" => ("\x1b[42m", "\x1b[49m"),
        "bgYellow" => ("\x1b[43m", "\x1b[49m"),
        "bgBlue" => ("\x1b[44m", "\x1b[49m"),
        "bgMagenta" => ("\x1b[45m", "\x1b[49m"),
        "bgCyan" => ("\x1b[46m", "\x1b[49m"),
        "bgWhite" => ("\x1b[47m", "\x1b[49m"),
        _ => return None,
    })
}

fn apply_style_text(vm: &JsVm, format_arg: JsValue, text: &str) -> String {
    let mut names = Vec::new();
    if format_arg.is_array() {
        let len = vm.array_len(format_arg).unwrap_or(0);
        for i in 0..len {
            if let Ok(item) = vm.get_index(format_arg, i as u32) {
                if let Some(s) = item.as_string() {
                    names.push(s);
                }
            }
        }
    } else if let Some(s) = format_arg.as_string() {
        names.push(s);
    }
    let use_color = runtime_host(vm).is_some_and(|h| h.color_mode_code() != 0);
    if !use_color || names.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for name in names.into_iter().rev() {
        if let Some((open, close)) = style_code(&name) {
            out = format!("{open}{out}{close}");
        }
    }
    out
}
