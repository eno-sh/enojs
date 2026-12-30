use eno_js::{ErrorKind, JsFinalizer, JsRoot, JsValue, JsVm, JsWeak};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_EMITTER_ID: AtomicU64 = AtomicU64::new(1);
const EMITTER_FINALIZER_TAG: u64 = 1 << 63;
const EVENT_ROOTS_KEY: &str = "__enoEventListenerRoots";
const FAST_EVENTS_KEY: &str = "__enoEvents";
const FAST_MAX_LISTENERS_KEY: &str = "__enoMaxListeners";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FastEmitterMode {
    Plain,
    ReadableStream,
}

struct Listener {
    callback: JsWeak,
    once: bool,
}

struct ListenerSnapshotEntry {
    callback: JsRoot,
}

enum ListenerSnapshot {
    Empty,
    One(ListenerSnapshotEntry),
    Many(Vec<ListenerSnapshotEntry>),
}

impl ListenerSnapshotEntry {
    fn new(callback: JsValue) -> Self {
        Self {
            callback: callback.root(),
        }
    }
}

struct EmitterData {
    events: HashMap<String, Vec<Listener>>,
    max_listeners: usize,
    _finalizer: Option<JsFinalizer>,
}

impl Default for EmitterData {
    fn default() -> Self {
        Self {
            events: HashMap::new(),
            max_listeners: 10,
            _finalizer: None,
        }
    }
}

thread_local! {
    static EMITTERS: RefCell<HashMap<u64, EmitterData>> = RefCell::new(HashMap::new());
    static VM_EMITTER_IDS: RefCell<HashMap<usize, HashSet<u64>>> = RefCell::new(HashMap::new());
    static VM_EMITTER_HOOKS: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

fn existing_emitter_id(vm: &JsVm, obj: JsValue) -> Option<u64> {
    if let Ok(v) = vm.get(obj, "__enoEmitterId") {
        if let Some(n) = v.as_f64() {
            let id = n as u64;
            if id > 0 {
                return Some(id);
            }
        }
    }
    None
}

fn emitter_id_of(vm: &JsVm, obj: JsValue) -> u64 {
    if let Some(id) = existing_emitter_id(vm, obj) {
        return id;
    }
    let id = NEXT_EMITTER_ID.fetch_add(1, Ordering::Relaxed);
    let _ = vm.define_readonly(obj, "__enoEmitterId", vm.number(id as f64), false);
    let vm_key = vm.dispatch_id();
    VM_EMITTER_IDS.with(|map| {
        map.borrow_mut().entry(vm_key).or_default().insert(id);
    });
    let needs_hook = VM_EMITTER_HOOKS.with(|hooks| hooks.borrow_mut().insert(vm_key));
    if needs_hook {
        vm.add_finalize_hook(move |finalizer_id| {
            if finalizer_id & EMITTER_FINALIZER_TAG == 0 {
                return;
            }
            let emitter_id = finalizer_id & !EMITTER_FINALIZER_TAG;
            EMITTERS.with(|emitters| {
                emitters.borrow_mut().remove(&emitter_id);
            });
            VM_EMITTER_IDS.with(|map| {
                if let Some(ids) = map.borrow_mut().get_mut(&vm_key) {
                    ids.remove(&emitter_id);
                }
            });
        });
        vm.on_destroy(Box::new(move || {
            let ids = VM_EMITTER_IDS.with(|map| map.borrow_mut().remove(&vm_key));
            VM_EMITTER_HOOKS.with(|hooks| {
                hooks.borrow_mut().remove(&vm_key);
            });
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
    if let Ok(Some(finalizer)) = vm.attach_finalizer(obj, id | EMITTER_FINALIZER_TAG) {
        EMITTERS.with(|m| {
            if let Some(data) = m.borrow_mut().get_mut(&id) {
                data._finalizer = Some(finalizer);
            }
        });
    }
    id
}

fn listener_root_object(vm: &JsVm, emitter: JsValue) -> Result<JsValue, JsValue> {
    if let Ok(roots) = vm.get(emitter, EVENT_ROOTS_KEY) {
        if roots.is_object_like() {
            return Ok(roots);
        }
    }
    let roots = vm.create_object_with_proto(vm.null());
    vm.define_readonly(emitter, EVENT_ROOTS_KEY, roots, false)?;
    Ok(roots)
}

fn sync_listener_roots(
    vm: &JsVm,
    emitter: JsValue,
    name: &str,
    callbacks: &[JsRoot],
) -> Result<(), JsValue> {
    let roots = listener_root_object(vm, emitter)?;
    let values: Vec<JsValue> = callbacks.iter().map(JsRoot::value).collect();
    vm.set(roots, name, vm.create_array(&values))?;
    Ok(())
}

fn live_listener_roots(data: &EmitterData, name: &str) -> Vec<JsRoot> {
    data.events
        .get(name)
        .into_iter()
        .flatten()
        .filter_map(|listener| listener.callback.get().map(JsValue::root))
        .collect()
}

pub fn attach_emitter_methods(vm: &JsVm, target: JsValue) -> Result<(), JsValue> {
    let add_fn = vm.create_shared_function("on", 2, |vm, this, args| {
        add_listener(vm, this, args, false, false)
    })?;
    vm.set(target, "on", add_fn)?;
    vm.set(target, "addListener", add_fn)?;

    let once_fn = vm.create_shared_function("once", 2, |vm, this, args| {
        add_listener(vm, this, args, true, false)
    })?;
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
        let removed_names = EMITTERS.with(|m| {
            let mut map = m.borrow_mut();
            if let Some(data) = map.get_mut(&id) {
                match ev {
                    Some(name) => {
                        data.events.remove(&name);
                        vec![name]
                    }
                    None => {
                        let names = data.events.keys().cloned().collect();
                        data.events.clear();
                        names
                    }
                }
            } else {
                Vec::new()
            }
        });
        if !removed_names.is_empty() {
            let roots = listener_root_object(vm, this)?;
            let empty = vm.create_array(&[]);
            for name in removed_names {
                vm.set(roots, &name, empty)?;
            }
        }
        Ok(this)
    })?;

    vm.set_shared_method(target, "emit", 1, |vm, this, args| {
        emit_event(vm, this, args, true)
    })?;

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
                .map(|vec| {
                    vec.iter()
                        .filter_map(|listener| listener.callback.get())
                        .collect()
                })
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
    if has_fast_events_storage(vm, this) {
        return emit_fast_named_event(vm, this, name, event_args, true);
    }
    emit_named_event(vm, this, name, event_args, true)
}

pub(crate) fn has_any_listener(vm: &JsVm, this: JsValue, names: &[&str]) -> bool {
    if let Ok(events) = vm.get(this, FAST_EVENTS_KEY) {
        if events.is_object_like() {
            return has_any_fast_listener_in(vm, events, names);
        }
    }
    let Some(id) = existing_emitter_id(vm, this) else {
        return false;
    };
    EMITTERS.with(|m| {
        m.borrow().get(&id).is_some_and(|data| {
            names.iter().any(|name| {
                data.events
                    .get(*name)
                    .is_some_and(|listeners| !listeners.is_empty())
            })
        })
    })
}

fn has_fast_events_storage(vm: &JsVm, this: JsValue) -> bool {
    vm.get(this, FAST_EVENTS_KEY)
        .ok()
        .is_some_and(|events| events.is_object_like())
}

fn fast_events_obj(vm: &JsVm, this: JsValue) -> Result<(JsValue, bool), JsValue> {
    if let Ok(events) = vm.get(this, FAST_EVENTS_KEY) {
        if events.is_object_like() {
            return Ok((events, false));
        }
    }
    let events = vm.create_object_with_proto(vm.null());
    vm.define_readonly(this, FAST_EVENTS_KEY, events, false)?;
    Ok((events, true))
}

fn has_any_fast_listener_in(vm: &JsVm, events: JsValue, names: &[&str]) -> bool {
    names.iter().any(|name| {
        vm.get(events, name).ok().is_some_and(|slot| {
            slot.is_function() || (slot.is_array() && vm.array_len(slot).unwrap_or(0) > 0)
        })
    })
}

pub(crate) fn has_any_fast_listener(vm: &JsVm, this: JsValue, names: &[&str]) -> bool {
    let Ok(events) = vm.get(this, FAST_EVENTS_KEY) else {
        return false;
    };
    if !events.is_object_like() {
        return false;
    }
    has_any_fast_listener_in(vm, events, names)
}

pub(crate) fn emit_fast_native_event(
    vm: &JsVm,
    this: JsValue,
    name: &str,
    event_args: &[JsValue],
) -> Result<bool, JsValue> {
    emit_fast_named_event(vm, this, name, event_args, true)
}

fn schedule_readable_resume(vm: &JsVm, target: JsValue) -> Result<(), JsValue> {
    const SCHEDULER_KEY: &str = "__enoReadableScheduleResume";
    let global = vm.global();
    let sched = match vm.get(global, SCHEDULER_KEY) {
        Ok(fn_val) if fn_val.is_function() => fn_val,
        _ => {
            let fn_val = vm.eval_script(
                "(function(s){ queueMicrotask(() => { s._resumedOnData = false; s.resume?.(); }); })",
                "<readable_resume_schedule>",
            )?;
            vm.define_readonly(global, SCHEDULER_KEY, fn_val, false)?;
            fn_val
        }
    };
    vm.call(sched, vm.undefined(), &[target])?;
    Ok(())
}

fn add_fast_listener(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    once: bool,
    prepend: bool,
    mode: FastEmitterMode,
    on_add: Option<fn(&JsVm, JsValue)>,
) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let Some(&cb) = args.get(1) else {
        return vm.throw_type_error("listener must be a function");
    };
    if !cb.is_function() {
        return vm.throw_type_error("listener must be a function");
    }
    let (events, created_new) = fast_events_obj(vm, this)?;
    if created_new && !once {
        vm.set(events, &name, cb)?;
    } else {
        let existing = if created_new {
            vm.undefined()
        } else {
            vm.get(events, &name).unwrap_or_else(|_| vm.undefined())
        };
        if existing.is_undefined() && !once {
            vm.set(events, &name, cb)?;
        } else {
            let mut items = Vec::new();
            if existing.is_function() {
                items.push(existing);
            } else if existing.is_array() {
                let len = vm.array_len(existing).unwrap_or(0);
                items.reserve(len + 1);
                for idx in 0..len {
                    items.push(vm.get_index(existing, idx as u32)?);
                }
            }
            let item = if once { vm.create_array(&[cb]) } else { cb };
            if prepend {
                items.insert(0, item);
            } else {
                items.push(item);
            }
            vm.set(events, &name, vm.create_array(&items))?;
        }
    }
    if let Some(hook) = on_add {
        hook(vm, this);
    }
    if mode == FastEmitterMode::ReadableStream && name == "data" {
        let deferred = vm
            .get(this, "__enoReadableDeferredPush")
            .ok()
            .is_some_and(|v| v.to_bool());
        let ended = vm
            .get(this, "__enoReadableEnded")
            .ok()
            .is_some_and(|v| v.to_bool());
        if (!deferred || ended)
            && !vm
                .get(this, "_resumedOnData")
                .ok()
                .is_some_and(|v| v.to_bool())
        {
            vm.set(this, "_resumedOnData", vm.bool(true))?;
            schedule_readable_resume(vm, this)?;
        }
    }
    Ok(this)
}

fn unwrap_fast_entry(vm: &JsVm, entry: JsValue) -> Result<Option<(JsValue, bool)>, JsValue> {
    if entry.is_function() {
        return Ok(Some((entry, false)));
    }
    if entry.is_array() && vm.array_len(entry).unwrap_or(0) > 0 {
        let cb = vm.get_index(entry, 0)?;
        if cb.is_function() {
            return Ok(Some((cb, true)));
        }
    }
    Ok(None)
}

fn remove_fast_listener(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let Some(&cb) = args.get(1) else {
        return Ok(this);
    };
    let Ok(events) = vm.get(this, FAST_EVENTS_KEY) else {
        return Ok(this);
    };
    if !events.is_object_like() {
        return Ok(this);
    }
    let existing = vm.get(events, &name).unwrap_or_else(|_| vm.undefined());
    let cb_bits = cb.raw_bits();
    if existing.is_function() {
        if existing.raw_bits() == cb_bits {
            vm.set(events, &name, vm.undefined())?;
        }
        return Ok(this);
    }
    if existing.is_array() {
        let len = vm.array_len(existing).unwrap_or(0);
        let mut items = Vec::with_capacity(len);
        for idx in 0..len {
            items.push(vm.get_index(existing, idx as u32)?);
        }
        let mut remove_idx = None;
        for (idx, &entry) in items.iter().enumerate().rev() {
            if let Some((listener, _)) = unwrap_fast_entry(vm, entry)? {
                if listener.raw_bits() == cb_bits {
                    remove_idx = Some(idx);
                    break;
                }
            }
        }
        if let Some(idx) = remove_idx {
            items.remove(idx);
            match items.len() {
                0 => vm.set(events, &name, vm.undefined())?,
                1 if items[0].is_function() => vm.set(events, &name, items[0])?,
                _ => vm.set(events, &name, vm.create_array(&items))?,
            }
        }
    }
    Ok(this)
}

fn emit_fast_named_event(
    vm: &JsVm,
    this: JsValue,
    name: &str,
    event_args: &[JsValue],
    throw_on_unhandled_error: bool,
) -> Result<bool, JsValue> {
    let slot = match vm.get(this, FAST_EVENTS_KEY) {
        Ok(events) if events.is_object_like() => {
            vm.get(events, name).unwrap_or_else(|_| vm.undefined())
        }
        _ => vm.undefined(),
    };
    if slot.is_function() {
        vm.call(slot, this, event_args)?;
        return Ok(true);
    }
    if slot.is_array() {
        let len = vm.array_len(slot).unwrap_or(0);
        if len > 0 {
            let mut to_call = Vec::with_capacity(len);
            let mut remaining = Vec::with_capacity(len);
            let mut had_once = false;
            for idx in 0..len {
                let entry = vm.get_index(slot, idx as u32)?;
                if let Some((cb, is_once)) = unwrap_fast_entry(vm, entry)? {
                    to_call.push(cb.root());
                    if is_once {
                        had_once = true;
                    } else {
                        remaining.push(entry);
                    }
                }
            }
            if had_once {
                let events = vm.get(this, FAST_EVENTS_KEY)?;
                match remaining.len() {
                    0 => vm.set(events, name, vm.undefined())?,
                    1 if remaining[0].is_function() => vm.set(events, name, remaining[0])?,
                    _ => vm.set(events, name, vm.create_array(&remaining))?,
                }
            }
            if !to_call.is_empty() {
                for cb in to_call {
                    vm.call(cb.value(), this, event_args)?;
                }
                return Ok(true);
            }
        }
    }
    if throw_on_unhandled_error && name == "error" {
        let err = event_args
            .first()
            .copied()
            .unwrap_or_else(|| vm.create_error(ErrorKind::Error, "Unhandled 'error' event", None));
        return Err(err);
    }
    Ok(false)
}

pub(crate) fn attach_fast_emitter_methods(
    vm: &JsVm,
    target: JsValue,
    mode: FastEmitterMode,
    on_add: Option<fn(&JsVm, JsValue)>,
) -> Result<(), JsValue> {
    let add_fn = vm.create_shared_function("on", 2, move |vm, this, args| {
        add_fast_listener(vm, this, args, false, false, mode, on_add)
    })?;
    vm.set(target, "on", add_fn)?;
    vm.set(target, "addListener", add_fn)?;

    let once_fn = vm.create_shared_function("once", 2, move |vm, this, args| {
        add_fast_listener(vm, this, args, true, false, mode, on_add)
    })?;
    vm.set(target, "once", once_fn)?;

    let prepend_fn = vm.create_shared_function("prependListener", 2, move |vm, this, args| {
        add_fast_listener(vm, this, args, false, true, mode, on_add)
    })?;
    vm.set(target, "prependListener", prepend_fn)?;

    let prepend_once_fn =
        vm.create_shared_function("prependOnceListener", 2, move |vm, this, args| {
            add_fast_listener(vm, this, args, true, true, mode, on_add)
        })?;
    vm.set(target, "prependOnceListener", prepend_once_fn)?;

    let off_fn = vm.create_shared_function("off", 2, remove_fast_listener)?;
    vm.set(target, "off", off_fn)?;
    vm.set(target, "removeListener", off_fn)?;

    vm.set_shared_method(target, "removeAllListeners", 0, |vm, this, args| {
        let Ok(events) = vm.get(this, FAST_EVENTS_KEY) else {
            return Ok(this);
        };
        if !events.is_object_like() {
            return Ok(this);
        }
        let ev = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        match ev {
            Some(name) => vm.set(events, &name, vm.undefined())?,
            None => {
                for key in vm.keys(events)? {
                    vm.set(events, &key, vm.undefined())?;
                }
            }
        }
        Ok(this)
    })?;

    vm.set_shared_method(target, "emit", 1, |vm, this, args| {
        let name = req_event_name(vm, args, 0)?;
        let event_args = args.get(1..).unwrap_or_default();
        Ok(vm.bool(emit_fast_named_event(vm, this, &name, event_args, true)?))
    })?;

    vm.set_shared_method(target, "listenerCount", 1, |vm, this, args| {
        let name = req_event_name(vm, args, 0)?;
        let count = match vm.get(this, FAST_EVENTS_KEY) {
            Ok(events) if events.is_object_like() => {
                let slot = vm.get(events, &name).unwrap_or_else(|_| vm.undefined());
                if slot.is_function() {
                    1
                } else if slot.is_array() {
                    vm.array_len(slot).unwrap_or(0)
                } else {
                    0
                }
            }
            _ => 0,
        };
        Ok(vm.int32(count as i32))
    })?;

    let listeners_fn = vm.create_shared_function("listeners", 1, |vm, this, args| {
        let name = req_event_name(vm, args, 0)?;
        let mut vals = Vec::new();
        if let Ok(events) = vm.get(this, FAST_EVENTS_KEY) {
            if events.is_object_like() {
                let slot = vm.get(events, &name).unwrap_or_else(|_| vm.undefined());
                if slot.is_function() {
                    vals.push(slot);
                } else if slot.is_array() {
                    let len = vm.array_len(slot).unwrap_or(0);
                    vals.reserve(len);
                    for idx in 0..len {
                        let entry = vm.get_index(slot, idx as u32)?;
                        if let Some((cb, _)) = unwrap_fast_entry(vm, entry)? {
                            vals.push(cb);
                        }
                    }
                }
            }
        }
        Ok(vm.create_array(&vals))
    })?;
    vm.set(target, "listeners", listeners_fn)?;
    vm.set(target, "rawListeners", listeners_fn)?;

    vm.set_shared_method(target, "eventNames", 0, |vm, this, _| {
        let mut vals = Vec::new();
        if let Ok(events) = vm.get(this, FAST_EVENTS_KEY) {
            if events.is_object_like() {
                for key in vm.keys(events)? {
                    let slot = vm.get(events, &key).unwrap_or_else(|_| vm.undefined());
                    if slot.is_function()
                        || (slot.is_array() && vm.array_len(slot).unwrap_or(0) > 0)
                    {
                        vals.push(vm.string(&key));
                    }
                }
            }
        }
        Ok(vm.create_array(&vals))
    })?;

    vm.set_shared_method(target, "setMaxListeners", 1, |vm, this, args| {
        let n = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(10, |x| x.max(0.0) as i32);
        let _ = vm.define_prop_val(
            this,
            vm.string(FAST_MAX_LISTENERS_KEY),
            eno_js::PropDescSpec {
                value: Some(vm.int32(n)),
                getter: None,
                setter: None,
                writable: true,
                enumerable: false,
                configurable: false,
            },
        );
        Ok(this)
    })?;

    vm.set_shared_method(target, "getMaxListeners", 0, |vm, this, _| {
        let n = vm
            .get(this, FAST_MAX_LISTENERS_KEY)
            .ok()
            .and_then(|v| v.as_i32())
            .unwrap_or(10);
        Ok(vm.int32(n))
    })?;

    Ok(())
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
        callback: JsWeak::new(cb),
        once,
    };
    let roots = EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        let data = map.entry(id).or_default();
        let list = data.events.entry(name.clone()).or_default();
        if prepend {
            list.insert(0, entry);
        } else {
            list.push(entry);
        }
        live_listener_roots(data, &name)
    });
    sync_listener_roots(vm, this, &name, &roots)?;
    Ok(this)
}

fn remove_listener(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let Some(&cb) = args.get(1) else {
        return Ok(this);
    };
    let cb_bits = cb.raw_bits();
    let id = emitter_id_of(vm, this);
    let (removed, roots) = EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        if let Some(data) = map.get_mut(&id) {
            if let Some(list) = data.events.get_mut(&name) {
                if let Some(pos) = list.iter().rposition(|listener| {
                    listener
                        .callback
                        .get()
                        .is_some_and(|value| value.raw_bits() == cb_bits)
                }) {
                    list.remove(pos);
                    if list.is_empty() {
                        data.events.remove(&name);
                    }
                    return (true, live_listener_roots(data, &name));
                }
            }
        }
        (false, Vec::new())
    });
    if removed {
        sync_listener_roots(vm, this, &name, &roots)?;
    }
    Ok(this)
}

fn emit_event(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    throw_on_unhandled_error: bool,
) -> Result<JsValue, JsValue> {
    let name = req_event_name(vm, args, 0)?;
    let event_args = args.get(1..).unwrap_or_default();
    Ok(vm.bool(emit_named_event(
        vm,
        this,
        &name,
        event_args,
        throw_on_unhandled_error,
    )?))
}

fn emit_named_event(
    vm: &JsVm,
    this: JsValue,
    name: &str,
    event_args: &[JsValue],
    throw_on_unhandled_error: bool,
) -> Result<bool, JsValue> {
    let Some(id) = existing_emitter_id(vm, this) else {
        if throw_on_unhandled_error && name == "error" {
            let err = event_args.first().copied().unwrap_or_else(|| {
                vm.create_error(ErrorKind::Error, "Unhandled 'error' event", None)
            });
            return Err(err);
        }
        return Ok(false);
    };
    let (listeners, roots_to_sync) = EMITTERS.with(|m| {
        let mut map = m.borrow_mut();
        let Some(data) = map.get_mut(&id) else {
            return (ListenerSnapshot::Empty, None);
        };
        let Some(list) = data.events.get_mut(name) else {
            return (ListenerSnapshot::Empty, None);
        };

        let snapshot: Vec<ListenerSnapshotEntry> = list
            .iter()
            .filter_map(|listener| listener.callback.get().map(ListenerSnapshotEntry::new))
            .collect();
        let remove_inactive =
            snapshot.len() != list.len() || list.iter().any(|listener| listener.once);
        let roots = if remove_inactive {
            list.retain(|listener| !listener.once && listener.callback.get().is_some());
            let roots: Vec<JsRoot> = list
                .iter()
                .filter_map(|listener| listener.callback.get().map(JsValue::root))
                .collect();
            if list.is_empty() {
                data.events.remove(name);
            }
            Some(roots)
        } else {
            None
        };
        let listeners = match snapshot.len() {
            0 => ListenerSnapshot::Empty,
            1 => ListenerSnapshot::One(snapshot.into_iter().next().unwrap()),
            _ => ListenerSnapshot::Many(snapshot),
        };
        (listeners, roots)
    });

    if let Some(roots) = roots_to_sync {
        sync_listener_roots(vm, this, name, &roots)?;
    }

    if matches!(listeners, ListenerSnapshot::Empty) {
        if throw_on_unhandled_error && name == "error" {
            let err = event_args.first().copied().unwrap_or_else(|| {
                vm.create_error(ErrorKind::Error, "Unhandled 'error' event", None)
            });
            return Err(err);
        }
        return Ok(false);
    }

    match listeners {
        ListenerSnapshot::Empty => unreachable!("empty listener snapshot returned above"),
        ListenerSnapshot::One(listener) => {
            vm.call(listener.callback.value(), this, event_args)?;
        }
        ListenerSnapshot::Many(listeners) => {
            for listener in listeners {
                vm.call(listener.callback.value(), this, event_args)?;
            }
        }
    }
    Ok(true)
}

fn req_event_name(vm: &JsVm, args: &[JsValue], idx: usize) -> Result<String, JsValue> {
    let val = args.get(idx).copied().unwrap_or_else(JsValue::undefined);
    if val.kind() == eno_js::ValueKind::Symbol {
        return Ok(val.describe());
    }
    vm.to_utf8(val)
}

pub fn register_events(vm: &JsVm) -> Result<JsValue, JsValue> {
    const CTOR_KEY: &str = "__enoEventEmitterConstructor";
    let global = vm.global();
    if let Ok(ctor) = vm.get(global, CTOR_KEY) {
        if ctor.is_function() {
            return Ok(ctor);
        }
    }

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

    vm.define_readonly(global, CTOR_KEY, ctor, false)?;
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
        vm.set_method(this, "stopImmediatePropagation", 0, |vm, _, _| {
            Ok(vm.undefined())
        })?;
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
        let canceled = vm
            .get(ev, "defaultPrevented")
            .map(|v| v.to_bool())
            .unwrap_or(false);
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
    vm.set(
        sig_proto,
        "addEventListener",
        vm.get(et_proto, "addEventListener")?,
    )?;
    vm.set(
        sig_proto,
        "removeEventListener",
        vm.get(et_proto, "removeEventListener")?,
    )?;
    vm.set(
        sig_proto,
        "dispatchEvent",
        vm.get(et_proto, "dispatchEvent")?,
    )?;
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
            .unwrap_or_else(|| {
                vm.create_error(
                    ErrorKind::Error,
                    "AbortError: The operation was aborted",
                    Some("AbortError"),
                )
            });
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
                .unwrap_or_else(|| {
                    vm.create_error(
                        ErrorKind::Error,
                        "AbortError: The operation was aborted",
                        Some("AbortError"),
                    )
                });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collected_emitters_release_listener_registry_entries() {
        let vm = JsVm::new().expect("create VM");
        let vm_key = vm.dispatch_id();
        let ctor = register_events(&vm).expect("register EventEmitter");
        vm.set(vm.global(), "EventEmitter", ctor)
            .expect("expose EventEmitter");
        vm.eval_script(
            "(() => { const emitter = new EventEmitter(); emitter.on('request', () => {}); })()",
            "event-emitter-gc.js",
        )
        .expect("create temporary emitter");

        let first_id = VM_EMITTER_IDS
            .with(|ids| {
                ids.borrow()
                    .get(&vm_key)
                    .and_then(|ids| ids.iter().next().copied())
            })
            .expect("register first emitter");
        assert!(EMITTERS.with(|emitters| emitters.borrow().contains_key(&first_id)));

        for _ in 0..3 {
            vm.collect_garbage();
            vm.drain_finalizers();
        }

        assert!(
            !EMITTERS.with(|emitters| emitters.borrow().contains_key(&first_id)),
            "finalized emitter should release its Rust listener registry entry",
        );
        assert!(
            VM_EMITTER_HOOKS.with(|hooks| hooks.borrow().contains(&vm_key)),
            "the VM finalizer hook should remain registered after an emitter is collected",
        );

        vm.eval_script(
            "(() => { const emitter = new EventEmitter(); emitter.on('request', () => {}); })()",
            "event-emitter-gc-again.js",
        )
        .expect("create another temporary emitter");

        let second_id = VM_EMITTER_IDS
            .with(|ids| {
                ids.borrow()
                    .get(&vm_key)
                    .and_then(|ids| ids.iter().next().copied())
            })
            .expect("register second emitter");
        assert_ne!(first_id, second_id);
        assert!(EMITTERS.with(|emitters| emitters.borrow().contains_key(&second_id)));

        for _ in 0..3 {
            vm.collect_garbage();
            vm.drain_finalizers();
        }

        assert!(
            !EMITTERS.with(|emitters| emitters.borrow().contains_key(&second_id)),
            "a later emitter should also release its Rust listener registry entry",
        );
    }
}
