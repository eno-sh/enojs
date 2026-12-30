//! Thin staticlib shim bridging `eno_js_bridge.cpp` to Ladybird `libjs_rust::api`.

#![cfg(not(test))]

#[path = "../../../vendor/ladybird/Libraries/RustDemangle.rs"]
mod rust_demangle;

#[path = "../../../vendor/ladybird/Libraries/RustPanic.rs"]
mod rust_panic;

use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr::NonNull;
use std::collections::{HashMap, HashSet};

use ak::{Utf16FlyString, Utf16String};
use libgc_api::capi::GCPrimitiveStorageHandle;
use libjs_rust::api::{
    Array, ArrayBuffer, ArrayBufferOrder, ArrayBufferShared, BigInt, ByteLength, CompactTraceback,
    DEFAULT_ATTRIBUTES, DataBlock, DataView, Date, ErrorKind, ExternalPrimitiveStorage,
    ForeignCellSlot, Gc, HostFunction, ImportedModulePayload, ImportedModuleReferrer,
    IntegrityLevel, JSHostClass, JSONObject, JobCallback, MarkedVec, Module, ModuleRequest, Object,
    PrimitiveString, Promise, PromiseCapability, PromiseState, PropertyDescriptor, PropertyKey,
    PropertyKind, Realm, ShouldThrowExceptions, SourceCode, SourceTextModule, Throw,
    TypedArrayBase, TypedArrayKind, Uint8Array, Utf16View, Value, Vm, call, construct,
    create_typed_array_on_buffer, detach_array_buffer, finish_loading_imported_module,
    get_view_byte_length, is_typed_array_out_of_bounds, is_view_out_of_bounds,
    length_of_array_like, make_data_view_with_buffer_witness_record,
    make_typed_array_with_buffer_witness_record, new_promise_capability, parse_json_module,
    same_value, typed_array_byte_length, vm_from_abi,
};

type AppendImportMetaFn =
    unsafe extern "C" fn(sink_ctx: *mut c_void, key_ptr: *const u8, key_len: usize, val_bits: u64);

type EnoImportMetaFillFn = unsafe extern "C" fn(
    owner_ctx: *mut c_void,
    module_ptr: *mut c_void,
    sink_ctx: *mut c_void,
    append: AppendImportMetaFn,
);

type EnoResolveImportedModuleFn = unsafe extern "C" fn(
    owner_ctx: *mut c_void,
    referrer_kind: u8,
    referrer_ptr: *mut c_void,
    spec_ptr: *const u8,
    spec_len: usize,
    attr_ptr: *const u8,
    attr_len: usize,
    out_module_ptr: *mut *mut c_void,
    out_err_val_bits: *mut u64,
) -> bool;

#[derive(Clone, Copy)]
struct ShimVmHooks {
    owner_ctx: *mut c_void,
    import_meta_fn: EnoImportMetaFillFn,
    resolve_mod_fn: EnoResolveImportedModuleFn,
}

thread_local! {
    static SHIM_VMS: RefCell<HashMap<usize, ShimVmHooks>> = RefCell::default();
}

unsafe fn bytes_to_str(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let slice = unsafe { core::slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(slice).into_owned()
}

fn alloc_utf8_out(s: String, out_ptr: *mut *mut u8, out_len: *mut usize) {
    let mut bytes = s.into_bytes().into_boxed_slice();
    let len = bytes.len();
    let ptr = bytes.as_mut_ptr();
    core::mem::forget(bytes);
    if !out_ptr.is_null() {
        unsafe { *out_ptr = ptr };
    }
    if !out_len.is_null() {
        unsafe { *out_len = len };
    }
}

fn set_res_out(out_is_err: *mut bool, out_bits: *mut u64, is_err: bool, bits: u64) {
    if !out_is_err.is_null() {
        unsafe { *out_is_err = is_err };
    }
    if !out_bits.is_null() {
        unsafe { *out_bits = bits };
    }
}

unsafe fn realm_from_ptr(realm_ptr: *mut c_void) -> Gc<Realm> {
    let realm_nn = NonNull::new(realm_ptr.cast::<Realm>()).expect("live realm");
    unsafe { Gc::from_non_null(realm_nn) }
}

unsafe fn decode_args(args_ptr: *const u64, arg_count: usize) -> Vec<Value> {
    if args_ptr.is_null() || arg_count == 0 {
        return Vec::new();
    }
    let raw = unsafe { core::slice::from_raw_parts(args_ptr, arg_count) };
    raw.iter().map(|&b| unsafe { Value::from_raw(b) }).collect()
}

fn typed_array_kind_from_abi(ta_kind: i32) -> Option<TypedArrayKind> {
    match ta_kind {
        0 => Some(TypedArrayKind::Int8Array),
        1 => Some(TypedArrayKind::Uint8Array),
        2 => Some(TypedArrayKind::Uint8ClampedArray),
        3 => Some(TypedArrayKind::Int16Array),
        4 => Some(TypedArrayKind::Uint16Array),
        5 => Some(TypedArrayKind::Int32Array),
        6 => Some(TypedArrayKind::Uint32Array),
        7 => Some(TypedArrayKind::Float32Array),
        8 => Some(TypedArrayKind::Float64Array),
        9 => Some(TypedArrayKind::BigInt64Array),
        10 => Some(TypedArrayKind::BigUint64Array),
        _ => None,
    }
}

fn typed_array_kind_to_abi(kind: TypedArrayKind) -> i32 {
    match kind {
        TypedArrayKind::Int8Array => 0,
        TypedArrayKind::Uint8Array => 1,
        TypedArrayKind::Uint8ClampedArray => 2,
        TypedArrayKind::Int16Array => 3,
        TypedArrayKind::Uint16Array => 4,
        TypedArrayKind::Int32Array => 5,
        TypedArrayKind::Uint32Array => 6,
        TypedArrayKind::Float32Array => 7,
        TypedArrayKind::Float64Array => 8,
        TypedArrayKind::BigInt64Array => 9,
        TypedArrayKind::BigUint64Array => 10,
        TypedArrayKind::Float16Array => -1,
    }
}

unsafe extern "C" fn append_import_meta_prop(
    sink_ctx: *mut c_void,
    key_ptr: *const u8,
    key_len: usize,
    val_bits: u64,
) {
    let props = unsafe { &*sink_ctx.cast::<MarkedVec<'_, (PropertyKey, Value)>>() };
    let key = unsafe { bytes_to_str(key_ptr, key_len) };
    let prop_key = PropertyKey::from_utf8(&key);
    let val = unsafe { Value::from_raw(val_bits) };
    props.push((prop_key, val));
}

fn shim_get_import_meta_properties<'vm>(
    vm: &'vm Vm,
    module: Gc<SourceTextModule>,
) -> MarkedVec<'vm, (PropertyKey, Value)> {
    let props = MarkedVec::new(vm);
    let vm_key = core::ptr::from_ref(vm) as usize;
    let entry = SHIM_VMS.with_borrow(|map| map.get(&vm_key).copied());
    if let Some(hooks) = entry {
        let sink_ctx = core::ptr::from_ref(&props).cast_mut().cast();
        let mod_ptr = module.as_ptr().cast();
        unsafe {
            (hooks.import_meta_fn)(hooks.owner_ctx, mod_ptr, sink_ctx, append_import_meta_prop)
        };
    }
    props
}

fn shim_load_imported_module(
    vm: &Vm,
    referrer: ImportedModuleReferrer,
    module_request: &ModuleRequest,
    _host_defined: Option<NonNull<c_void>>,
    payload: ImportedModulePayload,
) {
    let vm_key = core::ptr::from_ref(vm) as usize;
    let entry = SHIM_VMS.with_borrow(|map| map.get(&vm_key).copied());
    let Some(hooks) = entry else {
        finish_loading_imported_module(
            vm,
            referrer,
            module_request,
            payload,
            Err(Throw::new(Value::UNDEFINED)),
        );
        return;
    };

    let (ref_kind, ref_ptr): (u8, *mut c_void) = match referrer {
        ImportedModuleReferrer::Script(script) => (0, script.as_ptr().cast()),
        ImportedModuleReferrer::CyclicModule(module) => {
            (1, module.upcast::<Module>().as_ptr().cast())
        }
        ImportedModuleReferrer::Realm(_) => (2, core::ptr::null_mut()),
    };

    let spec = Utf16View::of_fly_string(&module_request.module_specifier).to_utf8();
    let attr_type = module_request
        .attributes()
        .iter()
        .find(|attr| Utf16View::of_string(&attr.key).to_utf8() == "type")
        .map(|attr| Utf16View::of_string(&attr.value).to_utf8())
        .unwrap_or_default();

    let mut out_mod: *mut c_void = core::ptr::null_mut();
    let mut out_err_bits: u64 = Value::UNDEFINED.to_raw();
    let ok = unsafe {
        (hooks.resolve_mod_fn)(
            hooks.owner_ctx,
            ref_kind,
            ref_ptr,
            spec.as_ptr(),
            spec.len(),
            attr_type.as_ptr(),
            attr_type.len(),
            &raw mut out_mod,
            &raw mut out_err_bits,
        )
    };

    let result = if ok && !out_mod.is_null() {
        let mod_nn = NonNull::new(out_mod.cast::<Module>()).expect("checked non-null");
        Ok(unsafe { Gc::from_non_null(mod_nn) })
    } else {
        Err(Throw::new(unsafe { Value::from_raw(out_err_bits) }))
    };

    finish_loading_imported_module(vm, referrer, module_request, payload, result);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_register_vm(
    vm_ptr: *mut c_void,
    owner_ctx: *mut c_void,
    import_meta_fn: EnoImportMetaFillFn,
    resolve_mod_fn: EnoResolveImportedModuleFn,
) {
    if vm_ptr.is_null() {
        return;
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let key = core::ptr::from_ref(vm) as usize;
    SHIM_VMS.with_borrow_mut(|map| {
        map.insert(
            key,
            ShimVmHooks {
                owner_ctx,
                import_meta_fn,
                resolve_mod_fn,
            },
        );
    });
    vm.set_dynamic_imports_allowed(true);
    vm.set_host_get_import_meta_properties(shim_get_import_meta_properties);
    vm.set_host_load_imported_module(shim_load_imported_module);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_unregister_vm(vm_ptr: *mut c_void) {
    if vm_ptr.is_null() {
        return;
    }
    let key = vm_ptr as usize;
    SHIM_VMS.with_borrow_mut(|map| {
        map.remove(&key);
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_execution_context_stack_is_empty(vm_ptr: *mut c_void) -> bool {
    if vm_ptr.is_null() {
        return true;
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    vm.execution_context_stack_size() == 0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_parse_source_text_module(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    code_ptr: *const u8,
    code_len: usize,
    fname_ptr: *const u8,
    fname_len: usize,
    display_ptr: *const u8,
    display_len: usize,
    out_module: *mut *mut c_void,
    out_err_ptr: *mut *mut u8,
    out_err_len: *mut usize,
) -> bool {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };

    let code_str = unsafe { bytes_to_str(code_ptr, code_len) };
    let fname_str = unsafe { bytes_to_str(fname_ptr, fname_len) };
    let display_str = unsafe { bytes_to_str(display_ptr, display_len) };
    let source = SourceCode::create(
        Utf16String::from_utf8(&display_str),
        Utf16String::from_utf8(&code_str),
    );

    match SourceTextModule::parse(vm, source, realm, &fname_str) {
        Ok(module) => {
            if !out_module.is_null() {
                unsafe { *out_module = module.upcast::<Module>().as_ptr().cast() };
            }
            true
        }
        Err(errors) => {
            let msg = errors
                .first()
                .map_or_else(|| "Syntax error".to_string(), ToString::to_string);
            alloc_utf8_out(msg, out_err_ptr, out_err_len);
            false
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_parse_json_module(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    code_ptr: *const u8,
    code_len: usize,
    fname_ptr: *const u8,
    fname_len: usize,
    out_module: *mut *mut c_void,
    out_err_bits: *mut u64,
) -> bool {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };

    let code_str = unsafe { bytes_to_str(code_ptr, code_len) };
    let fname_str = unsafe { bytes_to_str(fname_ptr, fname_len) };
    let u16_code = Utf16String::from_utf8(&code_str);
    let view = Utf16View::of_string(&u16_code);

    match parse_json_module(vm, realm, view, fname_str) {
        Ok(module) => {
            if !out_module.is_null() {
                unsafe { *out_module = module.upcast::<Module>().as_ptr().cast() };
            }
            true
        }
        Err(throw) => {
            if !out_err_bits.is_null() {
                unsafe { *out_err_bits = throw.value().to_raw() };
            }
            false
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_json_parse(
    vm_ptr: *mut c_void,
    json_ptr: *const u8,
    json_len: usize,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let json_str = unsafe { bytes_to_str(json_ptr, json_len) };
    let u16_json = Utf16String::from_utf8(&json_str);
    let view = Utf16View::of_string(&u16_json);
    match JSONObject::parse_json(vm, view, None) {
        Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_json_stringify(
    vm_ptr: *mut c_void,
    val_bits: u64,
    replacer_bits: u64,
    space_bits: u64,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
    out_has_str: *mut bool,
    out_str_ptr: *mut *mut u8,
    out_str_len: *mut usize,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let val = unsafe { Value::from_raw(val_bits) };
    let replacer = unsafe { Value::from_raw(replacer_bits) };
    let space = unsafe { Value::from_raw(space_bits) };
    match JSONObject::stringify_impl(vm, val, replacer, space) {
        Ok(Some(u16s)) => {
            if !out_is_err.is_null() {
                unsafe { *out_is_err = false };
            }
            if !out_has_str.is_null() {
                unsafe { *out_has_str = true };
            }
            let s = Utf16View::of_string(&u16s).to_utf8();
            alloc_utf8_out(s, out_str_ptr, out_str_len);
        }
        Ok(None) => {
            if !out_is_err.is_null() {
                unsafe { *out_is_err = false };
            }
            if !out_has_str.is_null() {
                unsafe { *out_has_str = false };
            }
        }
        Err(throw) => {
            if !out_is_err.is_null() {
                unsafe { *out_is_err = true };
            }
            if !out_err_bits.is_null() {
                unsafe { *out_err_bits = throw.value().to_raw() };
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_free_utf8(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        unsafe { drop(Box::from_raw(core::ptr::slice_from_raw_parts_mut(ptr, len))) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    out_cap_ptr: *mut *mut c_void,
    out_promise_bits: *mut u64,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let ctor = Value::from_object(realm.intrinsics().promise_constructor(vm));
    match new_promise_capability(vm, ctor) {
        Ok(cap) => {
            if !out_cap_ptr.is_null() {
                unsafe { *out_cap_ptr = cap.as_ptr().cast() };
            }
            if !out_promise_bits.is_null() {
                unsafe { *out_promise_bits = Value::from_object(cap.promise()).to_raw() };
            }
            set_res_out(out_is_err, out_err_bits, false, Value::UNDEFINED.to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_cap_resolve(
    vm_ptr: *mut c_void,
    cap_ptr: *mut c_void,
    val_bits: u64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let cap_nn = NonNull::new(cap_ptr.cast::<PromiseCapability>()).expect("live promise cap");
    let cap = unsafe { Gc::from_non_null(cap_nn) };
    let val = unsafe { Value::from_raw(val_bits) };
    match cap.call_resolve(vm, val) {
        Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_cap_reject(
    vm_ptr: *mut c_void,
    cap_ptr: *mut c_void,
    err_bits: u64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let cap_nn = NonNull::new(cap_ptr.cast::<PromiseCapability>()).expect("live promise cap");
    let cap = unsafe { Gc::from_non_null(cap_nn) };
    let err = unsafe { Value::from_raw(err_bits) };
    match cap.call_reject(vm, err) {
        Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_state(
    promise_bits: u64,
    out_result_bits: *mut u64,
) -> i32 {
    let val = unsafe { Value::from_raw(promise_bits) };
    if !val.is_object() {
        return -1;
    }
    let Some(promise) = val.as_object().downcast::<Promise>() else {
        return -1;
    };
    if !out_result_bits.is_null() {
        unsafe { *out_result_bits = promise.result().to_raw() };
    }
    match promise.state() {
        PromiseState::Pending => 0,
        PromiseState::Fulfilled => 1,
        PromiseState::Rejected => 2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_is_handled(promise_ptr: *mut c_void) -> bool {
    if promise_ptr.is_null() {
        return true;
    }
    let obj_nn = NonNull::new(promise_ptr.cast::<Object>()).expect("non-null promise object");
    unsafe { Gc::from_non_null(obj_nn) }
        .downcast::<Promise>()
        .is_none_or(|promise| promise.is_handled())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_promise_set_is_handled(promise_ptr: *mut c_void) {
    if promise_ptr.is_null() {
        return;
    }
    let obj_nn = NonNull::new(promise_ptr.cast::<Object>()).expect("non-null promise object");
    if let Some(promise) = unsafe { Gc::from_non_null(obj_nn) }.downcast::<Promise>() {
        promise.set_is_handled();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_drain_promise_jobs(vm_ptr: *mut c_void) {
    if vm_ptr.is_null() {
        return;
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    vm.run_queued_promise_jobs();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_call_job_callback(
    vm_ptr: *mut c_void,
    job_cb_ptr: *mut c_void,
    this_bits: u64,
    args_ptr: *const u64,
    arg_count: usize,
    out_custom_data: *mut *mut c_void,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let cb_nn = NonNull::new(job_cb_ptr.cast::<JobCallback>()).expect("live job callback");
    let job_cb = unsafe { Gc::from_non_null(cb_nn) };
    if !out_custom_data.is_null() {
        unsafe {
            *out_custom_data = job_cb
                .custom_data()
                .map_or(core::ptr::null_mut(), NonNull::as_ptr)
        };
        return;
    }
    let this_val = unsafe { Value::from_raw(this_bits) };
    let args = unsafe { decode_args(args_ptr, arg_count) };
    match call(vm, Value::from_object(job_cb.callback()), this_val, &args) {
        Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_module_load_link_eval(
    vm_ptr: *mut c_void,
    module_ptr: *mut c_void,
    out_load_promise_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let mod_nn = NonNull::new(module_ptr.cast::<Module>()).expect("live module");
    let module = unsafe { Gc::from_non_null(mod_nn) };
    let load_cap = module.load_requested_modules(vm, ForeignCellSlot::empty());
    if !out_load_promise_bits.is_null() {
        unsafe { *out_load_promise_bits = Value::from_object(load_cap.promise()).to_raw() };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_module_link_and_eval(
    vm_ptr: *mut c_void,
    module_ptr: *mut c_void,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let mod_nn = NonNull::new(module_ptr.cast::<Module>()).expect("live module");
    let module = unsafe { Gc::from_non_null(mod_nn) };
    if let Err(throw) = module.link(vm) {
        set_res_out(out_is_err, out_bits, true, throw.value().to_raw());
        return;
    }
    match module.evaluate(vm) {
        Ok(cap) => {
            vm.run_queued_promise_jobs();
            let eval_promise_obj = cap.promise();
            if let Some(eval_promise) = eval_promise_obj.downcast::<Promise>()
                && eval_promise.state() == PromiseState::Rejected
            {
                set_res_out(out_is_err, out_bits, true, eval_promise.result().to_raw());
                return;
            }
            set_res_out(
                out_is_err,
                out_bits,
                false,
                Value::from_object(eval_promise_obj).to_raw(),
            );
        }
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_module_get_export(
    vm_ptr: *mut c_void,
    module_ptr: *mut c_void,
    name_ptr: *const u8,
    name_len: usize,
    out_is_err: *mut bool,
    out_val_bits: *mut u64,
) {
    let set_out =
        |is_err: bool, val_bits: u64| set_res_out(out_is_err, out_val_bits, is_err, val_bits);
    if vm_ptr.is_null() || module_ptr.is_null() {
        set_out(false, Value::UNDEFINED.to_raw());
        return;
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let mod_nn = NonNull::new(module_ptr.cast::<Module>()).expect("live module");
    let module = unsafe { Gc::from_non_null(mod_nn) };
    let name_str = unsafe { bytes_to_str(name_ptr, name_len) };
    let fly = Utf16FlyString::from_utf8(&name_str);
    let binding = module.resolve_export(vm, &fly);
    if !binding.is_valid() {
        set_out(false, Value::UNDEFINED.to_raw());
        return;
    }
    let Some(target_mod) = binding.module else {
        set_out(false, Value::UNDEFINED.to_raw());
        return;
    };
    if binding.is_namespace() {
        let ns = target_mod.get_module_namespace(vm);
        set_out(false, Value::from_object(ns).to_raw());
        return;
    }
    let Some(env) = target_mod.environment() else {
        set_out(false, Value::UNDEFINED.to_raw());
        return;
    };
    match env.get_binding_value(vm, &binding.export_name, true) {
        Ok(val) => set_out(false, val.to_raw()),
        Err(throw) => set_out(true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_create_symbol(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    name_ptr: *const u8,
    name_len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let Ok(sym_ctor) = realm
        .global_object()
        .get(vm, &PropertyKey::from_utf8("Symbol"))
    else {
        return Value::UNDEFINED.to_raw();
    };
    let name_str = unsafe { bytes_to_str(name_ptr, name_len) };
    let desc = PrimitiveString::create_from_utf8(vm, &name_str);
    match call(vm, sym_ctor, Value::UNDEFINED, &[Value::from_string(desc)]) {
        Ok(sym) if sym.is_symbol() => sym.to_raw(),
        _ => Value::UNDEFINED.to_raw(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_create_string(
    vm_ptr: *mut c_void,
    utf8_ptr: *const u8,
    utf8_len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let s = unsafe { bytes_to_str(utf8_ptr, utf8_len) };
    Value::from_string(PrimitiveString::create_from_utf8(vm, &s)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_string_to_utf8(
    val_bits: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    if !val.is_string() {
        return false;
    }
    alloc_utf8_out(val.as_string().to_utf8(), out_ptr, out_len);
    true
}

pub type EnoUtf8VisitFn = unsafe extern "C" fn(ctx: *mut c_void, ptr: *const u8, len: usize);

pub type EnoOwnPropVisitFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    key_ptr: *const u8,
    key_len: usize,
    val_bits: u64,
) -> bool;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_to_utf8_cb(
    vm_ptr: *mut c_void,
    val_bits: u64,
    ctx: *mut c_void,
    visit_fn: EnoUtf8VisitFn,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let val = unsafe { Value::from_raw(val_bits) };
    if val.is_string() {
        let pstr = val.as_string();
        let view = pstr.utf16_string_view();
        match view {
            Utf16View::Ascii(bytes) => unsafe { visit_fn(ctx, bytes.as_ptr(), bytes.len()) },
            _ => {
                let s = view.to_utf8();
                unsafe { visit_fn(ctx, s.as_ptr(), s.len()) };
            }
        }
        set_res_out(out_is_err, out_err_bits, false, Value::UNDEFINED.to_raw());
        return;
    }
    match val.to_utf16_string(vm) {
        Ok(u16s) => {
            let view = Utf16View::of_string(&u16s);
            match view {
                Utf16View::Ascii(bytes) => unsafe { visit_fn(ctx, bytes.as_ptr(), bytes.len()) },
                _ => {
                    let s = view.to_utf8();
                    unsafe { visit_fn(ctx, s.as_ptr(), s.len()) };
                }
            }
            set_res_out(out_is_err, out_err_bits, false, Value::UNDEFINED.to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_for_each_own_prop(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    priv_syms_ptr: *const u64,
    priv_syms_len: usize,
    ctx: *mut c_void,
    visit_fn: EnoOwnPropVisitFn,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(
            out_is_err,
            out_err_bits,
            true,
            Value::from_object(err).to_raw(),
        );
        return;
    }
    let priv_syms: &[u64] = if priv_syms_ptr.is_null() || priv_syms_len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(priv_syms_ptr, priv_syms_len) }
    };
    let obj = target.as_object();
    let keys = match obj.enumerable_own_property_names(vm, PropertyKind::Key) {
        Ok(keys) => keys,
        Err(throw) => {
            set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
            return;
        }
    };
    for i in 0..keys.len() {
        let k = keys.get(i).expect("index in bounds");
        if priv_syms.contains(&k.to_raw()) {
            continue;
        }
        let pk = match k.to_property_key(vm) {
            Ok(pk) => pk,
            Err(throw) => {
                set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                return;
            }
        };
        let val = match obj.get(vm, &pk) {
            Ok(v) => v,
            Err(throw) => {
                set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                return;
            }
        };
        let keep_going = if k.is_string() {
            let pstr = k.as_string();
            let view = pstr.utf16_string_view();
            match view {
                Utf16View::Ascii(bytes) => unsafe {
                    visit_fn(ctx, bytes.as_ptr(), bytes.len(), val.to_raw())
                },
                _ => {
                    let s = view.to_utf8();
                    unsafe { visit_fn(ctx, s.as_ptr(), s.len(), val.to_raw()) }
                }
            }
        } else {
            let s = match k.to_utf16_string(vm) {
                Ok(u) => Utf16View::of_string(&u).to_utf8(),
                Err(throw) => {
                    set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                    return;
                }
            };
            unsafe { visit_fn(ctx, s.as_ptr(), s.len(), val.to_raw()) }
        };
        if !keep_going {
            break;
        }
    }
    set_res_out(out_is_err, out_err_bits, false, Value::UNDEFINED.to_raw());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_to_utf8(
    vm_ptr: *mut c_void,
    val_bits: u64,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let val = unsafe { Value::from_raw(val_bits) };
    if val.is_string() {
        alloc_utf8_out(val.as_string().to_utf8(), out_ptr, out_len);
        set_res_out(out_is_err, out_err_bits, false, val_bits);
        return;
    }
    match val.to_utf16_string(vm) {
        Ok(u16s) => {
            alloc_utf8_out(Utf16View::of_string(&u16s).to_utf8(), out_ptr, out_len);
            set_res_out(out_is_err, out_err_bits, false, Value::UNDEFINED.to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_value_describe(
    val_bits: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) {
    let val = unsafe { Value::from_raw(val_bits) };
    let u16s = val.to_utf16_string_without_side_effects();
    alloc_utf8_out(Utf16View::of_string(&u16s).to_utf8(), out_ptr, out_len);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_value_kind(val_bits: u64) -> i32 {
    let val = unsafe { Value::from_raw(val_bits) };
    if val.is_undefined() {
        0
    } else if val.is_null() {
        1
    } else if val.is_boolean() {
        2
    } else if val.is_int32() {
        3
    } else if val.is_double() {
        4
    } else if val.is_string() {
        5
    } else if val.is_symbol() {
        6
    } else if val.is_bigint() {
        7
    } else if val.is_object() {
        let obj = val.as_object();
        if obj.downcast::<Array>().is_some() {
            8
        } else if obj.is_function() {
            9
        } else if obj.downcast::<Promise>().is_some() {
            10
        } else if obj.has_error_data() {
            11
        } else if obj.downcast::<ArrayBuffer>().is_some() {
            12
        } else if obj.downcast::<TypedArrayBase>().is_some() {
            13
        } else {
            14
        }
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_to_bool(val_bits: u64) -> bool {
    unsafe { Value::from_raw(val_bits) }.to_boolean()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_to_number(
    vm_ptr: *mut c_void,
    val_bits: u64,
    out_double: *mut f64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let val = unsafe { Value::from_raw(val_bits) };
    match val.to_number(vm) {
        Ok(num) => {
            if !out_double.is_null() {
                unsafe { *out_double = num.as_f64() };
            }
            set_res_out(out_is_err, out_bits, false, num.to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_strict_equals(lhs_bits: u64, rhs_bits: u64) -> bool {
    let lhs = unsafe { Value::from_raw(lhs_bits) };
    let rhs = unsafe { Value::from_raw(rhs_bits) };
    if lhs.is_number() && rhs.is_number() {
        return lhs.as_f64() == rhs.as_f64();
    }
    same_value(lhs, rhs)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_bigint_from_i64(vm_ptr: *mut c_void, v: i64) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    Value::from_bigint(BigInt::create_from_i64(vm, v)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_bigint_from_u64(vm_ptr: *mut c_void, v: u64) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    Value::from_bigint(BigInt::create_from_u64(vm, v)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_bigint_from_words(
    vm_ptr: *mut c_void,
    is_negative: bool,
    word_count: usize,
    words_ptr: *const u64,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    if words_ptr.is_null() || word_count == 0 {
        return Value::from_bigint(BigInt::create_from_u64(vm, 0)).to_raw();
    }
    let words = unsafe { core::slice::from_raw_parts(words_ptr, word_count) };
    let mut bytes_be = Vec::with_capacity(word_count * 8);
    for &w in words.iter().rev() {
        bytes_be.extend_from_slice(&w.to_be_bytes());
    }
    let first_nonzero = bytes_be
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes_be.len());
    let trimmed = &bytes_be[first_nonzero..];
    if trimmed.is_empty() {
        return Value::from_bigint(BigInt::create_from_u64(vm, 0)).to_raw();
    }
    Value::from_bigint(BigInt::create_from_magnitude_bytes_be(
        vm,
        is_negative,
        trimmed,
    ))
    .to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_bigint_to_words(
    val_bits: u64,
    out_is_negative: *mut bool,
    inout_word_count: *mut usize,
    out_words: *mut u64,
) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    if !val.is_bigint() {
        return false;
    }
    let bi = val.as_bigint();
    if !out_is_negative.is_null() {
        unsafe { *out_is_negative = bi.is_negative() };
    }
    let bytes_be = bi.magnitude_to_bytes_be();
    let needed = bytes_be.len().div_ceil(8);
    if !inout_word_count.is_null() {
        let cap = unsafe { *inout_word_count };
        unsafe { *inout_word_count = needed };
        if !out_words.is_null() {
            let n = cap.min(needed);
            for i in 0..n {
                let end = bytes_be.len().saturating_sub(i * 8);
                let start = end.saturating_sub(8);
                let mut buf = [0u8; 8];
                let slice = &bytes_be[start..end];
                buf[8 - slice.len()..].copy_from_slice(slice);
                unsafe { *out_words.add(i) = u64::from_be_bytes(buf) };
            }
        }
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_error_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    kind: u8,
    msg_ptr: *const u8,
    msg_len: usize,
    code_ptr: *const u8,
    code_len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let msg_str = unsafe { bytes_to_str(msg_ptr, msg_len) };
    let err_kind = match kind {
        1 => ErrorKind::TypeError,
        2 => ErrorKind::RangeError,
        3 => ErrorKind::SyntaxError,
        4 => ErrorKind::ReferenceError,
        _ => ErrorKind::Error,
    };
    let err = err_kind.create(vm, realm, Utf16String::from_utf8(&msg_str));
    if !code_ptr.is_null() && code_len > 0 {
        let code_str = unsafe { bytes_to_str(code_ptr, code_len) };
        let code_val = Value::from_string(PrimitiveString::create_from_utf8(vm, &code_str));
        err.define_direct_property(
            vm,
            &PropertyKey::from_utf8("code"),
            code_val,
            DEFAULT_ATTRIBUTES,
        );
    }
    Value::from_object(err).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_error_format(
    vm_ptr: *mut c_void,
    err_bits: u64,
    out_ptr: *mut *mut u8,
    out_len: *mut usize,
) -> bool {
    let val = unsafe { Value::from_raw(err_bits) };
    let vm_opt = (!vm_ptr.is_null()).then(|| unsafe { vm_from_abi(vm_ptr.cast()) });
    if val.is_object()
        && let Some(error_data) = val.as_object().error_data()
    {
        let obj = val.as_object();
        let name = vm_opt
            .and_then(|vm| obj.get(vm, &PropertyKey::from_utf8("name")).ok())
            .filter(|v| !v.is_undefined())
            .map_or_else(
                || "Error".to_string(),
                |v| Utf16View::of_string(&v.to_utf16_string_without_side_effects()).to_utf8(),
            );
        let msg = vm_opt
            .and_then(|vm| obj.get(vm, &PropertyKey::from_utf8("message")).ok())
            .filter(|v| !v.is_undefined())
            .map(|v| Utf16View::of_string(&v.to_utf16_string_without_side_effects()).to_utf8())
            .unwrap_or_default();
        let mut out = name;
        if !msg.is_empty() {
            out.push_str(": ");
            out.push_str(&msg);
        }
        let stack_u16 = error_data.stack_string(CompactTraceback::Yes);
        let stack = Utf16View::of_string(&stack_u16).to_utf8();
        if !stack.is_empty() {
            out.push('\n');
            out.push_str(&stack);
        }
        alloc_utf8_out(out, out_ptr, out_len);
        return true;
    }
    if let Some(vm) = vm_opt
        && let Ok(u16s) = val.to_utf16_string(vm)
    {
        alloc_utf8_out(Utf16View::of_string(&u16s).to_utf8(), out_ptr, out_len);
        return true;
    }
    let u16s = val.to_utf16_string_without_side_effects();
    alloc_utf8_out(Utf16View::of_string(&u16s).to_utf8(), out_ptr, out_len);
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_proto_bits(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    Value::from_object(realm.intrinsics().object_prototype(vm)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_array_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    items_ptr: *const u64,
    len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let vals = unsafe { decode_args(items_ptr, len) };
    let arr = Array::create_from(vm, realm, &vals);
    Value::from_object(arr).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_array_length(
    vm_ptr: *mut c_void,
    val_bits: u64,
    out_ok: *mut bool,
) -> usize {
    if !out_ok.is_null() {
        unsafe { *out_ok = false };
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let val = unsafe { Value::from_raw(val_bits) };
    if !val.is_object() {
        return 0;
    }
    match length_of_array_like(vm, &val.as_object()) {
        Ok(len) => {
            if !out_ok.is_null() {
                unsafe { *out_ok = true };
            }
            len as usize
        }
        Err(_) => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_host_function_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    host_class_ptr: *const JSHostClass,
    name_ptr: *const u8,
    name_len: usize,
    length: i32,
    with_own_props: bool,
    cell_ptr: *mut c_void,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let host_class = unsafe { &*host_class_ptr };
    let name = unsafe { bytes_to_str(name_ptr, name_len) };
    let fly = Utf16FlyString::from_utf8(&name);
    let data = NonNull::new(cell_ptr);
    let fn_obj = if with_own_props {
        unsafe { HostFunction::create(vm, realm, host_class, fly, length, None, data) }
    } else {
        unsafe {
            HostFunction::create_without_own_properties(vm, realm, host_class, fly, None, data)
        }
    };
    Value::from_object(fn_obj).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_host_function_info(
    val_bits: u64,
    out_host_class: *mut *const JSHostClass,
    out_host_data: *mut *mut c_void,
) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    if !val.is_object() {
        return false;
    }
    let Some(hf) = val.as_object().downcast::<HostFunction>() else {
        return false;
    };
    if !out_host_class.is_null() {
        unsafe { *out_host_class = core::ptr::from_ref(hf.host_class) };
    }
    if !out_host_data.is_null() {
        unsafe { *out_host_data = hf.host_data.as_ptr() };
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_call(
    vm_ptr: *mut c_void,
    fn_bits: u64,
    this_bits: u64,
    args_ptr: *const u64,
    arg_count: usize,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let fn_val = unsafe { Value::from_raw(fn_bits) };
    let this_val = unsafe { Value::from_raw(this_bits) };
    let args = unsafe { decode_args(args_ptr, arg_count) };
    match call(vm, fn_val, this_val, &args) {
        Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_construct(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    ctor_bits: u64,
    args_ptr: *const u64,
    arg_count: usize,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let ctor_val = unsafe { Value::from_raw(ctor_bits) };
    if !ctor_val.is_constructor() {
        let err = ErrorKind::TypeError.create(
            vm,
            realm,
            Utf16String::from_utf8("Value is not a constructor"),
        );
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let args = unsafe { decode_args(args_ptr, arg_count) };
    match construct(vm, ctor_val.as_function(), &args, None) {
        Ok(obj) => set_res_out(
            out_is_err,
            out_bits,
            false,
            Value::from_object(obj).to_raw(),
        ),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_instance_of(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    lhs_bits: u64,
    rhs_bits: u64,
    out_matched: *mut bool,
    out_is_err: *mut bool,
    out_err_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let lhs = unsafe { Value::from_raw(lhs_bits) };
    let rhs = unsafe { Value::from_raw(rhs_bits) };
    if !rhs.is_object() {
        let err = ErrorKind::TypeError.create(
            vm,
            realm,
            Utf16String::from_utf8("Right-hand side of 'instanceof' is not an object"),
        );
        set_res_out(
            out_is_err,
            out_err_bits,
            true,
            Value::from_object(err).to_raw(),
        );
        return;
    }
    let has_instance_key = PropertyKey::from_symbol(vm.well_known_symbols().has_instance);
    let handler = match rhs.get_method(vm, &has_instance_key) {
        Ok(h) => h,
        Err(throw) => {
            set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
            return;
        }
    };
    let mut matched = false;
    if let Some(handler_fn) = handler {
        match call(vm, Value::from_object(handler_fn), rhs, &[lhs]) {
            Ok(v) => matched = v.to_boolean(),
            Err(throw) => {
                set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                return;
            }
        }
    } else {
        if !rhs.is_function() {
            let err = ErrorKind::TypeError.create(
                vm,
                realm,
                Utf16String::from_utf8("Right-hand side of 'instanceof' is not callable"),
            );
            set_res_out(
                out_is_err,
                out_err_bits,
                true,
                Value::from_object(err).to_raw(),
            );
            return;
        }
        if lhs.is_object() {
            let target_proto = match rhs
                .as_object()
                .get(vm, &PropertyKey::from_utf8("prototype"))
            {
                Ok(v) => v,
                Err(throw) => {
                    set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                    return;
                }
            };
            if !target_proto.is_object() {
                let err = ErrorKind::TypeError.create(
                    vm,
                    realm,
                    Utf16String::from_utf8("Function has non-object prototype in instanceof check"),
                );
                set_res_out(
                    out_is_err,
                    out_err_bits,
                    true,
                    Value::from_object(err).to_raw(),
                );
                return;
            }
            let target_proto_obj = target_proto.as_object();
            let mut cursor = Some(lhs.as_object());
            while let Some(cur) = cursor {
                match cur.internal_get_prototype_of(vm) {
                    Ok(parent) => {
                        cursor = parent;
                        if cursor == Some(target_proto_obj) {
                            matched = true;
                            break;
                        }
                    }
                    Err(throw) => {
                        set_res_out(out_is_err, out_err_bits, true, throw.value().to_raw());
                        return;
                    }
                }
            }
        }
    }
    if !out_matched.is_null() {
        unsafe { *out_matched = matched };
    }
    set_res_out(
        out_is_err,
        out_err_bits,
        false,
        Value::from_bool(matched).to_raw(),
    );
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_keys(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    priv_syms_ptr: *const u64,
    priv_syms_len: usize,
    own_only_all: bool,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let priv_syms: &[u64] = if priv_syms_ptr.is_null() || priv_syms_len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(priv_syms_ptr, priv_syms_len) }
    };
    let keys_res = if own_only_all {
        target.as_object().internal_own_property_keys(vm)
    } else {
        target
            .as_object()
            .enumerable_own_property_names(vm, PropertyKind::Key)
    };
    match keys_res {
        Ok(keys) => {
            let mut filtered = Vec::with_capacity(keys.len());
            for i in 0..keys.len() {
                let k = keys.get(i).expect("index in bounds");
                let raw = k.to_raw();
                if !priv_syms.contains(&raw) {
                    filtered.push(k);
                }
            }
            let arr = Array::create_from(vm, realm, &filtered);
            set_res_out(
                out_is_err,
                out_bits,
                false,
                Value::from_object(arr).to_raw(),
            );
        }
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_get_all_property_names(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    priv_syms_ptr: *const u64,
    priv_syms_len: usize,
    own_only: bool,
    filter: u32,
    numbers_to_strings: bool,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let priv_syms: &[u64] = if priv_syms_ptr.is_null() || priv_syms_len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(priv_syms_ptr, priv_syms_len) }
    };
    let mut collected = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    let mut cursor = Some(target.as_object());
    while let Some(cur) = cursor {
        let own_res = cur.internal_own_property_keys(vm);
        let keys = match own_res {
            Ok(k) => k,
            Err(throw) => {
                set_res_out(out_is_err, out_bits, true, throw.value().to_raw());
                return;
            }
        };
        for i in 0..keys.len() {
            let k_val = keys.get(i).expect("index in bounds");
            if priv_syms.contains(&k_val.to_raw()) {
                continue;
            }
            if (filter & (1u32 << 3)) != 0 && !k_val.is_symbol() {
                continue;
            }
            if (filter & (1u32 << 4)) != 0 && k_val.is_symbol() {
                continue;
            }
            let Ok(pk) = k_val.to_property_key(vm) else {
                continue;
            };
            if !seen.insert(pk.raw_bits()) {
                continue;
            }
            let Ok(Some(desc)) = cur.internal_get_own_property(vm, &pk) else {
                continue;
            };
            if (filter & 1u32) != 0 && !desc.writable.unwrap_or(false) {
                continue;
            }
            if (filter & (1u32 << 1)) != 0 && !desc.enumerable.unwrap_or(false) {
                continue;
            }
            if (filter & (1u32 << 2)) != 0 && !desc.configurable.unwrap_or(false) {
                continue;
            }
            if !numbers_to_strings && pk.is_number() {
                collected.push(Value::from_f64(f64::from(pk.as_number())));
            } else {
                collected.push(k_val);
            }
        }
        if own_only {
            break;
        }
        cursor = cur.internal_get_prototype_of(vm).unwrap_or(None);
    }
    let arr = Array::create_from(vm, realm, &collected);
    set_res_out(
        out_is_err,
        out_bits,
        false,
        Value::from_object(arr).to_raw(),
    );
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_set_prototype(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    proto_bits: u64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let proto_val = unsafe { Value::from_raw(proto_bits) };
    let proto = proto_val.is_object().then(|| proto_val.as_object());
    match target.as_object().internal_set_prototype_of(vm, proto) {
        Ok(b) => set_res_out(out_is_err, out_bits, false, Value::from_bool(b).to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_get_prototype(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    match target.as_object().internal_get_prototype_of(vm) {
        Ok(Some(proto)) => set_res_out(
            out_is_err,
            out_bits,
            false,
            Value::from_object(proto).to_raw(),
        ),
        Ok(None) => set_res_out(out_is_err, out_bits, false, Value::NULL.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_op_val(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    op: u8, // 0=get, 1=set, 2=has, 3=has_own, 4=delete
    obj_bits: u64,
    key_bits: u64,
    val_bits: u64,
    out_bool: *mut bool,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    if !out_bool.is_null() {
        unsafe { *out_bool = false };
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let key_val = unsafe { Value::from_raw(key_bits) };
    let pk = match key_val.to_property_key(vm) {
        Ok(pk) => pk,
        Err(throw) => {
            set_res_out(out_is_err, out_bits, true, throw.value().to_raw());
            return;
        }
    };
    let obj = target.as_object();
    match op {
        0 => match obj.get(vm, &pk) {
            Ok(v) => set_res_out(out_is_err, out_bits, false, v.to_raw()),
            Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
        },
        1 => match obj.set(
            vm,
            &pk,
            unsafe { Value::from_raw(val_bits) },
            ShouldThrowExceptions::Yes,
        ) {
            Ok(()) => set_res_out(out_is_err, out_bits, false, Value::UNDEFINED.to_raw()),
            Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
        },
        2 => match obj.has_property(vm, &pk) {
            Ok(b) => {
                if !out_bool.is_null() {
                    unsafe { *out_bool = b };
                }
                set_res_out(out_is_err, out_bits, false, Value::from_bool(b).to_raw());
            }
            Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
        },
        3 => match obj.has_own_property(vm, &pk) {
            Ok(b) => {
                if !out_bool.is_null() {
                    unsafe { *out_bool = b };
                }
                set_res_out(out_is_err, out_bits, false, Value::from_bool(b).to_raw());
            }
            Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
        },
        _ => match obj.internal_delete(vm, &pk) {
            Ok(b) => {
                if !out_bool.is_null() {
                    unsafe { *out_bool = b };
                }
                set_res_out(out_is_err, out_bits, false, Value::from_bool(b).to_raw());
            }
            Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_define_prop_val(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    key_bits: u64,
    has_value: bool,
    value_bits: u64,
    has_getter: bool,
    getter_bits: u64,
    has_setter: bool,
    setter_bits: u64,
    writable: bool,
    enumerable: bool,
    configurable: bool,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let pk = match unsafe { Value::from_raw(key_bits) }.to_property_key(vm) {
        Ok(pk) => pk,
        Err(throw) => {
            set_res_out(out_is_err, out_bits, true, throw.value().to_raw());
            return;
        }
    };
    let mut desc = PropertyDescriptor::default();
    if has_getter || has_setter {
        if has_getter {
            let gv = unsafe { Value::from_raw(getter_bits) };
            desc.get = Some(gv.is_function().then(|| gv.as_function()));
        }
        if has_setter {
            let sv = unsafe { Value::from_raw(setter_bits) };
            desc.set = Some(sv.is_function().then(|| sv.as_function()));
        }
    } else if has_value {
        desc.value = Some(unsafe { Value::from_raw(value_bits) });
        desc.writable = Some(writable);
    }
    desc.enumerable = Some(enumerable);
    desc.configurable = Some(configurable);

    match target
        .as_object()
        .internal_define_own_property(vm, &pk, &mut desc, None)
    {
        Ok(true) => set_res_out(out_is_err, out_bits, false, Value::UNDEFINED.to_raw()),
        Ok(false) => {
            let err = ErrorKind::TypeError.create(
                vm,
                realm,
                Utf16String::from_utf8("Cannot define property"),
            );
            set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_object_set_integrity(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    obj_bits: u64,
    sealed: bool,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let target = unsafe { Value::from_raw(obj_bits) };
    if !target.is_object() {
        let err = ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected object"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let level = if sealed {
        IntegrityLevel::Sealed
    } else {
        IntegrityLevel::Frozen
    };
    match target.as_object().set_integrity_level(vm, level) {
        Ok(b) => set_res_out(out_is_err, out_bits, false, Value::from_bool(b).to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_buffer_info(
    val_bits: u64,
    out_ptr: *mut *mut u8,
    out_byte_len: *mut usize,
    out_ta_kind: *mut i32,
    out_ab_bits: *mut u64,
    out_byte_offset: *mut usize,
) -> i32 {
    if !out_ptr.is_null() {
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    if !out_byte_len.is_null() {
        unsafe { *out_byte_len = 0 };
    }
    if !out_ta_kind.is_null() {
        unsafe { *out_ta_kind = -1 };
    }
    if !out_ab_bits.is_null() {
        unsafe { *out_ab_bits = Value::UNDEFINED.to_raw() };
    }
    if !out_byte_offset.is_null() {
        unsafe { *out_byte_offset = 0 };
    }

    let val = unsafe { Value::from_raw(val_bits) };
    if !val.is_object() {
        return 0;
    }
    let obj = val.as_object();

    if let Some(ab) = obj.downcast::<ArrayBuffer>() {
        if ab.is_detached() {
            if !out_ab_bits.is_null() {
                unsafe { *out_ab_bits = val_bits };
            }
            return 1;
        }
        let len = ab.byte_length();
        if !out_byte_len.is_null() {
            unsafe { *out_byte_len = len };
        }
        if !out_ptr.is_null() {
            let ptr = if len > 0 {
                ab.with_data_block(|db| db.data_at(0))
            } else {
                core::ptr::null_mut()
            };
            unsafe { *out_ptr = ptr };
        }
        if !out_ab_bits.is_null() {
            unsafe { *out_ab_bits = val_bits };
        }
        return 1;
    }
    if let Some(ta) = obj.downcast::<TypedArrayBase>() {
        let witness = make_typed_array_with_buffer_witness_record(&ta, ArrayBufferOrder::Unordered);
        let ab = ta.viewed_array_buffer();
        if !out_ta_kind.is_null() {
            unsafe { *out_ta_kind = typed_array_kind_to_abi(ta.kind()) };
        }
        if !out_ab_bits.is_null() {
            unsafe { *out_ab_bits = Value::from_object(ab).to_raw() };
        }
        if !out_byte_offset.is_null() {
            unsafe { *out_byte_offset = ta.byte_offset() };
        }
        if is_typed_array_out_of_bounds(&witness) || ab.is_detached() {
            return 2;
        }
        let blen = typed_array_byte_length(&witness);
        if !out_byte_len.is_null() {
            unsafe { *out_byte_len = blen };
        }
        if !out_ptr.is_null() {
            let ptr = if blen > 0 {
                ab.with_data_block(|db| db.data_at(ta.byte_offset()))
            } else {
                core::ptr::null_mut()
            };
            unsafe { *out_ptr = ptr };
        }
        return 2;
    }
    if let Some(dv) = obj.downcast::<DataView>() {
        let witness = make_data_view_with_buffer_witness_record(dv, ArrayBufferOrder::Unordered);
        let ab = dv.viewed_array_buffer();
        if !out_ab_bits.is_null() {
            unsafe { *out_ab_bits = Value::from_object(ab).to_raw() };
        }
        if !out_byte_offset.is_null() {
            unsafe { *out_byte_offset = dv.byte_offset() };
        }
        if is_view_out_of_bounds(&witness) || ab.is_detached() {
            return 3;
        }
        let blen = get_view_byte_length(&witness);
        if !out_byte_len.is_null() {
            unsafe { *out_byte_len = blen };
        }
        if !out_ptr.is_null() {
            let ptr = if blen > 0 {
                ab.with_data_block(|db| db.data_at(dv.byte_offset()))
            } else {
                core::ptr::null_mut()
            };
            unsafe { *out_ptr = ptr };
        }
        return 3;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_arraybuffer_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    byte_length: usize,
    data_ptr: *const u8,
    data_len: usize,
    out_ptr: *mut *mut u8,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    if !out_ptr.is_null() {
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    if !data_ptr.is_null() && data_len > 0 {
        let slice = unsafe { core::slice::from_raw_parts(data_ptr, data_len) };
        let ab = ArrayBuffer::create_from_bytes(vm, realm, slice, ArrayBufferShared::No);
        if !out_ptr.is_null() {
            unsafe { *out_ptr = ab.with_data_block(|db| db.data_at(0)) };
        }
        set_res_out(out_is_err, out_bits, false, Value::from_object(ab).to_raw());
        return;
    }
    match ArrayBuffer::create(vm, realm, byte_length, ArrayBufferShared::No) {
        Ok(ab) => {
            if !out_ptr.is_null() && byte_length > 0 {
                unsafe { *out_ptr = ab.with_data_block(|db| db.data_at(0)) };
            }
            set_res_out(out_is_err, out_bits, false, Value::from_object(ab).to_raw());
        }
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_arraybuffer_from_external(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    owner_cell_ptr: *mut c_void,
    handle_index: u32,
    handle_generation: u32,
    fixed_byte_len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let slot = ForeignCellSlot::empty();
    unsafe { slot.set(NonNull::new(owner_cell_ptr)) };
    let handle: GCPrimitiveStorageHandle =
        (u64::from(handle_generation) << 32) | u64::from(handle_index);
    let storage = ExternalPrimitiveStorage::new(slot, handle, Some(fixed_byte_len));
    let block = DataBlock::external(storage, ArrayBufferShared::No);
    let ab = ArrayBuffer::create_from_data_block(vm, realm, block);
    Value::from_object(ab).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_uint8_array_from_bytes(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    data_ptr: *const u8,
    len: usize,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let slice = if data_ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(data_ptr, len) }
    };
    let ab = ArrayBuffer::create_from_bytes(vm, realm, slice, ArrayBufferShared::No);
    let arr = Uint8Array::create_on_buffer(vm, realm, len, ab);
    Value::from_object(arr).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_arraybuffer_detach(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    ab_bits: u64,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let val = unsafe { Value::from_raw(ab_bits) };
    let Some(ab) = val
        .is_object()
        .then(|| val.as_object().downcast::<ArrayBuffer>())
        .flatten()
    else {
        let err =
            ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected ArrayBuffer"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    };
    match detach_array_buffer(vm, ab, None) {
        Ok(()) => set_res_out(out_is_err, out_bits, false, Value::UNDEFINED.to_raw()),
        Err(throw) => set_res_out(out_is_err, out_bits, true, throw.value().to_raw()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_arraybuffer_is_detached(ab_bits: u64) -> bool {
    let val = unsafe { Value::from_raw(ab_bits) };
    val.is_object()
        && val
            .as_object()
            .downcast::<ArrayBuffer>()
            .is_some_and(|ab| ab.is_detached())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_typedarray_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    ta_kind: i32,
    length: usize,
    ab_bits: u64,
    byte_offset: usize,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let val = unsafe { Value::from_raw(ab_bits) };
    let Some(ab) = val
        .is_object()
        .then(|| val.as_object().downcast::<ArrayBuffer>())
        .flatten()
    else {
        let err =
            ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected ArrayBuffer"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    };
    let Some(kind) = typed_array_kind_from_abi(ta_kind) else {
        let err = ErrorKind::RangeError.create(
            vm,
            realm,
            Utf16String::from_utf8("Invalid TypedArray kind"),
        );
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    };
    let elem_size = kind.element_type().size();
    let Some(byte_len) = length.checked_mul(elem_size) else {
        let err = ErrorKind::RangeError.create(
            vm,
            realm,
            Utf16String::from_utf8("TypedArray bounds overflow"),
        );
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    };
    if ab.is_detached()
        || byte_offset > ab.byte_length()
        || byte_len > ab.byte_length() - byte_offset
    {
        let err = ErrorKind::RangeError.create(
            vm,
            realm,
            Utf16String::from_utf8("TypedArray bounds exceed ArrayBuffer"),
        );
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let ta = if byte_offset == 0 && length * elem_size == ab.byte_length() {
        create_typed_array_on_buffer(vm, realm, kind, length, ab)
    } else {
        TypedArrayBase::create_from_slots(
            vm,
            realm,
            kind,
            ab,
            ByteLength::Length(length),
            ByteLength::Length(byte_len),
            byte_offset,
        )
    };
    set_res_out(out_is_err, out_bits, false, Value::from_object(ta).to_raw());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_is_dataview(val_bits: u64) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    val.is_object() && val.as_object().downcast::<DataView>().is_some()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_dataview_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    byte_length: usize,
    ab_bits: u64,
    byte_offset: usize,
    out_is_err: *mut bool,
    out_bits: *mut u64,
) {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    let val = unsafe { Value::from_raw(ab_bits) };
    let Some(ab) = val
        .is_object()
        .then(|| val.as_object().downcast::<ArrayBuffer>())
        .flatten()
    else {
        let err =
            ErrorKind::TypeError.create(vm, realm, Utf16String::from_utf8("Expected ArrayBuffer"));
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    };
    if ab.is_detached()
        || byte_offset > ab.byte_length()
        || byte_length > ab.byte_length() - byte_offset
    {
        let err = ErrorKind::RangeError.create(
            vm,
            realm,
            Utf16String::from_utf8("DataView bounds exceed ArrayBuffer"),
        );
        set_res_out(out_is_err, out_bits, true, Value::from_object(err).to_raw());
        return;
    }
    let dv = DataView::create(vm, realm, ab, ByteLength::Length(byte_length), byte_offset);
    set_res_out(out_is_err, out_bits, false, Value::from_object(dv).to_raw());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_date_create(
    vm_ptr: *mut c_void,
    realm_ptr: *mut c_void,
    time_ms: f64,
) -> u64 {
    let vm = unsafe { vm_from_abi(vm_ptr.cast()) };
    let realm = unsafe { realm_from_ptr(realm_ptr) };
    Value::from_object(Date::create(vm, realm, time_ms)).to_raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_is_date(val_bits: u64) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    val.is_object() && val.as_object().downcast::<Date>().is_some()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eno_shim_date_value(val_bits: u64, out_time: *mut f64) -> bool {
    let val = unsafe { Value::from_raw(val_bits) };
    let Some(date) = val
        .is_object()
        .then(|| val.as_object().downcast::<Date>())
        .flatten()
    else {
        return false;
    };
    if !out_time.is_null() {
        unsafe { *out_time = date.date_value() };
    }
    true
}
