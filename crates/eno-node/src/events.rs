use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_EMITTER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct Listener {
    id: u64,
    callback: JsRoot,
    once: bool,
}

struct EmitterData {
    events: HashMap<String, Vec<Listener>>,
    max_listeners: usize,
}

impl Default for EmitterData {
    fn default() -> Self {
        Self {
            events: HashMap::new(),
            max_listeners: 10,
        }
    }
}

thread_local! {
    static EMITTERS: RefCell<HashMap<u64, EmitterData>> = RefCell::new(HashMap::new());
    static VM_EMITTER_IDS: RefCell<HashMap<usize, Vec<u64>>> = RefCell::new(HashMap::new());
}

static NEXT_LISTENER_ID: AtomicU64 = AtomicU64::new(1);

fn emitter_id_of(vm: &JsVm, obj: JsValue) -> u64 {
    if let Ok(v) = vm.get(obj, "__enoEmitterId") {
        if let Some(n) = v.as_f64() {
            let id = n as u64;
            if id > 0 {
                return id;
            }
        }
    }
    let id = NEXT_EMITTER_ID.fetch_add(1, Ordering::Relaxed);
    let _ = vm.define_readonly(obj, "__enoEmitterId", vm.number(id as f64), false);
    let vm_key = vm.dispatch_id();
    let needs_hook = VM_EMITTER_IDS.with(|map| {
        let mut guard = map.borrow_mut();
        let entry = guard.entry(vm_key).or_default();
        let first = entry.is_empty();
        entry.push(id);
        first
    });
    if needs_hook {
        vm.on_destroy(Box::new(move || {
            let ids = VM_EMITTER_IDS.with(|map| map.borrow_mut().remove(&vm_key));
            if let Some(list) = ids {
                EMITTERS.with(|m| {
                    let mut guard = m.borrow_mut();
                    for eid in list {
                        guard.remove(&eid);
                    }
                });
            }
        }));
    }
    EMITTERS.with(|m| {
        m.borrow_mut().entry(id).or_default();
    });
    id
}

pub fn attach_emitter_methods(vm: &JsVm, target: JsValue) -> Result<(), JsValue> {
    let add_fn = vm.create_shared_function("on", 2, |vm, this, args| add_listener(vm, this, args, false, false))?;
    vm.set(target, "on", add_fn)?;
    vm.set(target, "addListener", add_fn)?;

    let once_fn = vm.create_shared_function("once", 2, |vm, this, args| add_listener(vm, this, args, true, false))?;
    vm.set(target, "once", once_fn)?;

    let prepend_fn = vm.create_shared_function("prependListener", 2, |vm, this, args| {
        add_listener(vm, this, args, false, true)
    })?;
    vm.set(target, "prependListener", prepend_fn)?;

    let prepend_once = vm.create_shared_function("prependOnceListener", 2, |vm, this, args| {
        add_listener(vm, this, args, true, true)
    })?;
    vm.set(target, "prependOnceListener", prepend_once)?;

    let off_fn = vm.create_shared_function("off", 2, remove_listener)?;
    vm.set(target, "off", off_fn)?;
    vm.set(target, "removeListener", off_fn)?;

    vm.set_method(target, "removeAllListeners", 0, |vm, this, args| {
        let id = emitter_id_of(vm, this);
        let ev = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        EMITTERS.with(|m| {
            let mut map = m.borrow_mut();
            if let Some(data) = map.get_mut(&id) {
                match ev {
                    Some(name) => {
                        data.events.remove(&name);
                    }
                    None => data.events.clear(),
                }
            }
        });
        Ok(this)
    })?;

    vm.set_shared_method(target, "emit", 1, |vm, this, args| emit_event(vm, this, args, true))?;

    vm.set_method(target, "listenerCount", 1, |vm, this, args| {
        let id = emitter_id_of(vm, this);
        let name = req_event_name(vm, args, 0)?;
        let count = EMITTERS.with(|m| {
            m.borrow()
                .get(&id)
                .and_then(|d| d.events.get(&name))
                .map_or(0, Vec::len)
        });
        Ok(vm.int32(count as i32))
    })?;

    let listeners_fn = vm.create_function("listeners", 1, |vm, this, args| {
        let id = emitter_id_of(vm, this);
        let name = req_event_name(vm, args, 0)?;
        let vals: Vec<JsValue> = EMITTERS.with(|m| {
            m.borrow()
                .get(&id)
                .and_then(|d| d.events.get(&name))
                .map(|vec| vec.iter().map(|l| l.callback.value()).collect())
                .unwrap_or_default()
        });
        Ok(vm.create_array(&vals))
    })?;
    vm.set(target, "listeners", listeners_fn)?;
    vm.set(target, "rawListeners", listeners_fn)?;

    vm.set_method(target, "eventNames", 0, |vm, this, _| {
        let id = emitter_id_of(vm, this);
        let vals: Vec<JsValue> = EMITTERS.with(|m| {
            m.borrow()
                .get(&id)
                .map(|d| d.events.keys().map(|k| vm.string(k)).collect())
                .unwrap_or_default()
        });
        Ok(vm.create_array(&vals))
    })?;

    vm.set_method(target, "setMaxListeners", 1, |vm, this, args| {
        let id = emitter_id_of(vm, this);
        let n = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(10, |x| x.max(0.0) as usize);
        EMITTERS.with(|m| {
            if let Some(d) = m.borrow_mut().get_mut(&id) {
                d.max_listeners = n;
            }
        });
        Ok(this)
    })?;

    vm.set_method(target, "getMaxListeners", 0, |vm, this, _| {
        let id = emitter_id_of(vm, this);
        let n = EMITTERS.with(|m| m.borrow().get(&id).map_or(10, |d| d.max_listeners));
        Ok(vm.int32(n as i32))
    })?;

    Ok(())
}

pub fn emit_native_event(
    vm: &JsVm,
    this: JsValue,
    name: &str,
    event_args: &[JsValue],
) -> Result<bool, JsValue> {
    let mut full = Vec::with_capacity(event_args.len() + 1);
    full.push(vm.string(name));
    full.extend_from_slice(event_args);
    let res = emit_event(vm, this, &full, true)?;
    Ok(res.to_bool())
}

fn add_listener(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    once: bool,
    prepend: bool,
) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let Some(&cb) = args.get(1) else {
        return vm.throw_type_error("listener must be a function");
    };
    if !cb.is_function() {
        return vm.throw_type_error("listener must be a function");
    }
    let id = emitter_id_of(vm, this);
    let entry = Listener {
        id: NEXT_LISTENER_ID.fetch_add(1, Ordering::Relaxed),
        callback: cb.root(),
        once,
    };
    EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        let data = map.entry(id).or_default();
        let list = data.events.entry(name).or_default();
        if prepend {
            list.insert(0, entry);
        } else {
            list.push(entry);
        }
    });
    Ok(this)
}

fn remove_listener(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let Some(&cb) = args.get(1) else {
        return Ok(this);
    };
    let cb_bits = cb.raw_bits();
    let id = emitter_id_of(vm, this);
    EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        if let Some(data) = map.get_mut(&id) {
            if let Some(list) = data.events.get_mut(&name) {
                if let Some(pos) = list.iter().rposition(|l| l.callback.value().raw_bits() == cb_bits) {
                    list.remove(pos);
                }
                if list.is_empty() {
                    data.events.remove(&name);
                }
            }
        }
    });
    Ok(this)
}

fn emit_event(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    throw_on_unhandled_error: bool,
) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let id = emitter_id_of(vm, this);
    let listeners = EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        let Some(data) = map.get_mut(&id) else {
            return Vec::new();
        };
        let Some(list) = data.events.get_mut(&name) else {
            return Vec::new();
        };
        let snapshot = list.clone();
        let once_ids: Vec<u64> = snapshot.iter().filter(|l| l.once).map(|l| l.id).collect();
        if !once_ids.is_empty() {
            list.retain(|l| !once_ids.contains(&l.id));
            if list.is_empty() {
                data.events.remove(&name);
            }
        }
        snapshot
    });

    if listeners.is_empty() {
        if throw_on_unhandled_error && name == "error" {
            let err = args
                .get(1)
                .copied()
                .unwrap_or_else(|| vm.create_error(ErrorKind::Error, "Unhandled 'error' event", None));
            return Err(err);
        }
        return Ok(vm.bool(false));
    }

    let call_args = if args.len() > 1 { &args[1..] } else { &[] };
    for l in listeners {
        vm.call(l.callback.value(), this, call_args)?;
    }
    Ok(vm.bool(true))
}

fn req_event_name(vm: &JsVm, args: &[JsValue], idx: usize) -> Result<String, JsValue> {
    let val = args.get(idx).copied().unwrap_or_else(JsValue::undefined);
    if val.kind() == eno_js::ValueKind::Symbol {
        return Ok(val.describe());
    }
    vm.to_utf8(val)
}

pub fn register_events(vm: &JsVm) -> Result<JsValue, JsValue> {
    let ctor = vm.create_constructor("EventEmitter", 0, |vm, this, _| {
        let _ = emitter_id_of(vm, this);
        Ok(this)
    })?;
    let proto = vm.create_object();
    attach_emitter_methods(vm, proto)?;
    vm.set(ctor, "prototype", proto)?;
    vm.set(proto, "constructor", ctor)?;
    vm.set(ctor, "EventEmitter", ctor)?;
    vm.set(ctor, "defaultMaxListeners", vm.int32(10))?;

    // EventEmitter.once(emitter, eventName) -> Promise<args[]>
    vm.set_method(ctor, "once", 2, |vm, _, args| {
        let Some(&emitter) = args.first() else {
            return vm.throw_type_error("EventEmitter.once requires emitter");
        };
        let ev = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let cap = Rc::new(RefCell::new(Some(vm.create_promise()?)));
        let promise = cap.borrow().as_ref().unwrap().promise();

        let cap_ok = cap.clone();
        let on_event = vm.create_function("onceResolve", 0, move |vm, _, cb_args| {
            if let Some(c) = cap_ok.borrow_mut().take() {
                let arr = vm.create_array(cb_args);
                let _ = c.resolve(vm, arr);
            }
            Ok(vm.undefined())
        })?;
        let ev_name = vm.to_utf8(ev)?;
        if ev_name != "error" {
            let cap_err = cap;
            let on_err = vm.create_function("onceReject", 1, move |vm, _, cb_args| {
                if let Some(c) = cap_err.borrow_mut().take() {
                    let e = cb_args.first().copied().unwrap_or_else(JsValue::undefined);
                    let _ = c.reject(vm, e);
                }
                Ok(vm.undefined())
            })?;
            let once_fn = vm.get(emitter, "once")?;
            let _ = vm.call(once_fn, emitter, &[vm.string("error"), on_err]);
        }
        let once_fn = vm.get(emitter, "once")?;
        vm.call(once_fn, emitter, &[ev, on_event])?;
        Ok(promise)
    })?;

    vm.set_method(ctor, "listenerCount", 2, |vm, _, args| {
        let emitter = args.first().copied().unwrap_or_else(JsValue::undefined);
        let ev = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let fn_val = vm.get(emitter, "listenerCount")?;
        vm.call(fn_val, emitter, &[ev])
    })?;

    Ok(ctor)
}

pub fn install_event_abort_globals(vm: &JsVm) -> Result<(), JsValue> {
    let g = vm.global();

    let event_ctor = vm.create_constructor("Event", 1, |vm, this, args| {
        let typ = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        vm.set_str(this, "type", &typ)?;
        vm.set(this, "defaultPrevented", vm.bool(false))?;
        vm.set_method(this, "preventDefault", 0, |vm, this, _| {
            vm.set(this, "defaultPrevented", vm.bool(true))?;
            Ok(vm.undefined())
        })?;
        vm.set_method(this, "stopPropagation", 0, |vm, _, _| Ok(vm.undefined()))?;
        vm.set_method(this, "stopImmediatePropagation", 0, |vm, _, _| Ok(vm.undefined()))?;
        Ok(this)
    })?;
    vm.set(g, "Event", event_ctor)?;

    let et_ctor = vm.create_constructor("EventTarget", 0, |vm, this, _| {
        let _ = emitter_id_of(vm, this);
        Ok(this)
    })?;
    let et_proto = vm.create_object();
    vm.set_shared_method(et_proto, "addEventListener", 2, |vm, this, args| {
        add_listener(vm, this, args, false, false)?;
        Ok(vm.undefined())
    })?;
    vm.set_shared_method(et_proto, "removeEventListener", 2, |vm, this, args| {
        remove_listener(vm, this, args)?;
        Ok(vm.undefined())
    })?;
    vm.set_shared_method(et_proto, "dispatchEvent", 1, |vm, this, args| {
        let Some(&ev) = args.first() else {
            return vm.throw_type_error("dispatchEvent requires an Event");
        };
        let typ = vm.get(ev, "type")?;
        let _ = emit_event(vm, this, &[typ, ev], false)?;
        let canceled = vm.get(ev, "defaultPrevented").map(|v| v.to_bool()).unwrap_or(false);
        Ok(vm.bool(!canceled))
    })?;
    vm.set(et_ctor, "prototype", et_proto)?;
    vm.set(et_proto, "constructor", et_ctor)?;
    vm.set(g, "EventTarget", et_ctor)?;

    let sig_ctor = vm.create_constructor("AbortSignal", 0, |vm, this, _| {
        let _ = emitter_id_of(vm, this);
        vm.set(this, "aborted", vm.bool(false))?;
        vm.set(this, "reason", vm.undefined())?;
        vm.set(this, "onabort", vm.null())?;
        Ok(this)
    })?;
    let sig_proto = vm.create_object();
    vm.set(sig_proto, "addEventListener", vm.get(et_proto, "addEventListener")?)?;
    vm.set(sig_proto, "removeEventListener", vm.get(et_proto, "removeEventListener")?)?;
    vm.set(sig_proto, "dispatchEvent", vm.get(et_proto, "dispatchEvent")?)?;
    vm.set_method(sig_proto, "throwIfAborted", 0, |vm, this, _| {
        if vm.get(this, "aborted")?.to_bool() {
            return Err(vm.get(this, "reason")?);
        }
        Ok(vm.undefined())
    })?;
    vm.set(sig_ctor, "prototype", sig_proto)?;
    vm.set(sig_proto, "constructor", sig_ctor)?;
    vm.set_method(sig_ctor, "abort", 0, |vm, ctor, args| {
        let sig = vm.construct(ctor, &[])?;
        let reason = args
            .first()
            .filter(|v| !v.is_undefined())
            .copied()
            .unwrap_or_else(|| vm.create_error(ErrorKind::Error, "AbortError: The operation was aborted", Some("AbortError")));
        vm.set(sig, "aborted", vm.bool(true))?;
        vm.set(sig, "reason", reason)?;
        Ok(sig)
    })?;
    vm.set(g, "AbortSignal", sig_ctor)?;

    let sig_ctor_ref = sig_ctor.root();
    let event_ctor_ref = event_ctor.root();
    let ac_ctor = vm.create_constructor("AbortController", 0, move |vm, this, _| {
        let sig = vm.construct(sig_ctor_ref.value(), &[])?;
        vm.set(this, "signal", sig)?;
        let sig_root = sig.root();
        let ev_ctor_r = event_ctor_ref.clone();
        vm.set_method(this, "abort", 0, move |vm, _, args| {
            let s = sig_root.value();
            if vm.get(s, "aborted")?.to_bool() {
                return Ok(vm.undefined());
            }
            let reason = args
                .first()
                .filter(|v| !v.is_undefined())
                .copied()
                .unwrap_or_else(|| vm.create_error(ErrorKind::Error, "AbortError: The operation was aborted", Some("AbortError")));
            vm.set(s, "aborted", vm.bool(true))?;
            vm.set(s, "reason", reason)?;
            let ev = vm.construct(ev_ctor_r.value(), &[vm.string("abort")])?;
            let dispatch = vm.get(s, "dispatchEvent")?;
            vm.call(dispatch, s, &[ev])?;
            if let Ok(onabort) = vm.get(s, "onabort") {
                if onabort.is_function() {
                    let _ = vm.call(onabort, s, &[ev]);
                }
            }
            Ok(vm.undefined())
        })?;
        Ok(this)
    })?;
    vm.set(g, "AbortController", ac_ctor)?;

    vm.eval_script(
        r#"(function(g) {
            const DOM_CODES = {
                IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4,
                InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8,
                NotSupportedError: 9, InUseAttributeError: 10, InvalidStateError: 11,
                SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14,
                InvalidAccessError: 15, SecurityError: 18, NetworkError: 19,
                AbortError: 20, URLMismatchError: 21, QuotaExceededError: 22,
                TimeoutError: 23, DataCloneError: 25, EncodingError: 0,
                NotReadableError: 0, UnknownError: 0, ConstraintError: 0,
                DataError: 0, TransactionInactiveError: 0, ReadOnlyError: 0,
                VersionError: 0, OperationError: 0, NotAllowedError: 0
            };
            class DOMException extends Error {
                constructor(message = "", name = "Error") {
                    super(message === undefined ? "" : String(message));
                    this.name = name === undefined ? "Error" : String(name);
                    this.code = DOM_CODES[this.name] ?? 0;
                }
            }
            DOMException.INDEX_SIZE_ERR = 1;
            DOMException.HIERARCHY_REQUEST_ERR = 3;
            DOMException.WRONG_DOCUMENT_ERR = 4;
            DOMException.INVALID_CHARACTER_ERR = 5;
            DOMException.NO_MODIFICATION_ALLOWED_ERR = 7;
            DOMException.NOT_FOUND_ERR = 8;
            DOMException.NOT_SUPPORTED_ERR = 9;
            DOMException.INUSE_ATTRIBUTE_ERR = 10;
            DOMException.INVALID_STATE_ERR = 11;
            DOMException.SYNTAX_ERR = 12;
            DOMException.INVALID_MODIFICATION_ERR = 13;
            DOMException.NAMESPACE_ERR = 14;
            DOMException.INVALID_ACCESS_ERR = 15;
            DOMException.SECURITY_ERR = 18;
            DOMException.NETWORK_ERR = 19;
            DOMException.ABORT_ERR = 20;
            DOMException.URL_MISMATCH_ERR = 21;
            DOMException.QUOTA_EXCEEDED_ERR = 22;
            DOMException.TIMEOUT_ERR = 23;
            DOMException.DATA_CLONE_ERR = 25;
            g.DOMException = DOMException;

            class CustomEvent extends g.Event {
                constructor(type, init = {}) {
                    super(type, init);
                    this.detail = init && init.detail !== undefined ? init.detail : null;
                }
            }
            g.CustomEvent = CustomEvent;

            g.AbortSignal.timeout = function timeout(ms) {
                const c = new g.AbortController();
                const timer = g.setTimeout(() => {
                    c.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError"));
                }, ms);
                if (timer && typeof timer.unref === "function") timer.unref();
                return c.signal;
            };
            g.AbortSignal.any = function any(signals) {
                const c = new g.AbortController();
                const list = Array.from(signals || []);
                for (const s of list) {
                    if (s && s.aborted) {
                        c.abort(s.reason);
                        return c.signal;
                    }
                }
                for (const s of list) {
                    if (s && typeof s.addEventListener === "function") {
                        s.addEventListener("abort", () => c.abort(s.reason), { once: true });
                    }
                }
                return c.signal;
            };

            if (!g.navigator) {
                g.navigator = {
                    userAgent: "Eno/1.0",
                    language: "en-US",
                    languages: ["en-US"],
                    platform: typeof process !== "undefined" ? process.platform : "linux",
                    hardwareConcurrency: 1,
                };
            }
        })(globalThis)"#,
        "<eno-web-globals>",
    )?;

    Ok(())
}
