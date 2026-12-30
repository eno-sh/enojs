#![allow(dead_code)]

use std::ffi::c_void;

#[repr(C)]
pub struct EnoVm {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct EnoRootHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct EnoPromiseCapHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct EnoModuleHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct EnoWeakHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct EnoFinalizerHandle {
    _opaque: [u8; 0],
}

pub type EnoJsValue = u64;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EnoResult {
    pub ok: bool,
    pub value: EnoJsValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EnoString {
    pub ptr: *mut u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct EnoBytes {
    pub ptr: *mut u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnoValueKind {
    Undefined = 0,
    Null = 1,
    Boolean = 2,
    Int32 = 3,
    Double = 4,
    String = 5,
    Symbol = 6,
    BigInt = 7,
    Array = 8,
    Function = 9,
    Promise = 10,
    Error = 11,
    ArrayBuffer = 12,
    TypedArray = 13,
    Object = 14,
}

pub type EnoHostFnCallback = extern "C" fn(
    host_ctx: *mut c_void,
    fn_id: u64,
    this_val: EnoJsValue,
    args: *const EnoJsValue,
    arg_count: usize,
) -> EnoResult;

pub type EnoDropFnCallback = extern "C" fn(host_ctx: *mut c_void, fn_id: u64);

pub type EnoResolveModuleCallback = extern "C" fn(
    host_ctx: *mut c_void,
    vm: *mut EnoVm,
    referrer_ptr: *const u8,
    referrer_len: usize,
    specifier_ptr: *const u8,
    specifier_len: usize,
    attr_type_ptr: *const u8,
    attr_type_len: usize,
    out_module: *mut *mut EnoModuleHandle,
) -> EnoResult;

pub type EnoGoalCheckFn = extern "C" fn(goal_ctx: *mut c_void) -> bool;

pub type EnoSpinEventLoopCallback = extern "C" fn(
    host_ctx: *mut c_void,
    vm: *mut EnoVm,
    goal_met: EnoGoalCheckFn,
    goal_ctx: *mut c_void,
);

pub type EnoPopulateImportMetaCallback = extern "C" fn(
    host_ctx: *mut c_void,
    vm: *mut EnoVm,
    meta_bag: EnoJsValue,
    filename_ptr: *const u8,
    filename_len: usize,
) -> EnoResult;

pub type EnoFinalizeCallback = extern "C" fn(host_ctx: *mut c_void, finalizer_id: u64);

pub type EnoUtf8VisitFn = extern "C" fn(ctx: *mut c_void, ptr: *const u8, len: usize);

pub type EnoOwnPropVisitFn =
    extern "C" fn(ctx: *mut c_void, key_ptr: *const u8, key_len: usize, val: EnoJsValue) -> bool;

#[repr(C)]
pub struct EnoHostCallbacks {
    pub host_ctx: *mut c_void,
    pub call_fn: Option<EnoHostFnCallback>,
    pub drop_fn: Option<EnoDropFnCallback>,
    pub resolve_module_fn: Option<EnoResolveModuleCallback>,
    pub spin_event_loop_fn: Option<EnoSpinEventLoopCallback>,
    pub populate_import_meta_fn: Option<EnoPopulateImportMetaCallback>,
    pub finalize_fn: Option<EnoFinalizeCallback>,
}

unsafe extern "C" {
    pub fn eno_js_vm_create(callbacks: EnoHostCallbacks) -> *mut EnoVm;
    pub fn eno_js_vm_destroy(vm: *mut EnoVm);
    pub fn eno_js_global_object(vm: *mut EnoVm) -> EnoJsValue;
    pub fn eno_js_collect_garbage(vm: *mut EnoVm);

    pub fn eno_js_undefined() -> EnoJsValue;
    pub fn eno_js_null() -> EnoJsValue;
    pub fn eno_js_bool(v: bool) -> EnoJsValue;
    pub fn eno_js_int32(v: i32) -> EnoJsValue;
    pub fn eno_js_number(v: f64) -> EnoJsValue;
    pub fn eno_js_string(vm: *mut EnoVm, utf8: *const u8, len: usize) -> EnoJsValue;
    pub fn eno_js_bigint_from_i64(vm: *mut EnoVm, v: i64) -> EnoJsValue;
    pub fn eno_js_bigint_from_u64(vm: *mut EnoVm, v: u64) -> EnoJsValue;

    pub fn eno_js_value_kind(v: EnoJsValue) -> EnoValueKind;
    pub fn eno_js_value_raw_bits(v: EnoJsValue) -> u64;
    pub fn eno_js_to_bool(v: EnoJsValue) -> bool;
    pub fn eno_js_as_int32(v: EnoJsValue) -> i32;
    pub fn eno_js_as_double(v: EnoJsValue) -> f64;
    pub fn eno_js_to_number(vm: *mut EnoVm, v: EnoJsValue, out: *mut f64) -> EnoResult;
    pub fn eno_js_to_utf8(vm: *mut EnoVm, v: EnoJsValue, out: *mut EnoString) -> EnoResult;
    pub fn eno_js_to_utf8_cb(
        vm: *mut EnoVm,
        v: EnoJsValue,
        ctx: *mut c_void,
        visit_fn: EnoUtf8VisitFn,
    ) -> EnoResult;
    pub fn eno_js_string_to_utf8(v: EnoJsValue, out: *mut EnoString) -> bool;
    pub fn eno_js_value_describe(v: EnoJsValue, out: *mut EnoString) -> bool;
    pub fn eno_js_string_free(ptr: *mut u8, len: usize);

    pub fn eno_js_uint8_array_from_bytes(vm: *mut EnoVm, data: *const u8, len: usize) -> EnoResult;
    pub fn eno_js_array_buffer_from_bytes(vm: *mut EnoVm, data: *const u8, len: usize)
        -> EnoResult;
    pub fn eno_js_extract_bytes(v: EnoJsValue, out: *mut EnoBytes) -> bool;
    pub fn eno_js_write_bytes(v: EnoJsValue, offset: usize, src: *const u8, len: usize) -> bool;
    pub fn eno_js_bytes_free(ptr: *mut u8, len: usize);

    pub fn eno_js_object_create(vm: *mut EnoVm) -> EnoResult;
    pub fn eno_js_object_create_with_proto(vm: *mut EnoVm, proto: EnoJsValue) -> EnoResult;
    pub fn eno_js_array_create(vm: *mut EnoVm, items: *const EnoJsValue, len: usize) -> EnoResult;
    pub fn eno_js_array_length(vm: *mut EnoVm, arr: EnoJsValue, ok: *mut bool) -> usize;
    pub fn eno_js_object_get(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: *const u8,
        len: usize,
    ) -> EnoResult;
    pub fn eno_js_object_get_index(vm: *mut EnoVm, obj: EnoJsValue, idx: u32) -> EnoResult;
    pub fn eno_js_object_set(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: *const u8,
        len: usize,
        val: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_object_set_direct(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: *const u8,
        len: usize,
        val: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_object_set_index(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        idx: u32,
        val: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_object_define_readonly(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: *const u8,
        len: usize,
        val: EnoJsValue,
        enumerable: bool,
    ) -> EnoResult;
    pub fn eno_js_object_has_own(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: *const u8,
        len: usize,
        out: *mut bool,
    ) -> EnoResult;
    pub fn eno_js_object_keys(vm: *mut EnoVm, obj: EnoJsValue) -> EnoResult;
    pub fn eno_js_object_for_each_own_prop(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        ctx: *mut c_void,
        visit_fn: EnoOwnPropVisitFn,
    ) -> EnoResult;
    pub fn eno_js_object_own_keys(vm: *mut EnoVm, obj: EnoJsValue) -> EnoResult;
    pub fn eno_js_object_set_prototype(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        proto: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_object_get_prototype(vm: *mut EnoVm, obj: EnoJsValue) -> EnoResult;
    pub fn eno_js_instance_of(
        vm: *mut EnoVm,
        val: EnoJsValue,
        ctor: EnoJsValue,
        out: *mut bool,
    ) -> EnoResult;

    pub fn eno_js_function_create(
        vm: *mut EnoVm,
        name: *const u8,
        name_len: usize,
        length: i32,
        fn_id: u64,
        is_constructor: bool,
    ) -> EnoResult;
    pub fn eno_js_call(
        vm: *mut EnoVm,
        fn_val: EnoJsValue,
        this_val: EnoJsValue,
        args: *const EnoJsValue,
        arg_count: usize,
    ) -> EnoResult;
    pub fn eno_js_construct(
        vm: *mut EnoVm,
        ctor: EnoJsValue,
        args: *const EnoJsValue,
        arg_count: usize,
    ) -> EnoResult;

    pub fn eno_js_error_create(
        vm: *mut EnoVm,
        kind: u8,
        msg: *const u8,
        msg_len: usize,
        code: *const u8,
        code_len: usize,
    ) -> EnoJsValue;
    pub fn eno_js_error_format(vm: *mut EnoVm, err: EnoJsValue, out: *mut EnoString) -> bool;
    pub fn eno_js_json_parse(vm: *mut EnoVm, json: *const u8, len: usize) -> EnoResult;
    pub fn eno_js_json_stringify(
        vm: *mut EnoVm,
        val: EnoJsValue,
        replacer: EnoJsValue,
        space: EnoJsValue,
    ) -> EnoResult;

    pub fn eno_js_promise_create(
        vm: *mut EnoVm,
        out_cap: *mut *mut EnoPromiseCapHandle,
        out_promise: *mut EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_promise_resolve(
        vm: *mut EnoVm,
        cap: *mut EnoPromiseCapHandle,
        val: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_promise_reject(
        vm: *mut EnoVm,
        cap: *mut EnoPromiseCapHandle,
        err: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_promise_cap_destroy(cap: *mut EnoPromiseCapHandle);
    pub fn eno_js_promise_state(promise: EnoJsValue, out_result: *mut EnoJsValue) -> i32;
    pub fn eno_js_promise_mark_handled(promise: EnoJsValue);

    pub fn eno_js_eval_script(
        vm: *mut EnoVm,
        code: *const u8,
        code_len: usize,
        filename: *const u8,
        filename_len: usize,
    ) -> EnoResult;
    pub fn eno_js_check_script(
        vm: *mut EnoVm,
        code: *const u8,
        code_len: usize,
        filename: *const u8,
        filename_len: usize,
    ) -> EnoResult;
    pub fn eno_js_check_module(
        vm: *mut EnoVm,
        code: *const u8,
        code_len: usize,
        filename: *const u8,
        filename_len: usize,
    ) -> EnoResult;
    pub fn eno_js_parse_source_module(
        vm: *mut EnoVm,
        code: *const u8,
        code_len: usize,
        filename: *const u8,
        filename_len: usize,
        out_module: *mut *mut EnoModuleHandle,
    ) -> EnoResult;
    pub fn eno_js_parse_json_module(
        vm: *mut EnoVm,
        code: *const u8,
        code_len: usize,
        filename: *const u8,
        filename_len: usize,
        out_module: *mut *mut EnoModuleHandle,
    ) -> EnoResult;
    pub fn eno_js_parse_builtin_esm_module(
        vm: *mut EnoVm,
        specifier: *const u8,
        specifier_len: usize,
        exports_obj: EnoJsValue,
        code: *const u8,
        code_len: usize,
        out_module: *mut *mut EnoModuleHandle,
    ) -> EnoResult;
    pub fn eno_js_get_cached_module(
        vm: *mut EnoVm,
        key: *const u8,
        key_len: usize,
        out_module: *mut *mut EnoModuleHandle,
    ) -> bool;
    pub fn eno_js_module_run(vm: *mut EnoVm, module: *mut EnoModuleHandle) -> EnoResult;
    pub fn eno_js_module_get_export(
        vm: *mut EnoVm,
        module: *mut EnoModuleHandle,
        name: *const u8,
        name_len: usize,
    ) -> EnoResult;
    pub fn eno_js_module_namespace(
        vm: *mut EnoVm,
        module: *mut EnoModuleHandle,
        keys: *const *const u8,
        key_lens: *const usize,
        key_count: usize,
    ) -> EnoResult;
    pub fn eno_js_module_destroy(module: *mut EnoModuleHandle);

    pub fn eno_js_drain_microtasks(vm: *mut EnoVm);
    pub fn eno_js_has_pending_microtasks(vm: *mut EnoVm) -> bool;
    pub fn eno_js_get_async_context_id(vm: *mut EnoVm) -> u64;
    pub fn eno_js_set_async_context_id(vm: *mut EnoVm, id: u64);
    pub fn eno_js_take_unhandled_rejections(
        vm: *mut EnoVm,
        out_promises: *mut *mut *mut EnoRootHandle,
    ) -> usize;
    pub fn eno_js_root_array_free(ptr: *mut *mut EnoRootHandle, count: usize);

    pub fn eno_js_root_create(val: EnoJsValue) -> *mut EnoRootHandle;
    pub fn eno_js_root_value(root: *mut EnoRootHandle) -> EnoJsValue;
    pub fn eno_js_root_destroy(root: *mut EnoRootHandle);

    pub fn eno_js_weak_create(val: EnoJsValue) -> *mut EnoWeakHandle;
    pub fn eno_js_weak_get(weak: *mut EnoWeakHandle, out_val: *mut EnoJsValue) -> bool;
    pub fn eno_js_weak_destroy(weak: *mut EnoWeakHandle);

    pub fn eno_js_drain_finalizers(vm: *mut EnoVm);
    pub fn eno_js_external_create(
        vm: *mut EnoVm,
        slot_id: u64,
        out_fin: *mut *mut EnoFinalizerHandle,
    ) -> EnoResult;
    pub fn eno_js_external_get_slot(vm: *mut EnoVm, val: EnoJsValue, out_slot_id: *mut u64)
        -> bool;
    pub fn eno_js_object_set_private_slot(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        slot_kind: u8,
        val: u64,
    ) -> EnoResult;
    pub fn eno_js_object_get_private_slot(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        slot_kind: u8,
        out_val: *mut u64,
    ) -> bool;
    pub fn eno_js_object_clear_private_slot(vm: *mut EnoVm, obj: EnoJsValue, slot_kind: u8)
        -> bool;
    pub fn eno_js_object_attach_finalizer(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        finalizer_id: u64,
        out_fin: *mut *mut EnoFinalizerHandle,
    ) -> EnoResult;
    pub fn eno_js_finalizer_disarm(fin: *mut EnoFinalizerHandle);
    pub fn eno_js_finalizer_handle_destroy(fin: *mut EnoFinalizerHandle);

    pub fn eno_js_buffer_info(
        v: EnoJsValue,
        out_ptr: *mut *mut u8,
        out_byte_len: *mut usize,
        out_ta_kind: *mut i32,
        out_ab: *mut EnoJsValue,
        out_byte_offset: *mut usize,
    ) -> i32;
    pub fn eno_js_arraybuffer_create(
        vm: *mut EnoVm,
        byte_length: usize,
        out_ptr: *mut *mut u8,
    ) -> EnoResult;
    pub fn eno_js_arraybuffer_detach(vm: *mut EnoVm, ab: EnoJsValue) -> EnoResult;
    pub fn eno_js_arraybuffer_is_detached(ab: EnoJsValue) -> bool;
    pub fn eno_js_typedarray_create(
        vm: *mut EnoVm,
        ta_kind: i32,
        length: usize,
        ab: EnoJsValue,
        byte_offset: usize,
    ) -> EnoResult;
    pub fn eno_js_is_dataview(v: EnoJsValue) -> bool;
    pub fn eno_js_dataview_create(
        vm: *mut EnoVm,
        byte_length: usize,
        ab: EnoJsValue,
        byte_offset: usize,
    ) -> EnoResult;

    pub fn eno_js_date_create(vm: *mut EnoVm, time_ms: f64) -> EnoResult;
    pub fn eno_js_is_date(v: EnoJsValue) -> bool;
    pub fn eno_js_date_value(v: EnoJsValue, out_time: *mut f64) -> bool;

    pub fn eno_js_bigint_from_words(
        vm: *mut EnoVm,
        is_negative: bool,
        word_count: usize,
        words: *const u64,
    ) -> EnoResult;
    pub fn eno_js_bigint_to_words(
        v: EnoJsValue,
        out_is_negative: *mut bool,
        inout_word_count: *mut usize,
        out_words: *mut u64,
    ) -> bool;

    pub fn eno_js_strict_equals(lhs: EnoJsValue, rhs: EnoJsValue) -> bool;
    pub fn eno_js_get_new_target(vm: *mut EnoVm) -> EnoJsValue;

    pub fn eno_js_object_get_val(vm: *mut EnoVm, obj: EnoJsValue, key: EnoJsValue) -> EnoResult;
    pub fn eno_js_object_set_val(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: EnoJsValue,
        val: EnoJsValue,
    ) -> EnoResult;
    pub fn eno_js_object_has_val(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: EnoJsValue,
        out: *mut bool,
    ) -> EnoResult;
    pub fn eno_js_object_has_own_val(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: EnoJsValue,
        out: *mut bool,
    ) -> EnoResult;
    pub fn eno_js_object_delete_val(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: EnoJsValue,
        out: *mut bool,
    ) -> EnoResult;
    pub fn eno_js_object_define_prop_val(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        key: EnoJsValue,
        has_value: bool,
        value: EnoJsValue,
        has_getter: bool,
        getter: EnoJsValue,
        has_setter: bool,
        setter: EnoJsValue,
        writable: bool,
        enumerable: bool,
        configurable: bool,
    ) -> EnoResult;
    pub fn eno_js_object_set_integrity(vm: *mut EnoVm, obj: EnoJsValue, sealed: bool) -> EnoResult;
    pub fn eno_js_object_get_all_property_names(
        vm: *mut EnoVm,
        obj: EnoJsValue,
        own_only: bool,
        filter: u32,
        numbers_to_strings: bool,
    ) -> EnoResult;

    pub fn eno_js_vm_get_gc_heap(vm: *mut EnoVm) -> *mut c_void;
    pub fn eno_js_gc_visitor_visit_val(visitor: *mut c_void, val: EnoJsValue);
    pub fn eno_js_wasm_owner_create(vm: *mut EnoVm, wasm_cell: *mut c_void) -> EnoResult;
    pub fn eno_js_wasm_box_value(vm: *mut EnoVm, val: EnoJsValue) -> u64;
    pub fn eno_js_wasm_unbox_value(host_ref: u64) -> EnoJsValue;
    pub fn eno_js_arraybuffer_from_external_storage(
        vm: *mut EnoVm,
        owner_cell: EnoJsValue,
        handle_bits: u64,
        fixed_byte_len: usize,
    ) -> EnoResult;
}
