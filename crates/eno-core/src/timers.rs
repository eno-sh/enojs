use crate::host::EnoRuntimeHost;
use eno_ext::RuntimeHost;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::oneshot;

static NEXT_TIMER_ID: AtomicU64 = AtomicU64::new(1);

struct TimerEntry {
    cancel_tx: Option<oneshot::Sender<()>>,
    handle_id: u64,
}

pub fn install_timer_and_clone_globals(
    vm: &JsVm,
    host: &Rc<EnoRuntimeHost>,
) -> Result<(), JsValue> {
    let g = vm.global();
    let timers: Rc<RefCell<HashMap<u64, TimerEntry>>> = Rc::new(RefCell::new(HashMap::new()));

    // setTimeout(cb, delayMs?, ...args)
    let timers_st = timers.clone();
    let host_st = host.clone();
    vm.set_method(g, "setTimeout", 1, move |vm, _, args| {
        schedule_timer(vm, &host_st, &timers_st, args, false)
    })?;

    // setInterval(cb, delayMs?, ...args)
    let timers_si = timers.clone();
    let host_si = host.clone();
    vm.set_method(g, "setInterval", 1, move |vm, _, args| {
        schedule_timer(vm, &host_si, &timers_si, args, true)
    })?;

    // setImmediate(cb, ...args)
    let timers_im = timers.clone();
    let host_im = host.clone();
    vm.set_method(g, "setImmediate", 1, move |vm, _, args| {
        let Some(&cb) = args.first() else {
            return vm.throw_type_error("setImmediate requires a callback");
        };
        if !cb.is_function() {
            return vm.throw_type_error("Callback must be a function");
        }
        let timer_id = NEXT_TIMER_ID.fetch_add(1, Ordering::Relaxed);
        let handle_id = host_im.alloc_handle(true);
        let (tx, mut rx) = oneshot::channel::<()>();
        timers_im.borrow_mut().insert(
            timer_id,
            TimerEntry {
                cancel_tx: Some(tx),
                handle_id,
            },
        );
        let cb_root = cb.root();
        let cb_args: Vec<JsRoot> = args[1..].iter().map(|v| v.root()).collect();
        let captured_ctx = vm.async_context_id();
        let vm_c = vm.clone();
        let host_c = host_im.clone();
        let t_map = timers_im.clone();
        host_im.spawn_local(Box::pin(async move {
            tokio::select! {
                _ = &mut rx => {}
                _ = tokio::task::yield_now() => {
                    t_map.borrow_mut().remove(&timer_id);
                    host_c.release_handle(handle_id);
                    let prev_ctx = vm_c.async_context_id();
                    vm_c.set_async_context_id(captured_ctx);
                    let vals: Vec<JsValue> = cb_args.iter().map(|r| r.value()).collect();
                    let _ = vm_c.call(cb_root.value(), vm_c.undefined(), &vals);
                    vm_c.set_async_context_id(prev_ctx);
                    vm_c.drain_microtasks();
                    return;
                }
            }
            host_c.release_handle(handle_id);
        }));
        make_timer_handle(vm, timer_id, handle_id, &host_im)
    })?;

    // clearTimeout / clearInterval / clearImmediate
    let clear_fn = {
        let timers_cl = timers;
        let host_cl = host.clone();
        vm.create_function("clearTimer", 1, move |vm, _, args| {
            let Some(&arg) = args.first() else {
                return Ok(vm.undefined());
            };
            let id = extract_timer_id(vm, arg);
            if let Some(tid) = id {
                if let Some(mut entry) = timers_cl.borrow_mut().remove(&tid) {
                    if let Some(tx) = entry.cancel_tx.take() {
                        let _ = tx.send(());
                    }
                    host_cl.release_handle(entry.handle_id);
                }
            }
            Ok(vm.undefined())
        })?
    };
    vm.set(g, "clearTimeout", clear_fn)?;
    vm.set(g, "clearInterval", clear_fn)?;
    vm.set(g, "clearImmediate", clear_fn)?;

    // structuredClone(val) implemented natively in Rust via eno-js
    vm.set_method(g, "structuredClone", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut seen = HashMap::new();
        clone_js_value(vm, val, &mut seen)
    })?;

    Ok(())
}

fn schedule_timer(
    vm: &JsVm,
    host: &Rc<EnoRuntimeHost>,
    timers: &Rc<RefCell<HashMap<u64, TimerEntry>>>,
    args: &[JsValue],
    repeat: bool,
) -> Result<JsValue, JsValue> {
    let Some(&cb) = args.first() else {
        return vm.throw_type_error("Timer requires a callback");
    };
    if !cb.is_function() {
        return vm.throw_type_error("Callback must be a function");
    }
    let delay_ms = args
        .get(1)
        .filter(|v| !v.is_undefined())
        .and_then(|v| v.as_f64())
        .map_or(if repeat { 1u64 } else { 0u64 }, |n| {
            let max_delay = f64::from(i32::MAX);
            let clamped = if !n.is_finite() || n < 0.0 || n > max_delay {
                if repeat { 1u64 } else { 0u64 }
            } else {
                n as u64
            };
            if repeat && clamped == 0 { 1 } else { clamped }
        });

    let timer_id = NEXT_TIMER_ID.fetch_add(1, Ordering::Relaxed);
    let handle_id = host.alloc_handle(true);
    let (tx, mut rx) = oneshot::channel::<()>();
    timers.borrow_mut().insert(
        timer_id,
        TimerEntry {
            cancel_tx: Some(tx),
            handle_id,
        },
    );

    let cb_root = cb.root();
    let cb_args: Vec<JsRoot> = if args.len() > 2 {
        args[2..].iter().map(|v| v.root()).collect()
    } else {
        Vec::new()
    };

    let captured_ctx = vm.async_context_id();
    let vm_c = vm.clone();
    let host_c = host.clone();
    let t_map = timers.clone();
    host.spawn_local(Box::pin(async move {
        if repeat {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(delay_ms));
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    _ = interval.tick() => {
                        if !t_map.borrow().contains_key(&timer_id) {
                            break;
                        }
                        let prev_ctx = vm_c.async_context_id();
                        vm_c.set_async_context_id(captured_ctx);
                        let vals: Vec<JsValue> = cb_args.iter().map(|r| r.value()).collect();
                        let _ = vm_c.call(cb_root.value(), vm_c.undefined(), &vals);
                        vm_c.set_async_context_id(prev_ctx);
                        vm_c.drain_microtasks();
                    }
                }
            }
        } else {
            tokio::select! {
                _ = &mut rx => {}
                _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => {
                    t_map.borrow_mut().remove(&timer_id);
                    host_c.release_handle(handle_id);
                    let prev_ctx = vm_c.async_context_id();
                    vm_c.set_async_context_id(captured_ctx);
                    let vals: Vec<JsValue> = cb_args.iter().map(|r| r.value()).collect();
                    let _ = vm_c.call(cb_root.value(), vm_c.undefined(), &vals);
                    vm_c.set_async_context_id(prev_ctx);
                    vm_c.drain_microtasks();
                    return;
                }
            }
        }
        t_map.borrow_mut().remove(&timer_id);
        host_c.release_handle(handle_id);
    }));

    make_timer_handle(vm, timer_id, handle_id, host)
}

fn make_timer_handle(
    vm: &JsVm,
    timer_id: u64,
    handle_id: u64,
    host: &Rc<EnoRuntimeHost>,
) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set(obj, "_id", vm.number(timer_id as f64))?;
    vm.set(obj, "hasRef", vm.bool(true))?;
    vm.set_method(obj, Symbol_toPrimitive_or_valueOf(), 0, move |vm, _, _| {
        Ok(vm.number(timer_id as f64))
    })?;
    let h_ref = host.clone();
    vm.set_method(obj, "ref", 0, move |vm, this, _| {
        h_ref.set_handle_ref(handle_id, true);
        vm.set(this, "hasRef", vm.bool(true))?;
        Ok(this)
    })?;
    let h_unref = host.clone();
    vm.set_method(obj, "unref", 0, move |vm, this, _| {
        h_unref.set_handle_ref(handle_id, false);
        vm.set(this, "hasRef", vm.bool(false))?;
        Ok(this)
    })?;
    Ok(obj)
}

#[allow(non_snake_case)]
const fn Symbol_toPrimitive_or_valueOf() -> &'static str {
    "valueOf"
}

fn extract_timer_id(vm: &JsVm, val: JsValue) -> Option<u64> {
    if val.is_number() {
        return val.as_f64().map(|n| n as u64);
    }
    if val.is_object_like() {
        return vm
            .get(val, "_id")
            .ok()
            .and_then(|v| v.as_f64())
            .map(|n| n as u64);
    }
    None
}

fn clone_js_value(
    vm: &JsVm,
    val: JsValue,
    seen: &mut HashMap<u64, JsRoot>,
) -> Result<JsValue, JsValue> {
    match val.kind() {
        ValueKind::Undefined
        | ValueKind::Null
        | ValueKind::Boolean
        | ValueKind::Int32
        | ValueKind::Double
        | ValueKind::String
        | ValueKind::BigInt => Ok(val),
        ValueKind::Symbol | ValueKind::Function | ValueKind::Promise => Err(vm.create_error(
            ErrorKind::Error,
            "DataCloneError: Value could not be cloned",
            Some("DataCloneError"),
        )),
        ValueKind::ArrayBuffer => {
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            vm.create_array_buffer(&bytes)
        }
        ValueKind::TypedArray => {
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            let g = vm.global();
            if let Ok(ctor) = vm.get(g, "Buffer") {
                if vm.instance_of(val, ctor).unwrap_or(false) {
                    if let Ok(from_fn) = vm.get(ctor, "from") {
                        let arr = vm.create_uint8_array(&bytes)?;
                        return vm.call(from_fn, ctor, &[arr]);
                    }
                }
            }
            vm.create_uint8_array(&bytes)
        }
        ValueKind::Error => {
            let msg = vm
                .get(val, "message")
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            Ok(vm.create_error(ErrorKind::Error, &msg, None))
        }
        ValueKind::Array => {
            let key = val.raw_bits();
            if let Some(existing) = seen.get(&key) {
                return Ok(existing.value());
            }
            let out = vm.create_array(&[]);
            seen.insert(key, out.root());
            let len = vm.array_len(val).unwrap_or(0);
            for i in 0..len {
                let item = vm.get_index(val, i as u32)?;
                let cloned = clone_js_value(vm, item, seen)?;
                vm.set_index(out, i as u32, cloned)?;
            }
            Ok(out)
        }
        ValueKind::Object => {
            let key = val.raw_bits();
            if let Some(existing) = seen.get(&key) {
                return Ok(existing.value());
            }
            let out = vm.create_object();
            seen.insert(key, out.root());
            for k in vm.keys(val)? {
                let prop = vm.get(val, &k)?;
                let cloned = clone_js_value(vm, prop, seen)?;
                vm.set(out, &k, cloned)?;
            }
            Ok(out)
        }
    }
}
