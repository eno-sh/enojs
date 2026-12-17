//! Thin staticlib shim bridging `eno_js_bridge.cpp` to Ladybird `libjs_rust::api`
//! for module parsing, module loading hooks, import.meta properties, and JSON stringify.

#![cfg(not(test))]

#[path = "../../../vendor/ladybird/Libraries/RustDemangle.rs"]
mod rust_demangle;

#[path = "../../../vendor/ladybird/Libraries/RustPanic.rs"]
mod rust_panic;

use core::cell::RefCell;
use core::ffi::c_void;
use core::ptr::NonNull;
use std::collections::HashMap;

use ak::{Utf16FlyString, Utf16String};
use libjs_rust::api::{
    Gc, ImportedModulePayload, ImportedModuleReferrer, JSONObject, MarkedVec, Module, ModuleRequest, Object,
    Promise, PropertyKey, Realm, SourceCode, SourceTextModule, Throw, Utf16View, Value, Vm,
    finish_loading_imported_module, parse_json_module, vm_from_abi,
};

type AppendImportMetaFn = unsafe extern "C" fn(
    sink_ctx: *mut c_void,
    key_ptr: *const u8,
    key_len: usize,
    val_bits: u64,
);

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
        unsafe { (hooks.import_meta_fn)(hooks.owner_ctx, mod_ptr, sink_ctx, append_import_meta_prop) };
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
        ImportedModuleReferrer::CyclicModule(module) => (1, module.upcast::<Module>().as_ptr().cast()),
        ImportedModuleReferrer::Realm(_) => (2, core::ptr::null_mut()),
    };

    let spec = Utf16View::of_fly_string(&module_request.module_specifier).to_utf8();
    let attr_type = module_request
        .attributes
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
    let realm_nn = NonNull::new(realm_ptr.cast::<Realm>()).expect("live realm");
    let realm = unsafe { Gc::from_non_null(realm_nn) };

    let code_str = unsafe { bytes_to_str(code_ptr, code_len) };
    let fname_str = unsafe { bytes_to_str(fname_ptr, fname_len) };
    let display_str = unsafe { bytes_to_str(display_ptr, display_len) };
    let source = SourceCode::create(Utf16String::from_utf8(&display_str), Utf16String::from_utf8(&code_str));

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
    let realm_nn = NonNull::new(realm_ptr.cast::<Realm>()).expect("live realm");
    let realm = unsafe { Gc::from_non_null(realm_nn) };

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
pub unsafe extern "C" fn eno_shim_module_get_export(
    vm_ptr: *mut c_void,
    module_ptr: *mut c_void,
    name_ptr: *const u8,
    name_len: usize,
    out_is_err: *mut bool,
    out_val_bits: *mut u64,
) {
    let set_out = |is_err: bool, val_bits: u64| {
        if !out_is_err.is_null() {
            unsafe { *out_is_err = is_err };
        }
        if !out_val_bits.is_null() {
            unsafe { *out_val_bits = val_bits };
        }
    };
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
