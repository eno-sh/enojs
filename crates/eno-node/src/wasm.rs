use std::cell::{Cell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use eno_js::{BufferKind, ErrorKind, JsRoot, JsValue, JsVm, JsWeak, PropDescSpec};
use libgc_api::ForeignCellRoot;
use libwasm_engine::module::{ExternalKind, ImportDescription, Module};
use libwasm_engine::runtime::heap::Visitor as StoreVisitor;
use libwasm_engine::runtime::{
    ExternValue, FunctionAddress, FunctionKind, GlobalAddress, HostFunction, HostOutcome,
    InstanceAddress, InstantiationError, MarkedValues, MemoryAddress, Store, TableAddress,
    TagAddress, Trap, Value as WasmValue,
};
use libwasm_engine::types::{
    AddressType as CoreAddressType, FuncType, GlobalType, HeapType, Limits, MemoryType, RefType,
    TableType, ValType,
};

const I31_REFERENCE_BIT: u64 = 0b01;
const HOST_REFERENCE_TAG: u64 = 0b10;
const REFERENCE_TAG_MASK: u64 = 0b11;

thread_local! {
    static ACTIVE_VM: Cell<*const JsVm> = const { Cell::new(std::ptr::null()) };
}

struct ActiveVmGuard {
    prev: *const JsVm,
}

impl Drop for ActiveVmGuard {
    fn drop(&mut self) {
        ACTIVE_VM.with(|c| c.set(self.prev));
    }
}

fn with_active_vm<R>(vm: &JsVm, f: impl FnOnce() -> R) -> R {
    let prev = ACTIVE_VM.with(|c| {
        let p = c.get();
        c.set(std::ptr::from_ref(vm));
        p
    });
    let _guard = ActiveVmGuard { prev };
    f()
}

fn active_vm<'a>() -> Option<&'a JsVm> {
    let ptr = ACTIVE_VM.with(|c| c.get());
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &*ptr })
    }
}

#[derive(Clone, Copy)]
enum WasmHandle {
    Module(u64),
    Function(FunctionAddress),
    Memory(MemoryAddress),
    Table(TableAddress),
    Global(GlobalAddress),
    Instance,
}

#[derive(Clone, Copy)]
enum WasmErrorKind {
    Compile,
    Link,
    Runtime,
}

struct WasmLiveState {
    _js_tag_root: ForeignCellRoot,
    store: Box<Store>,
    js_tag: TagAddress,
    compile_error_ctor: JsRoot,
    link_error_ctor: JsRoot,
    runtime_error_ctor: JsRoot,
    module_proto: JsRoot,
    instance_proto: JsRoot,
    memory_proto: JsRoot,
    table_proto: JsRoot,
    global_proto: JsRoot,
    keep_alive: JsRoot,
    memory_buffers: JsRoot,
    meta_map: JsRoot,
    wm_get: JsRoot,
    wm_set: JsRoot,
    bigint_as_int64: JsRoot,
    promise_resolve: JsRoot,
    sym_iterator: JsRoot,
    wrappers: HashMap<usize, JsWeak>,
    modules: HashMap<u64, (JsWeak, Arc<Module>)>,
    handles: HashMap<u64, (JsWeak, WasmHandle)>,
    next_id: u64,
    next_prune_at: usize,
}

impl Drop for WasmLiveState {
    fn drop(&mut self) {
        self.store.memory_grow_callback = None;
    }
}

struct WasmVmState {
    live: UnsafeCell<Option<WasmLiveState>>,
}

impl WasmVmState {
    fn live_mut(&self) -> Option<&mut WasmLiveState> {
        unsafe { &mut *self.live.get() }.as_mut()
    }

    fn shutdown(&self) {
        let taken = unsafe { &mut *self.live.get() }.take();
        drop(taken);
    }
}

fn wm_get(vm: &JsVm, live: &WasmLiveState, map: &JsRoot, key: JsValue) -> Result<JsValue, JsValue> {
    vm.call(live.wm_get.value(), map.value(), &[key])
}

fn wm_set(
    vm: &JsVm,
    live: &WasmLiveState,
    map: &JsRoot,
    key: JsValue,
    val: JsValue,
) -> Result<(), JsValue> {
    vm.call(live.wm_set.value(), map.value(), &[key, val])?;
    Ok(())
}

fn call_method(
    vm: &JsVm,
    obj: JsValue,
    name: &str,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let method = vm.get(obj, name)?;
    if !method.is_function() {
        return vm.throw_type_error(&format!("Property '{name}' is not a function"));
    }
    vm.call(method, obj, args)
}

fn alloc_id(live: &mut WasmLiveState) -> u64 {
    let id = live.next_id;
    live.next_id = live.next_id.wrapping_add(1);
    id
}

fn decode_u64_id(vm: &JsVm, val: JsValue) -> Option<u64> {
    if val.is_undefined() || val.is_null() {
        return None;
    }
    let mut words = [0u64; 1];
    let (is_neg, count) = vm.bigint_to_words(val, Some(&mut words))?;
    if is_neg || count > 1 {
        return None;
    }
    Some(if count == 0 { 0 } else { words[0] })
}

fn set_handle(
    vm: &JsVm,
    live: &mut WasmLiveState,
    obj: JsValue,
    handle: WasmHandle,
) -> Result<(), JsValue> {
    if live.handles.len() >= live.next_prune_at {
        live.handles.retain(|_, (weak, _)| weak.get().is_some());
        live.next_prune_at = live.handles.len() * 2 + 64;
    }
    let id = alloc_id(live);
    live.handles.insert(id, (JsWeak::new(obj), handle));
    let id_val = vm.bigint_u64(id);
    wm_set(vm, live, &live.meta_map, obj, id_val)
}

fn get_handle(vm: &JsVm, live: &WasmLiveState, obj: JsValue) -> Option<WasmHandle> {
    if !obj.is_object_like() {
        return None;
    }
    let id_val = wm_get(vm, live, &live.meta_map, obj).ok()?;
    let id = decode_u64_id(vm, id_val)?;
    live.handles.get(&id).map(|(_, h)| *h)
}

fn register_entity_wrapper(
    vm: &JsVm,
    live: &mut WasmLiveState,
    obj: JsValue,
    wasm_cell: *mut c_void,
    handle: WasmHandle,
) -> Result<JsValue, JsValue> {
    let owner = vm.wasm_owner_create(wasm_cell)?;
    wm_set(vm, live, &live.keep_alive, obj, owner)?;
    if live.wrappers.len() >= live.next_prune_at {
        live.wrappers.retain(|_, weak| weak.get().is_some());
    }
    live.wrappers.insert(wasm_cell as usize, JsWeak::new(obj));
    set_handle(vm, live, obj, handle)?;
    Ok(owner)
}

fn make_wasm_error(vm: &JsVm, live: &WasmLiveState, kind: WasmErrorKind, msg: &str) -> JsValue {
    let ctor = match kind {
        WasmErrorKind::Compile => live.compile_error_ctor.value(),
        WasmErrorKind::Link => live.link_error_ctor.value(),
        WasmErrorKind::Runtime => live.runtime_error_ctor.value(),
    };
    vm.construct(ctor, &[vm.string(msg)])
        .unwrap_or_else(|e| e)
}

fn throw_wasm<T>(
    vm: &JsVm,
    live: &WasmLiveState,
    kind: WasmErrorKind,
    msg: &str,
) -> Result<T, JsValue> {
    Err(make_wasm_error(vm, live, kind, msg))
}

fn throw_trap<T>(vm: &JsVm, state: &Rc<WasmVmState>, trap: Trap) -> Result<T, JsValue> {
    let Some(live) = state.live_mut() else {
        return vm.throw_error("WebAssembly VM destroyed");
    };
    match trap {
        Trap::UncaughtException(exception_ref) => {
            let tag = live.store.exception(exception_ref).tag;
            if tag == live.js_tag {
                let payload = live.store.exception_values(exception_ref)[0];
                let js_val = to_js_value(vm, state, payload, externref_val_type())?;
                return Err(js_val);
            }
            throw_wasm(vm, live, WasmErrorKind::Runtime, "Uncaught WebAssembly exception")
        }
        other => throw_wasm(vm, live, WasmErrorKind::Runtime, &other.message()),
    }
}

fn throw_instantiation_error<T>(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    err: InstantiationError,
) -> Result<T, JsValue> {
    match err {
        InstantiationError::Link(msg) => {
            let live = state
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            throw_wasm(vm, live, WasmErrorKind::Link, &msg)
        }
        InstantiationError::Trap(trap) => throw_trap(vm, state, trap),
    }
}

fn externref_val_type() -> ValType {
    ValType::Ref(RefType {
        nullable: true,
        heap: HeapType::Extern,
    })
}

fn extract_buffer_source(vm: &JsVm, val: JsValue) -> Result<Vec<u8>, JsValue> {
    let info = vm.buffer_info(val);
    match info.kind {
        BufferKind::None => {
            return vm.throw_type_error("Argument must be an ArrayBuffer or ArrayBufferView");
        }
        BufferKind::ArrayBuffer => {
            if vm.is_detached_arraybuffer(val) {
                return vm.throw_type_error("ArrayBuffer is detached");
            }
        }
        BufferKind::TypedArray | BufferKind::DataView => {
            if vm.is_detached_arraybuffer(info.array_buffer) {
                return vm.throw_type_error("Underlying ArrayBuffer is detached");
            }
        }
    }
    if info.byte_len == 0 {
        return Ok(Vec::new());
    }
    if info.data.is_null() {
        return vm.throw_type_error("Invalid ArrayBuffer or view");
    }
    let slice = unsafe { std::slice::from_raw_parts(info.data, info.byte_len) };
    Ok(slice.to_vec())
}

fn f64_to_i32_wrapping(n: f64) -> i32 {
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    let int = n.trunc().rem_euclid(4294967296.0);
    (int as u32) as i32
}

fn js_to_i64(vm: &JsVm, live: &WasmLiveState, val: JsValue) -> Result<i64, JsValue> {
    let bi = vm.call(
        live.bigint_as_int64.value(),
        vm.undefined(),
        &[vm.int32(64), val],
    )?;
    let mut words = [0u64; 1];
    let Some((is_neg, count)) = vm.bigint_to_words(bi, Some(&mut words)) else {
        return vm.throw_type_error("Failed to convert BigInt to i64");
    };
    let mag = if count == 0 { 0 } else { words[0] };
    Ok(if is_neg {
        (0u64.wrapping_sub(mag)) as i64
    } else {
        mag as i64
    })
}

fn address_value_to_u64(vm: &JsVm, val: JsValue, address64: bool) -> Result<u64, JsValue> {
    if address64 {
        let mut words = [0u64; 2];
        let Some((is_neg, count)) = vm.bigint_to_words(val, Some(&mut words)) else {
            return vm.throw_type_error("Expected BigInt for 64-bit address");
        };
        if is_neg || count > 1 {
            return vm.throw_type_error("64-bit WebAssembly address value out of range");
        }
        return Ok(if count == 0 { 0 } else { words[0] });
    }
    let n = vm.to_number(val)?;
    if !n.is_finite() {
        return vm.throw_type_error("WebAssembly address value must be finite");
    }
    let t = n.trunc();
    if t < 0.0 || t > u32::MAX as f64 {
        return vm.throw_type_error("WebAssembly address value out of range");
    }
    Ok(t as u64)
}

fn u64_to_address_value(vm: &JsVm, val: u64, address64: bool) -> JsValue {
    if address64 {
        vm.bigint_u64(val)
    } else {
        vm.number(val as f64)
    }
}

fn value_type_in_store(store: &mut Store, module: &Arc<Module>, ty: ValType) -> ValType {
    let ValType::Ref(RefType {
        nullable,
        heap: HeapType::Concrete(index),
    }) = ty
    else {
        return ty;
    };
    let identities = store.module_type_identities_of(module);
    ValType::Ref(RefType {
        nullable,
        heap: HeapType::Concrete(identities[index as usize]),
    })
}

fn func_type_in_store(store: &mut Store, module: &Arc<Module>, type_index: u32) -> FuncType {
    let ty = module.types[type_index as usize]
        .as_func()
        .expect("function type expected")
        .clone();
    FuncType {
        params: ty
            .params
            .iter()
            .map(|&t| value_type_in_store(store, module, t))
            .collect(),
        results: ty
            .results
            .iter()
            .map(|&t| value_type_in_store(store, module, t))
            .collect(),
    }
}

fn global_type_in_store(store: &mut Store, module: &Arc<Module>, ty: GlobalType) -> GlobalType {
    GlobalType {
        value: value_type_in_store(store, module, ty.value),
        mutable: ty.mutable,
    }
}

fn is_function_reference_type(store: &Store, heap: HeapType) -> bool {
    match heap {
        HeapType::Concrete(id) => store.is_function_type(id),
        HeapType::Func | HeapType::NoFunc => true,
        _ => false,
    }
}

fn matches_v128_or_exnref(ty: ValType) -> bool {
    matches!(
        ty,
        ValType::V128
            | ValType::Ref(RefType {
                heap: HeapType::Exn | HeapType::NoExn,
                ..
            })
    )
}

fn i31_reference_of(val: JsValue) -> Option<u64> {
    const I31_MIN: f64 = -((1_i64 << 30) as f64);
    const I31_MAX: f64 = ((1_i64 << 30) - 1) as f64;
    let n = val.as_f64()?;
    if !(I31_MIN..=I31_MAX).contains(&n) || n != n.trunc() || (n == 0.0 && n.is_sign_negative()) {
        return None;
    }
    Some((u64::from((n as i32 as u32) & 0x7fff_ffff) << 1) | I31_REFERENCE_BIT)
}

fn internalized_reference_of(vm: &JsVm, val: JsValue) -> u64 {
    if let Some(i31) = i31_reference_of(val) {
        return i31;
    }
    vm.wasm_box_value(val)
}

fn to_webassembly_value(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    val: JsValue,
    ty: ValType,
) -> Result<WasmValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm VM destroyed", None))?;
    Ok(match ty {
        ValType::I32 => WasmValue::I32(f64_to_i32_wrapping(vm.to_number(val)?)),
        ValType::I64 => WasmValue::I64(js_to_i64(vm, live, val)?),
        ValType::F32 => WasmValue::F32((vm.to_number(val)? as f32).to_bits()),
        ValType::F64 => WasmValue::F64(vm.to_number(val)?.to_bits()),
        ValType::V128 => {
            return vm.throw_type_error("Cannot convert JavaScript value to v128");
        }
        ValType::Ref(ref_ty) => {
            if val.is_null() {
                if !ref_ty.nullable {
                    return vm.throw_type_error("Cannot convert null to non-nullable reference");
                }
                WasmValue::Ref(0)
            } else {
                match ref_ty.heap {
                    HeapType::Exn | HeapType::NoExn => {
                        return vm.throw_type_error(
                            "Cannot convert JavaScript value to exception reference",
                        );
                    }
                    HeapType::NoFunc | HeapType::NoExtern | HeapType::None | HeapType::Bottom => {
                        return vm.throw_type_error("Only null converts to a bottom reference type");
                    }
                    HeapType::Extern => WasmValue::Ref(internalized_reference_of(vm, val)),
                    _ if is_function_reference_type(&live.store, ref_ty.heap) => {
                        if val.is_function() {
                            if let Some(WasmHandle::Function(func_addr)) = get_handle(vm, live, val)
                            {
                                let r = live.store.function_reference(func_addr);
                                if live.store.reference_matches(r, ref_ty.heap) {
                                    return Ok(WasmValue::Ref(r));
                                }
                            }
                        }
                        return vm.throw_type_error(
                            "Cannot convert value to a WebAssembly function reference",
                        );
                    }
                    _ => {
                        let r = internalized_reference_of(vm, val);
                        if !live.store.reference_matches(r, ref_ty.heap) {
                            return vm.throw_type_error(
                                "Cannot convert value to WebAssembly reference of this type",
                            );
                        }
                        WasmValue::Ref(r)
                    }
                }
            }
        }
    })
}

fn default_webassembly_value(vm: &JsVm, ty: ValType) -> Option<WasmValue> {
    if ty == externref_val_type() {
        return Some(WasmValue::Ref(vm.wasm_box_value(vm.undefined())));
    }
    match ty {
        ValType::Ref(RefType {
            nullable: false, ..
        }) => None,
        _ => Some(WasmValue::default_for(ty)),
    }
}

fn to_js_value(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    val: WasmValue,
    ty: ValType,
) -> Result<JsValue, JsValue> {
    let reference = match val {
        WasmValue::I32(v) => return Ok(vm.int32(v)),
        WasmValue::I64(v) => return Ok(vm.bigint_i64(v)),
        WasmValue::F32(bits) => return Ok(vm.number(f64::from(f32::from_bits(bits)))),
        WasmValue::F64(bits) => return Ok(vm.number(f64::from_bits(bits))),
        WasmValue::V128(_) => {
            return vm.throw_type_error("Cannot convert WebAssembly v128 value to JavaScript");
        }
        WasmValue::Ref(r) => r,
    };
    let ValType::Ref(ref_ty) = ty else {
        return vm.throw_type_error("Invalid reference value");
    };
    if matches!(ref_ty.heap, HeapType::Exn | HeapType::NoExn) {
        return vm.throw_type_error("Cannot convert WebAssembly exception reference to JavaScript");
    }
    if reference == 0 {
        return Ok(vm.null());
    }
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm VM destroyed", None))?;
    if is_function_reference_type(&live.store, ref_ty.heap) {
        let func_addr = live
            .store
            .function_from_reference(reference)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Invalid function ref", None))?;
        return wrap_function(vm, state, func_addr);
    }
    if reference & I31_REFERENCE_BIT != 0 {
        return Ok(vm.int32((reference as u32 as i32) >> 1));
    }
    if reference & REFERENCE_TAG_MASK == HOST_REFERENCE_TAG {
        return Ok(JsVm::wasm_unbox_value(reference));
    }
    Ok(vm.undefined())
}

fn results_to_js_value(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    results: &[WasmValue],
    types: &[ValType],
) -> Result<JsValue, JsValue> {
    match results {
        [] => Ok(vm.undefined()),
        [single] => to_js_value(vm, state, *single, types[0]),
        _ => {
            let mut vals = Vec::with_capacity(results.len());
            for (r, &ty) in results.iter().zip(types) {
                vals.push(to_js_value(vm, state, *r, ty)?);
            }
            Ok(vm.create_array(&vals))
        }
    }
}

fn refresh_memory_buffer(
    vm: &JsVm,
    live: &mut WasmLiveState,
    mem_obj: JsValue,
    mem_addr: MemoryAddress,
) -> Result<JsValue, JsValue> {
    let old = wm_get(vm, live, &live.memory_buffers, mem_obj)?;
    if !old.is_undefined() && !vm.is_detached_arraybuffer(old) {
        let _ = vm.detach_array_buffer(old);
    }
    let mut owner = wm_get(vm, live, &live.keep_alive, mem_obj)?;
    if owner.is_undefined() {
        owner = register_entity_wrapper(
            vm,
            live,
            mem_obj,
            mem_addr.cell().cast(),
            WasmHandle::Memory(mem_addr),
        )?;
    }
    let mem = live.store.memory(mem_addr);
    let handle_bits = mem.primitive_storage_handle();
    let byte_len = mem.size();
    let ab = vm.create_array_buffer_from_external_storage(owner, handle_bits, byte_len)?;
    wm_set(vm, live, &live.memory_buffers, mem_obj, ab)?;
    Ok(ab)
}

fn wrap_memory(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    mem_addr: MemoryAddress,
    proto_override: Option<JsValue>,
) -> Result<JsValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    if proto_override.is_none() {
        if let Some(existing) = live
            .wrappers
            .get(&(mem_addr.cell() as usize))
            .and_then(JsWeak::get)
        {
            return Ok(existing);
        }
    }
    let obj = vm.create_object();
    let proto = proto_override.unwrap_or_else(|| live.memory_proto.value());
    vm.set_prototype(obj, proto)?;
    register_entity_wrapper(
        vm,
        live,
        obj,
        mem_addr.cell().cast(),
        WasmHandle::Memory(mem_addr),
    )?;
    refresh_memory_buffer(vm, live, obj, mem_addr)?;
    Ok(obj)
}

fn wrap_table(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    table_addr: TableAddress,
    proto_override: Option<JsValue>,
) -> Result<JsValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    if proto_override.is_none() {
        if let Some(existing) = live
            .wrappers
            .get(&(table_addr.cell() as usize))
            .and_then(JsWeak::get)
        {
            return Ok(existing);
        }
    }
    let obj = vm.create_object();
    let proto = proto_override.unwrap_or_else(|| live.table_proto.value());
    vm.set_prototype(obj, proto)?;
    register_entity_wrapper(
        vm,
        live,
        obj,
        table_addr.cell().cast(),
        WasmHandle::Table(table_addr),
    )?;
    Ok(obj)
}

fn wrap_global(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    global_addr: GlobalAddress,
    proto_override: Option<JsValue>,
) -> Result<JsValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    if proto_override.is_none() {
        if let Some(existing) = live
            .wrappers
            .get(&(global_addr.cell() as usize))
            .and_then(JsWeak::get)
        {
            return Ok(existing);
        }
    }
    let obj = vm.create_object();
    let proto = proto_override.unwrap_or_else(|| live.global_proto.value());
    vm.set_prototype(obj, proto)?;
    register_entity_wrapper(
        vm,
        live,
        obj,
        global_addr.cell().cast(),
        WasmHandle::Global(global_addr),
    )?;
    Ok(obj)
}

fn wrap_function(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    func_addr: FunctionAddress,
) -> Result<JsValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    if let Some(existing) = live
        .wrappers
        .get(&(func_addr.cell() as usize))
        .and_then(JsWeak::get)
    {
        return Ok(existing);
    }
    let (ty, name) = {
        let f = live.store.function(func_addr);
        let idx = match &f.kind {
            FunctionKind::Wasm { index, .. } => *index,
            FunctionKind::Host(cb) => {
                let ptr = cb.user_data();
                if ptr.is_null() {
                    0
                } else {
                    unsafe { *ptr.cast::<u32>() }
                }
            }
        };
        (f.ty.clone(), idx.to_string())
    };
    let arity = ty.params.len() as i32;
    let state_weak = Rc::downgrade(state);
    let func_obj = vm.create_function(&name, arity, move |vm, _this, args| {
        let Some(state) = state_weak.upgrade() else {
            return vm.throw_error("WebAssembly VM destroyed");
        };
        if ty.params.iter().chain(&ty.results).any(|&t| matches_v128_or_exnref(t)) {
            return vm.throw_type_error(
                "Cannot call WebAssembly function with v128 or exnref parameter or result",
            );
        }
        let mut wasm_args = Vec::with_capacity(ty.params.len());
        for (i, &p_ty) in ty.params.iter().enumerate() {
            let a = args.get(i).copied().unwrap_or_else(JsValue::undefined);
            wasm_args.push(to_webassembly_value(vm, &state, a, p_ty)?);
        }
        let res = with_active_vm(vm, || {
            let Some(live) = state.live_mut() else {
                return Err(Trap::Host("WebAssembly VM destroyed".to_string()));
            };
            live.store.invoke(func_addr, &wasm_args)
        });
        let values = match res {
            Ok(v) => v,
            Err(trap) => return throw_trap(vm, &state, trap),
        };
        results_to_js_value(vm, &state, &values, &ty.results)
    })?;
    register_entity_wrapper(
        vm,
        live,
        func_obj,
        func_addr.cell().cast(),
        WasmHandle::Function(func_addr),
    )?;
    Ok(func_obj)
}

struct JsHostFunction {
    state: Weak<WasmVmState>,
    fn_raw: u64,
    ty: FuncType,
    index: u32,
}

impl HostFunction for JsHostFunction {
    fn visit_edges(&self, visitor: &StoreVisitor) {
        JsVm::gc_visitor_visit_val(visitor.raw().cast(), JsValue::from_raw(self.fn_raw));
    }

    fn user_data(&self) -> *mut c_void {
        std::ptr::from_ref(&self.index).cast_mut().cast()
    }

    fn call(&self, store: &mut Store, arguments: &[WasmValue]) -> Result<HostOutcome, Trap> {
        let Some(vm) = active_vm() else {
            return Err(Trap::Host("No active JavaScript VM for host callback".to_string()));
        };
        let Some(state) = self.state.upgrade() else {
            return Err(Trap::Host("WebAssembly VM destroyed".to_string()));
        };
        let mut make_js_trap = |err: JsValue| -> Trap {
            if let Ok(payload) = to_webassembly_value(vm, &state, err, externref_val_type()) {
                let js_tag = state
                    .live_mut()
                    .map(|l| l.js_tag)
                    .expect("live while calling host function");
                return Trap::UncaughtException(store.allocate_exception_with_values(js_tag, &[payload]));
            }
            Trap::Host("Uncaught JavaScript exception".to_string())
        };

        if self
            .ty
            .params
            .iter()
            .chain(&self.ty.results)
            .any(|&t| matches_v128_or_exnref(t))
        {
            let err = vm.create_error(
                ErrorKind::TypeError,
                "Cannot call JS host function with v128 or exnref parameter or result",
                None,
            );
            return Err(make_js_trap(err));
        }

        let mut js_args = Vec::with_capacity(arguments.len());
        for (&arg, &p_ty) in arguments.iter().zip(&self.ty.params) {
            match to_js_value(vm, &state, arg, p_ty) {
                Ok(v) => js_args.push(v),
                Err(err) => return Err(make_js_trap(err)),
            }
        }

        let ret = match vm.call(JsValue::from_raw(self.fn_raw), vm.undefined(), &js_args) {
            Ok(v) => v,
            Err(err) => return Err(make_js_trap(err)),
        };

        if self.ty.results.is_empty() {
            return Ok(HostOutcome::Return(MarkedValues::default()));
        }
        if self.ty.results.len() == 1 {
            let v = match to_webassembly_value(vm, &state, ret, self.ty.results[0]) {
                Ok(v) => v,
                Err(err) => return Err(make_js_trap(err)),
            };
            return Ok(HostOutcome::Return(MarkedValues::of_types(
                store,
                &[v],
                &self.ty.results,
            )));
        }

        let iter_sym = match state.live_mut() {
            Some(l) => l.sym_iterator.value(),
            None => return Err(Trap::Host("WebAssembly VM destroyed".to_string())),
        };
        let iter_fn = match vm.get_val(ret, iter_sym) {
            Ok(f) if f.is_function() => f,
            Ok(_) => {
                let err = vm.create_error(
                    ErrorKind::TypeError,
                    "Multi-value return must be iterable",
                    None,
                );
                return Err(make_js_trap(err));
            }
            Err(err) => return Err(make_js_trap(err)),
        };
        let iter = match vm.call(iter_fn, ret, &[]) {
            Ok(it) => it,
            Err(err) => return Err(make_js_trap(err)),
        };
        let mut out = Vec::with_capacity(self.ty.results.len());
        for &r_ty in &self.ty.results {
            let item = if iter.is_object_like() {
                match call_method(vm, iter, "next", &[]) {
                    Ok(step) => match vm.get(step, "value") {
                        Ok(v) => v,
                        Err(err) => return Err(make_js_trap(err)),
                    },
                    Err(err) => return Err(make_js_trap(err)),
                }
            } else {
                let err = vm.create_error(
                    ErrorKind::TypeError,
                    "Iterator result must be an object",
                    None,
                );
                return Err(make_js_trap(err));
            };
            match to_webassembly_value(vm, &state, item, r_ty) {
                Ok(v) => out.push(v),
                Err(err) => return Err(make_js_trap(err)),
            }
        }
        Ok(HostOutcome::Return(MarkedValues::of_types(
            store,
            &out,
            &self.ty.results,
        )))
    }
}

fn read_imports(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    module: &Arc<Module>,
    import_obj: Option<JsValue>,
) -> Result<(Vec<ExternValue>, Option<eno_wasm::WasiHostBundle>), JsValue> {
    if module.imports.is_empty() {
        return Ok((Vec::new(), None));
    }

    let auto_host_eligible = module.imports.iter().all(|imp| {
        imp.module == "wasi_snapshot_preview1"
            || imp.module == "wasi_unstable"
            || imp.module == "eno"
            || imp.module.starts_with("eno:")
    });

    if import_obj.is_none() && !auto_host_eligible {
        return vm.throw_type_error("importObject must be provided when module has imports");
    }
    if let Some(obj) = import_obj {
        if !obj.is_object_like() {
            return vm.throw_type_error("importObject must be an object");
        }
    }

    let mut wasi_bundle: Option<eno_wasm::WasiHostBundle> = None;
    let mut out = Vec::with_capacity(module.imports.len());
    let mut imported_fn_count: u32 = 0;

    for import in &module.imports {
        let mut js_val_opt = None;
        if let Some(obj) = import_obj {
            let mod_val = vm.get(obj, &import.module)?;
            if mod_val.is_object_like() {
                let v = vm.get(mod_val, &import.name)?;
                if !v.is_undefined() {
                    js_val_opt = Some(v);
                }
            } else if !(import.module == "wasi_snapshot_preview1"
                || import.module == "wasi_unstable"
                || import.module == "eno"
                || import.module.starts_with("eno:"))
            {
                return vm.throw_type_error(&format!(
                    "importObject[\"{}\"] must be an object",
                    import.module
                ));
            }
        }

        if js_val_opt.is_none()
            && (import.module == "wasi_snapshot_preview1"
                || import.module == "wasi_unstable"
                || import.module == "eno"
                || import.module.starts_with("eno:"))
        {
            let live = state
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let bundle = wasi_bundle.get_or_insert_with(|| {
                let mut cfg = eno_wasm::WasiConfig::default();
                if let Some(obj) = import_obj {
                    if let Ok(wmod) = vm.get(obj, "wasi_snapshot_preview1") {
                        if let Ok(opts) = vm.get(wmod, "__enoWasiOptions") {
                            if opts.is_object_like() {
                                if let Ok(args_val) = vm.get(opts, "args") {
                                    if let Ok(len_v) = vm.get(args_val, "length") {
                                        let len = vm.to_number(len_v).unwrap_or(0.0) as u32;
                                        cfg.args.clear();
                                        for i in 0..len {
                                            if let Ok(item) = vm.get_index(args_val, i) {
                                                if let Ok(s) = vm.to_utf8(item) {
                                                    cfg.args.push(s);
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Ok(env_val) = vm.get(opts, "env") {
                                    if env_val.is_object_like() {
                                        if let Ok(keys) = vm.keys(env_val) {
                                            cfg.env.clear();
                                            for k in keys {
                                                if let Ok(v) = vm.get(env_val, &k) {
                                                    if !v.is_undefined() {
                                                        if let Ok(vs) = vm.to_utf8(v) {
                                                            cfg.env.push((k, vs));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Ok(pre_val) = vm.get(opts, "preopens") {
                                    if pre_val.is_object_like() {
                                        if let Ok(keys) = vm.keys(pre_val) {
                                            cfg.preopens.clear();
                                            for k in keys {
                                                if let Ok(v) = vm.get(pre_val, &k) {
                                                    if let Ok(vs) = vm.to_utf8(v) {
                                                        cfg.preopens.push((k, std::path::PathBuf::from(vs)));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                eno_wasm::WasiHostBundle::new(cfg)
            });
            if let Some(ext) = bundle.resolve_import(
                &mut live.store,
                module,
                &import.module,
                &import.name,
                &import.description,
            ) {
                out.push(ext);
                continue;
            }
        }

        let Some(val) = js_val_opt else {
            return vm.throw_type_error(&format!(
                "Missing import {}.{}",
                import.module, import.name
            ));
        };

        let live = state
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;

        match &import.description {
            ImportDescription::Function(type_idx) => {
                if !val.is_function() {
                    return throw_wasm(
                        vm,
                        live,
                        WasmErrorKind::Link,
                        &format!("Import {}.{} is not a function", import.module, import.name),
                    );
                }
                let func_addr =
                    if let Some(WasmHandle::Function(addr)) = get_handle(vm, live, val) {
                        addr
                    } else {
                        let f_ty = func_type_in_store(&mut live.store, module, *type_idx);
                        let host = Rc::new(JsHostFunction {
                            state: Rc::downgrade(state),
                            fn_raw: val.raw(),
                            ty: f_ty.clone(),
                            index: imported_fn_count,
                        });
                        live.store.allocate_host_function(f_ty, host)
                    };
                imported_fn_count += 1;
                out.push(ExternValue::Function(func_addr));
            }
            ImportDescription::Global(g_ty) => {
                let resolved_ty = global_type_in_store(&mut live.store, module, *g_ty);
                let g_addr = if let Some(WasmHandle::Global(addr)) = get_handle(vm, live, val) {
                    addr
                } else {
                    if resolved_ty.mutable {
                        return throw_wasm(
                            vm,
                            live,
                            WasmErrorKind::Link,
                            &format!(
                                "Import {}.{} requires a mutable WebAssembly.Global",
                                import.module, import.name
                            ),
                        );
                    }
                    if resolved_ty.value == ValType::I64 && val.kind() != eno_js::ValueKind::BigInt
                    {
                        return throw_wasm(
                            vm,
                            live,
                            WasmErrorKind::Link,
                            "Cannot import non-BigInt as i64 global",
                        );
                    }
                    if matches!(
                        resolved_ty.value,
                        ValType::I32 | ValType::F32 | ValType::F64
                    ) && val.as_f64().is_none()
                    {
                        return throw_wasm(
                            vm,
                            live,
                            WasmErrorKind::Link,
                            "Cannot import non-Number as numeric global",
                        );
                    }
                    let Ok(wasm_v) = to_webassembly_value(vm, state, val, resolved_ty.value) else {
                        let live = state.live_mut().unwrap();
                        return throw_wasm(
                            vm,
                            live,
                            WasmErrorKind::Link,
                            "Invalid value type for imported global",
                        );
                    };
                    let live = state.live_mut().unwrap();
                    live.store.allocate_global(
                        GlobalType {
                            value: resolved_ty.value,
                            mutable: false,
                        },
                        wasm_v,
                    )
                };
                out.push(ExternValue::Global(g_addr));
            }
            ImportDescription::Memory(_) => {
                let Some(WasmHandle::Memory(mem_addr)) = get_handle(vm, live, val) else {
                    return throw_wasm(
                        vm,
                        live,
                        WasmErrorKind::Link,
                        &format!(
                            "Import {}.{} must be a WebAssembly.Memory",
                            import.module, import.name
                        ),
                    );
                };
                out.push(ExternValue::Memory(mem_addr));
            }
            ImportDescription::Table(_) => {
                let Some(WasmHandle::Table(table_addr)) = get_handle(vm, live, val) else {
                    return throw_wasm(
                        vm,
                        live,
                        WasmErrorKind::Link,
                        &format!(
                            "Import {}.{} must be a WebAssembly.Table",
                            import.module, import.name
                        ),
                    );
                };
                out.push(ExternValue::Table(table_addr));
            }
            ImportDescription::Tag(_) => {
                return throw_wasm(
                    vm,
                    live,
                    WasmErrorKind::Link,
                    &format!("Unsupported tag import {}.{}", import.module, import.name),
                );
            }
        }
    }

    Ok((out, wasi_bundle))
}

fn build_exports_object(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    instance_addr: InstanceAddress,
) -> Result<JsValue, JsValue> {
    let export_list: Vec<(String, ExternValue)> = {
        let live = state
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let inst = live.store.instance(instance_addr);
        inst.module
            .exports
            .iter()
            .filter_map(|e| inst.export(&e.name).map(|v| (e.name.clone(), v)))
            .collect()
    };

    let exports_obj = vm.create_object();
    vm.set_prototype(exports_obj, vm.null())?;
    for (name, ev) in export_list {
        let js_val = match ev {
            ExternValue::Function(f) => wrap_function(vm, state, f)?,
            ExternValue::Memory(m) => wrap_memory(vm, state, m, None)?,
            ExternValue::Table(t) => wrap_table(vm, state, t, None)?,
            ExternValue::Global(g) => wrap_global(vm, state, g, None)?,
            ExternValue::Tag(_) => continue,
        };
        vm.define_prop_val(
            exports_obj,
            vm.string(&name),
            PropDescSpec {
                value: Some(js_val),
                getter: None,
                setter: None,
                writable: false,
                enumerable: true,
                configurable: false,
            },
        )?;
    }
    vm.set_integrity(exports_obj, false)?;
    Ok(exports_obj)
}

fn compile_module_object(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    bytes: &[u8],
    obj: JsValue,
) -> Result<(), JsValue> {
    let compiled = match libwasm_engine::compile(bytes) {
        Ok(m) => Arc::new(m),
        Err(err) => {
            let live = state
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            return throw_wasm(vm, live, WasmErrorKind::Compile, &err.to_string());
        }
    };
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    if live.modules.len() >= live.next_prune_at {
        live.modules.retain(|_, (w, _)| w.get().is_some());
    }
    let mod_id = alloc_id(live);
    live.modules.insert(mod_id, (JsWeak::new(obj), compiled));
    set_handle(vm, live, obj, WasmHandle::Module(mod_id))?;
    Ok(())
}

fn create_module_js(vm: &JsVm, state: &Rc<WasmVmState>, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    let obj = vm.create_object();
    vm.set_prototype(obj, live.module_proto.value())?;
    compile_module_object(vm, state, bytes, obj)?;
    Ok(obj)
}

fn instantiate_module_js(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    module: &Arc<Module>,
    import_obj: Option<JsValue>,
    obj: JsValue,
) -> Result<(), JsValue> {
    let (imports, wasi_bundle) = read_imports(vm, state, module, import_obj)?;
    let res = with_active_vm(vm, || {
        let Some(live) = state.live_mut() else {
            return Err(InstantiationError::Link("WebAssembly VM destroyed".to_string()));
        };
        live.store.instantiate(module.clone(), &imports)
    });
    let res = match res {
        Err(InstantiationError::Trap(ref trap))
            if trap.message().contains("cannot allocate memory") =>
        {
            vm.collect_garbage();
            with_active_vm(vm, || {
                let Some(live) = state.live_mut() else {
                    return Err(InstantiationError::Link("WebAssembly VM destroyed".to_string()));
                };
                live.store.instantiate(module.clone(), &imports)
            })
        }
        other => other,
    };
    let inst_addr = match res {
        Ok(addr) => addr,
        Err(err) => return throw_instantiation_error(vm, state, err),
    };
    if let Some(ref bundle) = wasi_bundle {
        if let Some(live) = state.live_mut() {
            if let Some(ExternValue::Memory(mem)) = live.store.instance(inst_addr).export("memory") {
                bundle.set_memory(mem);
            }
        }
    }
    let exports_obj = build_exports_object(vm, state, inst_addr)?;
    let live = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
    register_entity_wrapper(
        vm,
        live,
        obj,
        inst_addr.cell().cast(),
        WasmHandle::Instance,
    )?;
    wm_set(vm, live, &live.memory_buffers, obj, exports_obj)?;
    Ok(())
}

fn get_module_arc(vm: &JsVm, live: &WasmLiveState, val: JsValue) -> Result<Arc<Module>, JsValue> {
    match get_handle(vm, live, val) {
        Some(WasmHandle::Module(id)) => live
            .modules
            .get(&id)
            .map(|(_, m)| m.clone())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Invalid WebAssembly.Module", None)),
        _ => vm.throw_type_error("Argument must be a WebAssembly.Module"),
    }
}

fn kind_to_str(kind: ExternalKind) -> Option<&'static str> {
    match kind {
        ExternalKind::Function => Some("function"),
        ExternalKind::Table => Some("table"),
        ExternalKind::Memory => Some("memory"),
        ExternalKind::Global => Some("global"),
        ExternalKind::Tag => None,
    }
}

fn import_kind(desc: &ImportDescription) -> ExternalKind {
    match desc {
        ImportDescription::Function(_) => ExternalKind::Function,
        ImportDescription::Table(_) => ExternalKind::Table,
        ImportDescription::Memory(_) => ExternalKind::Memory,
        ImportDescription::Global(_) => ExternalKind::Global,
        ImportDescription::Tag(_) => ExternalKind::Tag,
    }
}

fn parse_table_element_type(vm: &JsVm, desc: JsValue) -> Result<RefType, JsValue> {
    let elem = vm.get(desc, "element")?;
    if elem.is_undefined() {
        return vm.throw_type_error("WebAssembly.Table descriptor requires 'element'");
    }
    let s = vm.to_utf8(elem)?;
    match s.as_str() {
        "anyfunc" | "funcref" => Ok(RefType::FUNCREF),
        "externref" => Ok(RefType {
            nullable: true,
            heap: HeapType::Extern,
        }),
        _ => vm.throw_type_error(&format!("Invalid Table element type: {s}")),
    }
}

fn parse_value_type(vm: &JsVm, desc: JsValue) -> Result<ValType, JsValue> {
    let v = vm.get(desc, "value")?;
    if v.is_undefined() {
        return vm.throw_type_error("WebAssembly.Global descriptor requires 'value'");
    }
    let s = vm.to_utf8(v)?;
    match s.as_str() {
        "i32" => Ok(ValType::I32),
        "i64" => Ok(ValType::I64),
        "f32" => Ok(ValType::F32),
        "f64" => Ok(ValType::F64),
        "anyfunc" | "funcref" => Ok(ValType::FUNCREF),
        "externref" => Ok(externref_val_type()),
        _ => vm.throw_type_error(&format!("Unsupported Global value type: {s}")),
    }
}

fn define_accessor(
    vm: &JsVm,
    proto: JsValue,
    name: &str,
    getter: JsValue,
    setter: Option<JsValue>,
) -> Result<(), JsValue> {
    vm.define_prop_val(
        proto,
        vm.string(name),
        PropDescSpec {
            value: None,
            getter: Some(getter),
            setter,
            writable: false,
            enumerable: true,
            configurable: true,
        },
    )
}

fn streaming_array_buffer(
    vm: &JsVm,
    state: &Rc<WasmVmState>,
    src: JsValue,
    op_name: &'static str,
) -> Result<JsValue, JsValue> {
    let promise_resolve_fn = state
        .live_mut()
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?
        .promise_resolve
        .value();
    let resolved_res = vm.call(promise_resolve_fn, vm.undefined(), &[src])?;
    let step1_cb = vm.create_function("wasmStreamStep", 1, move |vm, _, a| {
        let res = a.first().copied().unwrap_or_else(JsValue::undefined);
        if !res.is_object_like() {
            return vm.throw_type_error(&format!("Expected Response in WebAssembly.{op_name}"));
        }
        call_method(vm, res, "arrayBuffer", &[])
    })?;
    call_method(vm, resolved_res, "then", &[step1_cb])
}

pub fn install_wasm_global(vm: &JsVm) -> Result<(), JsValue> {
    let heap = vm.gc_heap_ptr();
    let mut store = Box::new(unsafe { Store::with_heap(heap.cast()) });

    let js_tag = store.allocate_tag(FuncType {
        params: vec![externref_val_type()],
        results: Vec::new(),
    });
    let js_tag_cell = std::ptr::NonNull::new(js_tag.cell().cast()).expect("tag has cell");
    let js_tag_root = unsafe { ForeignCellRoot::new(js_tag_cell) };

    let setup_arr = vm.eval_script(
        r#"(function() {
            class CompileError extends Error {
                constructor(message, options) { super(message, options); this.name = "CompileError"; }
            }
            class LinkError extends Error {
                constructor(message, options) { super(message, options); this.name = "LinkError"; }
            }
            class RuntimeError extends Error {
                constructor(message, options) { super(message, options); this.name = "RuntimeError"; }
            }
            return [
                CompileError,
                LinkError,
                RuntimeError,
                new WeakMap(),
                new WeakMap(),
                new WeakMap(),
                WeakMap.prototype.get,
                WeakMap.prototype.set,
                BigInt.asIntN,
                Promise.resolve.bind(Promise),
                Symbol.toStringTag,
                Symbol.iterator
            ];
        })()"#,
        "<eno-wasm-init>",
    )?;

    let compile_err_ctor = vm.get_index(setup_arr, 0)?;
    let link_err_ctor = vm.get_index(setup_arr, 1)?;
    let runtime_err_ctor = vm.get_index(setup_arr, 2)?;
    let keep_alive = vm.get_index(setup_arr, 3)?;
    let memory_buffers = vm.get_index(setup_arr, 4)?;
    let meta_map = vm.get_index(setup_arr, 5)?;
    let wm_get_fn = vm.get_index(setup_arr, 6)?;
    let wm_set_fn = vm.get_index(setup_arr, 7)?;
    let bigint_as_int64 = vm.get_index(setup_arr, 8)?;
    let promise_resolve = vm.get_index(setup_arr, 9)?;
    let sym_to_string_tag = vm.get_index(setup_arr, 10)?;
    let sym_iterator = vm.get_index(setup_arr, 11)?;

    let wasm_ns = vm.create_object();

    let state = Rc::new(WasmVmState {
        live: UnsafeCell::new(None),
    });

    // Constructors
    let s_mod = state.clone();
    let module_ctor = vm.create_constructor("Module", 1, move |vm, this, args| {
        if vm.new_target().is_undefined() {
            return vm.throw_type_error("WebAssembly.Module constructor requires 'new'");
        }
        let bytes = extract_buffer_source(
            vm,
            args.first().copied().unwrap_or_else(JsValue::undefined),
        )?;
        compile_module_object(vm, &s_mod, &bytes, this)?;
        Ok(this)
    })?;
    let module_proto = vm.get(module_ctor, "prototype")?;

    let s_mod_exports = state.clone();
    vm.set_method(module_ctor, "exports", 1, move |vm, _, args| {
        let live = s_mod_exports
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let module = get_module_arc(
            vm,
            live,
            args.first().copied().unwrap_or_else(JsValue::undefined),
        )?;
        let mut arr = Vec::new();
        for exp in &module.exports {
            let Some(kind) = kind_to_str(exp.kind) else {
                continue;
            };
            let item = vm.create_object();
            vm.set_str(item, "name", &exp.name)?;
            vm.set_str(item, "kind", kind)?;
            arr.push(item);
        }
        Ok(vm.create_array(&arr))
    })?;

    let s_mod_imports = state.clone();
    vm.set_method(module_ctor, "imports", 1, move |vm, _, args| {
        let live = s_mod_imports
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let module = get_module_arc(
            vm,
            live,
            args.first().copied().unwrap_or_else(JsValue::undefined),
        )?;
        let mut arr = Vec::new();
        for imp in &module.imports {
            let Some(kind) = kind_to_str(import_kind(&imp.description)) else {
                continue;
            };
            let item = vm.create_object();
            vm.set_str(item, "module", &imp.module)?;
            vm.set_str(item, "name", &imp.name)?;
            vm.set_str(item, "kind", kind)?;
            arr.push(item);
        }
        Ok(vm.create_array(&arr))
    })?;

    let s_mod_sections = state.clone();
    vm.set_method(module_ctor, "customSections", 2, move |vm, _, args| {
        let live = s_mod_sections
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let module = get_module_arc(
            vm,
            live,
            args.first().copied().unwrap_or_else(JsValue::undefined),
        )?;
        let name = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let mut arr = Vec::new();
        for sec in &module.custom_sections {
            if sec.name == name {
                arr.push(vm.create_array_buffer(module.bytes_of(&sec.contents))?);
            }
        }
        Ok(vm.create_array(&arr))
    })?;

    let s_inst = state.clone();
    let instance_ctor = vm.create_constructor("Instance", 1, move |vm, this, args| {
        if vm.new_target().is_undefined() {
            return vm.throw_type_error("WebAssembly.Instance constructor requires 'new'");
        }
        let mod_arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let module = {
            let live = s_inst
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            get_module_arc(vm, live, mod_arg)?
        };
        let import_obj = args.get(1).copied().filter(|v| !v.is_undefined());
        instantiate_module_js(vm, &s_inst, &module, import_obj, this)?;
        Ok(this)
    })?;
    let instance_proto = vm.get(instance_ctor, "prototype")?;

    let s_inst_exports = state.clone();
    let exports_getter = vm.create_function("get exports", 0, move |vm, this, _| {
        let live = s_inst_exports
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        match get_handle(vm, live, this) {
            Some(WasmHandle::Instance) => wm_get(vm, live, &live.memory_buffers, this),
            _ => vm.throw_type_error("Receiver is not a WebAssembly.Instance"),
        }
    })?;
    define_accessor(vm, instance_proto, "exports", exports_getter, None)?;

    let s_mem = state.clone();
    let memory_ctor = vm.create_constructor("Memory", 1, move |vm, this, args| {
        if vm.new_target().is_undefined() {
            return vm.throw_type_error("WebAssembly.Memory constructor requires 'new'");
        }
        let desc = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !desc.is_object_like() {
            return vm.throw_type_error("Memory descriptor must be an object");
        }
        let addr_val = vm.get(desc, "address")?;
        let address64 = if addr_val.is_undefined() {
            false
        } else {
            match vm.to_utf8(addr_val)?.as_str() {
                "i32" => false,
                "i64" => true,
                other => return vm.throw_type_error(&format!("Invalid address type: {other}")),
            }
        };
        let init_val = vm.get(desc, "initial")?;
        if init_val.is_undefined() {
            return vm.throw_type_error("Memory descriptor requires 'initial'");
        }
        let initial = address_value_to_u64(vm, init_val, address64)?;
        let max_val = vm.get(desc, "maximum")?;
        let maximum = if max_val.is_undefined() {
            None
        } else {
            Some(address_value_to_u64(vm, max_val, address64)?)
        };
        if let Some(max) = maximum {
            if max < initial {
                return vm.throw_range_error("Maximum memory pages cannot be less than initial");
            }
        }
        let shared = vm.get(desc, "shared")?.to_bool();
        if shared && maximum.is_none() {
            return vm.throw_type_error("Shared memory must specify maximum");
        }
        let mem_ty = MemoryType {
            limits: Limits {
                min: initial,
                max: maximum,
                address_type: if address64 {
                    CoreAddressType::I64
                } else {
                    CoreAddressType::I32
                },
                shared,
            },
        };
        let mem_addr = {
            let live = s_mem
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            live.store.allocate_memory(mem_ty)
        };
        let mem_addr = match mem_addr {
            Some(m) => m,
            None => {
                vm.collect_garbage();
                let live = s_mem
                    .live_mut()
                    .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
                let Some(m) = live.store.allocate_memory(mem_ty) else {
                    return vm.throw_range_error("Failed to allocate WebAssembly.Memory");
                };
                m
            }
        };
        let live = s_mem
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        register_entity_wrapper(
            vm,
            live,
            this,
            mem_addr.cell().cast(),
            WasmHandle::Memory(mem_addr),
        )?;
        refresh_memory_buffer(vm, live, this, mem_addr)?;
        Ok(this)
    })?;
    let memory_proto = vm.get(memory_ctor, "prototype")?;

    let s_mem_buf = state.clone();
    let buf_getter = vm.create_function("get buffer", 0, move |vm, this, _| {
        let live = s_mem_buf
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let Some(WasmHandle::Memory(mem_addr)) = get_handle(vm, live, this) else {
            return vm.throw_type_error("Receiver is not a WebAssembly.Memory");
        };
        let cached = wm_get(vm, live, &live.memory_buffers, this)?;
        if cached.is_object_like() && !vm.is_detached_arraybuffer(cached) {
            return Ok(cached);
        }
        refresh_memory_buffer(vm, live, this, mem_addr)
    })?;
    define_accessor(vm, memory_proto, "buffer", buf_getter, None)?;

    let s_mem_grow = state.clone();
    vm.set_method(memory_proto, "grow", 1, move |vm, this, args| {
        let live = s_mem_grow
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let Some(WasmHandle::Memory(mem_addr)) = get_handle(vm, live, this) else {
            return vm.throw_type_error("Receiver is not a WebAssembly.Memory");
        };
        let address64 =
            live.store.memory(mem_addr).ty.limits.address_type == CoreAddressType::I64;
        let delta = address_value_to_u64(
            vm,
            args.first().copied().unwrap_or_else(JsValue::undefined),
            address64,
        )?;
        let Some(prev_pages) = live.store.memory_mut(mem_addr).grow(delta) else {
            return vm.throw_range_error("Failed to grow WebAssembly.Memory");
        };
        refresh_memory_buffer(vm, live, this, mem_addr)?;
        Ok(u64_to_address_value(vm, prev_pages, address64))
    })?;

    let s_tbl = state.clone();
    let table_ctor = vm.create_constructor("Table", 1, move |vm, this, args| {
        if vm.new_target().is_undefined() {
            return vm.throw_type_error("WebAssembly.Table constructor requires 'new'");
        }
        let desc = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !desc.is_object_like() {
            return vm.throw_type_error("Table descriptor must be an object");
        }
        let element = parse_table_element_type(vm, desc)?;
        let addr_val = vm.get(desc, "address")?;
        let address64 = if addr_val.is_undefined() {
            false
        } else {
            match vm.to_utf8(addr_val)?.as_str() {
                "i32" => false,
                "i64" => true,
                other => return vm.throw_type_error(&format!("Invalid address type: {other}")),
            }
        };
        let init_val = vm.get(desc, "initial")?;
        if init_val.is_undefined() {
            return vm.throw_type_error("Table descriptor requires 'initial'");
        }
        let initial = address_value_to_u64(vm, init_val, address64)?;
        let max_val = vm.get(desc, "maximum")?;
        let maximum = if max_val.is_undefined() {
            None
        } else {
            Some(address_value_to_u64(vm, max_val, address64)?)
        };
        if let Some(max) = maximum {
            if max < initial {
                return vm.throw_range_error("Maximum table length cannot be less than initial");
            }
        }
        let init_ref = match args.get(1).copied() {
            Some(v) => match to_webassembly_value(vm, &s_tbl, v, ValType::Ref(element))? {
                WasmValue::Ref(r) => r,
                _ => unreachable!(),
            },
            None => match default_webassembly_value(vm, ValType::Ref(element)) {
                Some(WasmValue::Ref(r)) => r,
                _ => return vm.throw_type_error("Table element type has no default value"),
            },
        };
        let table_ty = TableType {
            element,
            limits: Limits {
                min: initial,
                max: maximum,
                address_type: if address64 {
                    CoreAddressType::I64
                } else {
                    CoreAddressType::I32
                },
                shared: false,
            },
        };
        let live = s_tbl
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let Some(table_addr) = live.store.allocate_table(table_ty, init_ref) else {
            return vm.throw_range_error("Failed to allocate WebAssembly.Table");
        };
        register_entity_wrapper(
            vm,
            live,
            this,
            table_addr.cell().cast(),
            WasmHandle::Table(table_addr),
        )?;
        Ok(this)
    })?;
    let table_proto = vm.get(table_ctor, "prototype")?;

    let s_tbl_len = state.clone();
    let tbl_len_getter = vm.create_function("get length", 0, move |vm, this, _| {
        let live = s_tbl_len
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let Some(WasmHandle::Table(table_addr)) = get_handle(vm, live, this) else {
            return vm.throw_type_error("Receiver is not a WebAssembly.Table");
        };
        let t = live.store.table(table_addr);
        let address64 = t.ty.limits.address_type == CoreAddressType::I64;
        Ok(u64_to_address_value(vm, t.elements.len() as u64, address64))
    })?;
    define_accessor(vm, table_proto, "length", tbl_len_getter, None)?;

    let s_tbl_get = state.clone();
    vm.set_method(table_proto, "get", 1, move |vm, this, args| {
        let (elem_ty, r) = {
            let live = s_tbl_get
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let Some(WasmHandle::Table(table_addr)) = get_handle(vm, live, this) else {
                return vm.throw_type_error("Receiver is not a WebAssembly.Table");
            };
            let ty = live.store.table(table_addr).ty;
            let address64 = ty.limits.address_type == CoreAddressType::I64;
            let idx = address_value_to_u64(
                vm,
                args.first().copied().unwrap_or_else(JsValue::undefined),
                address64,
            )?;
            let r = usize::try_from(idx)
                .ok()
                .and_then(|i| live.store.table(table_addr).elements.get(i).copied())
                .ok_or_else(|| {
                    vm.create_error(ErrorKind::RangeError, "Table index out of range", None)
                })?;
            (ty.element, r)
        };
        to_js_value(vm, &s_tbl_get, WasmValue::Ref(r), ValType::Ref(elem_ty))
    })?;

    let s_tbl_set = state.clone();
    vm.set_method(table_proto, "set", 1, move |vm, this, args| {
        let (table_addr, idx, elem_ty, address64) = {
            let live = s_tbl_set
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let Some(WasmHandle::Table(table_addr)) = get_handle(vm, live, this) else {
                return vm.throw_type_error("Receiver is not a WebAssembly.Table");
            };
            let ty = live.store.table(table_addr).ty;
            let address64 = ty.limits.address_type == CoreAddressType::I64;
            let idx = address_value_to_u64(
                vm,
                args.first().copied().unwrap_or_else(JsValue::undefined),
                address64,
            )?;
            (table_addr, idx, ty.element, address64)
        };
        let r = match args.get(1).copied() {
            Some(v) => match to_webassembly_value(vm, &s_tbl_set, v, ValType::Ref(elem_ty))? {
                WasmValue::Ref(r) => r,
                _ => unreachable!(),
            },
            None => match default_webassembly_value(vm, ValType::Ref(elem_ty)) {
                Some(WasmValue::Ref(r)) => r,
                _ => return vm.throw_type_error("Table element type has no default value"),
            },
        };
        let _ = address64;
        let live = s_tbl_set
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let slot = usize::try_from(idx)
            .ok()
            .and_then(|i| live.store.table_mut(table_addr).elements.get_mut(i))
            .ok_or_else(|| {
                vm.create_error(ErrorKind::RangeError, "Table index out of range", None)
            })?;
        *slot = r;
        Ok(vm.undefined())
    })?;

    let s_tbl_grow = state.clone();
    vm.set_method(table_proto, "grow", 1, move |vm, this, args| {
        let (table_addr, delta, elem_ty, address64) = {
            let live = s_tbl_grow
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let Some(WasmHandle::Table(table_addr)) = get_handle(vm, live, this) else {
                return vm.throw_type_error("Receiver is not a WebAssembly.Table");
            };
            let ty = live.store.table(table_addr).ty;
            let address64 = ty.limits.address_type == CoreAddressType::I64;
            let delta = address_value_to_u64(
                vm,
                args.first().copied().unwrap_or_else(JsValue::undefined),
                address64,
            )?;
            (table_addr, delta, ty.element, address64)
        };
        let init_ref = match args.get(1).copied() {
            Some(v) => match to_webassembly_value(vm, &s_tbl_grow, v, ValType::Ref(elem_ty))? {
                WasmValue::Ref(r) => r,
                _ => unreachable!(),
            },
            None => match default_webassembly_value(vm, ValType::Ref(elem_ty)) {
                Some(WasmValue::Ref(r)) => r,
                _ => return vm.throw_type_error("Table element type has no default value"),
            },
        };
        let live = s_tbl_grow
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let Some(prev_len) = live.store.table_mut(table_addr).grow(delta, init_ref) else {
            return vm.throw_range_error("Failed to grow WebAssembly.Table");
        };
        Ok(u64_to_address_value(vm, prev_len, address64))
    })?;

    let s_glb = state.clone();
    let global_ctor = vm.create_constructor("Global", 1, move |vm, this, args| {
        if vm.new_target().is_undefined() {
            return vm.throw_type_error("WebAssembly.Global constructor requires 'new'");
        }
        let desc = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !desc.is_object_like() {
            return vm.throw_type_error("Global descriptor must be an object");
        }
        let val_type = parse_value_type(vm, desc)?;
        let mutable = vm.get(desc, "mutable")?.to_bool();
        let init = match args.get(1).copied() {
            Some(v) => to_webassembly_value(vm, &s_glb, v, val_type)?,
            None => default_webassembly_value(vm, val_type)
                .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "No default value", None))?,
        };
        let live = s_glb
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        let g_addr = live.store.allocate_global(
            GlobalType {
                value: val_type,
                mutable,
            },
            init,
        );
        register_entity_wrapper(
            vm,
            live,
            this,
            g_addr.cell().cast(),
            WasmHandle::Global(g_addr),
        )?;
        Ok(this)
    })?;
    let global_proto = vm.get(global_ctor, "prototype")?;

    let s_glb_get = state.clone();
    let glb_getter = vm.create_function("get value", 0, move |vm, this, _| {
        let (v, ty) = {
            let live = s_glb_get
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let Some(WasmHandle::Global(g_addr)) = get_handle(vm, live, this) else {
                return vm.throw_type_error("Receiver is not a WebAssembly.Global");
            };
            let g = live.store.global(g_addr);
            (g.get(), g.ty.value)
        };
        to_js_value(vm, &s_glb_get, v, ty)
    })?;
    let s_glb_set = state.clone();
    let glb_setter = vm.create_function("set value", 1, move |vm, this, args| {
        let (g_addr, ty) = {
            let live = s_glb_set
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let Some(WasmHandle::Global(g_addr)) = get_handle(vm, live, this) else {
                return vm.throw_type_error("Receiver is not a WebAssembly.Global");
            };
            let g = live.store.global(g_addr);
            if !g.ty.mutable {
                return vm.throw_type_error("Cannot modify immutable WebAssembly.Global");
            }
            (g_addr, g.ty.value)
        };
        let new_val = to_webassembly_value(
            vm,
            &s_glb_set,
            args.first().copied().unwrap_or_else(JsValue::undefined),
            ty,
        )?;
        let live = s_glb_set
            .live_mut()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
        live.store.global_mut(g_addr).set(new_val);
        Ok(vm.undefined())
    })?;
    define_accessor(
        vm,
        global_proto,
        "value",
        glb_getter.clone(),
        Some(glb_setter),
    )?;
    vm.set(global_proto, "valueOf", glb_getter)?;

    // Top-level WebAssembly methods
    vm.set_method(wasm_ns, "validate", 1, |vm, _, args| {
        let bytes = extract_buffer_source(
            vm,
            args.first().copied().unwrap_or_else(JsValue::undefined),
        )?;
        Ok(vm.bool(libwasm_engine::compile(&bytes).is_ok()))
    })?;

    let s_comp = state.clone();
    vm.set_method(wasm_ns, "compile", 1, move |vm, _, args| {
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let src = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = match extract_buffer_source(vm, src) {
            Ok(b) => b,
            Err(err) => {
                cap.reject(vm, err)?;
                return Ok(promise);
            }
        };
        match create_module_js(vm, &s_comp, &bytes) {
            Ok(m) => cap.resolve(vm, m)?,
            Err(err) => cap.reject(vm, err)?,
        }
        Ok(promise)
    })?;

    let s_instant = state.clone();
    vm.set_method(wasm_ns, "instantiate", 1, move |vm, _, args| {
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let import_obj = args.get(1).copied().filter(|v| !v.is_undefined());

        let existing_mod = s_instant
            .live_mut()
            .and_then(|live| get_module_arc(vm, live, first).ok());
        if let Some(module) = existing_mod {
            let live = s_instant
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let inst_obj = vm.create_object();
            vm.set_prototype(inst_obj, live.instance_proto.value())?;
            match instantiate_module_js(vm, &s_instant, &module, import_obj, inst_obj) {
                Ok(()) => cap.resolve(vm, inst_obj)?,
                Err(err) => cap.reject(vm, err)?,
            }
            return Ok(promise);
        }

        let bytes = match extract_buffer_source(vm, first) {
            Ok(b) => b,
            Err(err) => {
                cap.reject(vm, err)?;
                return Ok(promise);
            }
        };
        let mod_obj = match create_module_js(vm, &s_instant, &bytes) {
            Ok(m) => m,
            Err(err) => {
                cap.reject(vm, err)?;
                return Ok(promise);
            }
        };
        let module = {
            let live = s_instant
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            get_module_arc(vm, live, mod_obj)?
        };
        let inst_obj = {
            let live = s_instant
                .live_mut()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Wasm destroyed", None))?;
            let o = vm.create_object();
            vm.set_prototype(o, live.instance_proto.value())?;
            o
        };
        match instantiate_module_js(vm, &s_instant, &module, import_obj, inst_obj) {
            Ok(()) => {
                let res_obj = vm.create_object();
                vm.set(res_obj, "module", mod_obj)?;
                vm.set(res_obj, "instance", inst_obj)?;
                cap.resolve(vm, res_obj)?;
            }
            Err(err) => cap.reject(vm, err)?,
        }
        Ok(promise)
    })?;

    // Set up compileStreaming and instantiateStreaming using WebAssembly.compile / instantiate
    let s_comp_stream = state.clone();
    vm.set_method(wasm_ns, "compileStreaming", 1, move |vm, _, args| {
        let src = args.first().copied().unwrap_or_else(JsValue::undefined);
        let p2 = streaming_array_buffer(vm, &s_comp_stream, src, "compileStreaming")?;
        let compile_fn = vm.get(vm.get(vm.global(), "WebAssembly")?, "compile")?;
        call_method(vm, p2, "then", &[compile_fn])
    })?;

    let s_inst_stream = state.clone();
    vm.set_method(wasm_ns, "instantiateStreaming", 1, move |vm, _, args| {
        let src = args.first().copied().unwrap_or_else(JsValue::undefined);
        let import_obj = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let import_root = JsRoot::new(import_obj);
        let p2 = streaming_array_buffer(vm, &s_inst_stream, src, "instantiateStreaming")?;
        let step2_cb = vm.create_function("wasmStreamInst", 1, move |vm, _, a| {
            let buf = a.first().copied().unwrap_or_else(JsValue::undefined);
            let wasm_obj = vm.get(vm.global(), "WebAssembly")?;
            call_method(vm, wasm_obj, "instantiate", &[buf, import_root.value()])
        })?;
        call_method(vm, p2, "then", &[step2_cb])
    })?;

    // Wire memory.grow inside Wasm bytecode back to cached JS ArrayBuffer refresh
    let s_grow_cb = state.clone();
    store.memory_grow_callback = Some(Rc::new(move |mem_addr| {
        let Some(vm) = active_vm() else {
            return;
        };
        let Some(live) = s_grow_cb.live_mut() else {
            return;
        };
        let Some(mem_obj) = live
            .wrappers
            .get(&(mem_addr.cell() as usize))
            .and_then(JsWeak::get)
        else {
            return;
        };
        let _ = refresh_memory_buffer(vm, live, mem_obj, mem_addr);
    }));

    // Set Symbol.toStringTag labels
    let set_tag = |target: JsValue, tag: &str| -> Result<(), JsValue> {
        vm.define_prop_val(
            target,
            sym_to_string_tag,
            PropDescSpec {
                value: Some(vm.string(tag)),
                getter: None,
                setter: None,
                writable: false,
                enumerable: false,
                configurable: true,
            },
        )
    };
    set_tag(wasm_ns, "WebAssembly")?;
    set_tag(module_proto, "WebAssembly.Module")?;
    set_tag(instance_proto, "WebAssembly.Instance")?;
    set_tag(memory_proto, "WebAssembly.Memory")?;
    set_tag(table_proto, "WebAssembly.Table")?;
    set_tag(global_proto, "WebAssembly.Global")?;

    // Expose properties on WebAssembly namespace
    vm.set(wasm_ns, "CompileError", compile_err_ctor)?;
    vm.set(wasm_ns, "LinkError", link_err_ctor)?;
    vm.set(wasm_ns, "RuntimeError", runtime_err_ctor)?;
    vm.set(wasm_ns, "Module", module_ctor)?;
    vm.set(wasm_ns, "Instance", instance_ctor)?;
    vm.set(wasm_ns, "Memory", memory_ctor)?;
    vm.set(wasm_ns, "Table", table_ctor)?;
    vm.set(wasm_ns, "Global", global_ctor)?;

    *unsafe { &mut *state.live.get() } = Some(WasmLiveState {
        _js_tag_root: js_tag_root,
        store,
        js_tag,
        compile_error_ctor: JsRoot::new(compile_err_ctor),
        link_error_ctor: JsRoot::new(link_err_ctor),
        runtime_error_ctor: JsRoot::new(runtime_err_ctor),
        module_proto: JsRoot::new(module_proto),
        instance_proto: JsRoot::new(instance_proto),
        memory_proto: JsRoot::new(memory_proto),
        table_proto: JsRoot::new(table_proto),
        global_proto: JsRoot::new(global_proto),
        keep_alive: JsRoot::new(keep_alive),
        memory_buffers: JsRoot::new(memory_buffers),
        meta_map: JsRoot::new(meta_map),
        wm_get: JsRoot::new(wm_get_fn),
        wm_set: JsRoot::new(wm_set_fn),
        bigint_as_int64: JsRoot::new(bigint_as_int64),
        promise_resolve: JsRoot::new(promise_resolve),
        sym_iterator: JsRoot::new(sym_iterator),
        wrappers: HashMap::new(),
        modules: HashMap::new(),
        handles: HashMap::new(),
        next_id: 1,
        next_prune_at: 64,
    });

    let s_destroy = state.clone();
    vm.on_destroy(Box::new(move || {
        s_destroy.shutdown();
    }));

    vm.set(vm.global(), "WebAssembly", wasm_ns)?;
    Ok(())
}

pub fn register_node_wasi(vm: &JsVm) -> Result<JsValue, JsValue> {
    let src = r#"(function() {
  class WASI {
    constructor(options = {}) {
      this.options = options || {};
      this.wasiImport = { __enoWasiOptions: this.options };
      this.enoImport = {};
    }
    getImportObject() {
      return {
        wasi_snapshot_preview1: this.wasiImport,
        wasi_unstable: this.wasiImport,
        eno: this.enoImport,
      };
    }
    start(instance) {
      if (!instance || !instance.exports) {
        throw new TypeError("WASI.start requires a WebAssembly.Instance");
      }
      if (typeof instance.exports._start === "function") {
        return instance.exports._start();
      }
      return 0;
    }
    initialize(instance) {
      if (!instance || !instance.exports) {
        throw new TypeError("WASI.initialize requires a WebAssembly.Instance");
      }
      if (typeof instance.exports._initialize === "function") {
        instance.exports._initialize();
      }
    }
  }
  return { WASI };
})()"#;
    vm.eval_script(src, "<node:wasi>")
}
