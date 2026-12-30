#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct EnoVm EnoVm;
typedef struct EnoRootHandle EnoRootHandle;
typedef struct EnoPromiseCapHandle EnoPromiseCapHandle;
typedef struct EnoModuleHandle EnoModuleHandle;
typedef struct EnoWeakHandle EnoWeakHandle;
typedef struct EnoFinalizerHandle EnoFinalizerHandle;

/// NaN-boxed 64-bit LibJS value (matches JS::Value::encoded()).
typedef uint64_t EnoJsValue;

typedef struct EnoResult {
    bool ok;
    EnoJsValue value;
} EnoResult;

typedef struct EnoString {
    char* ptr;
    size_t len;
} EnoString;

typedef struct EnoBytes {
    uint8_t* ptr;
    size_t len;
} EnoBytes;

typedef enum EnoValueKind {
    ENO_VAL_UNDEFINED = 0,
    ENO_VAL_NULL = 1,
    ENO_VAL_BOOLEAN = 2,
    ENO_VAL_INT32 = 3,
    ENO_VAL_DOUBLE = 4,
    ENO_VAL_STRING = 5,
    ENO_VAL_SYMBOL = 6,
    ENO_VAL_BIGINT = 7,
    ENO_VAL_ARRAY = 8,
    ENO_VAL_FUNCTION = 9,
    ENO_VAL_PROMISE = 10,
    ENO_VAL_ERROR = 11,
    ENO_VAL_ARRAY_BUFFER = 12,
    ENO_VAL_TYPED_ARRAY = 13,
    ENO_VAL_OBJECT = 14,
} EnoValueKind;

typedef enum EnoErrorKind {
    ENO_ERR_ERROR = 0,
    ENO_ERR_TYPE = 1,
    ENO_ERR_RANGE = 2,
    ENO_ERR_SYNTAX = 3,
    ENO_ERR_REFERENCE = 4,
} EnoErrorKind;

typedef EnoResult (*EnoHostFnCallback)(
    void* host_ctx,
    uint64_t fn_id,
    EnoJsValue this_val,
    EnoJsValue const* args,
    size_t arg_count);

typedef void (*EnoDropFnCallback)(void* host_ctx, uint64_t fn_id);

typedef EnoResult (*EnoResolveModuleCallback)(
    void* host_ctx,
    EnoVm* vm,
    char const* referrer_ptr,
    size_t referrer_len,
    char const* specifier_ptr,
    size_t specifier_len,
    char const* attr_type_ptr,
    size_t attr_type_len,
    EnoModuleHandle** out_module);

typedef bool (*EnoGoalCheckFn)(void* goal_ctx);

typedef void (*EnoSpinEventLoopCallback)(
    void* host_ctx,
    EnoVm* vm,
    EnoGoalCheckFn goal_met,
    void* goal_ctx);

typedef EnoResult (*EnoPopulateImportMetaCallback)(
    void* host_ctx,
    EnoVm* vm,
    EnoJsValue meta_bag,
    char const* filename_ptr,
    size_t filename_len);

typedef void (*EnoFinalizeCallback)(void* host_ctx, uint64_t finalizer_id);

typedef struct EnoHostCallbacks {
    void* host_ctx;
    EnoHostFnCallback call_fn;
    EnoDropFnCallback drop_fn;
    EnoResolveModuleCallback resolve_module_fn;
    EnoSpinEventLoopCallback spin_event_loop_fn;
    EnoPopulateImportMetaCallback populate_import_meta_fn;
    EnoFinalizeCallback finalize_fn;
} EnoHostCallbacks;

// VM & Realm lifecycle
EnoVm* eno_js_vm_create(EnoHostCallbacks callbacks);
void eno_js_vm_destroy(EnoVm* vm);
EnoJsValue eno_js_global_object(EnoVm* vm);
void eno_js_collect_garbage(EnoVm* vm);

// Value constructors & primitives
EnoJsValue eno_js_undefined(void);
EnoJsValue eno_js_null(void);
EnoJsValue eno_js_bool(bool v);
EnoJsValue eno_js_int32(int32_t v);
EnoJsValue eno_js_number(double v);
EnoJsValue eno_js_string(EnoVm* vm, char const* utf8, size_t len);
EnoJsValue eno_js_bigint_from_i64(EnoVm* vm, int64_t v);
EnoJsValue eno_js_bigint_from_u64(EnoVm* vm, uint64_t v);

// Value inspection & conversions
EnoValueKind eno_js_value_kind(EnoJsValue v);
uint64_t eno_js_value_raw_bits(EnoJsValue v);
bool eno_js_to_bool(EnoJsValue v);
int32_t eno_js_as_int32(EnoJsValue v);
double eno_js_as_double(EnoJsValue v);
typedef void (*EnoUtf8VisitFn)(void* ctx, uint8_t const* ptr, size_t len);
typedef bool (*EnoOwnPropVisitFn)(void* ctx, uint8_t const* key_ptr, size_t key_len, EnoJsValue val);

EnoResult eno_js_to_number(EnoVm* vm, EnoJsValue v, double* out);
EnoResult eno_js_to_utf8(EnoVm* vm, EnoJsValue v, EnoString* out);
EnoResult eno_js_to_utf8_cb(EnoVm* vm, EnoJsValue v, void* ctx, EnoUtf8VisitFn visit_fn);
bool eno_js_string_to_utf8(EnoJsValue v, EnoString* out);
bool eno_js_value_describe(EnoJsValue v, EnoString* out);
void eno_js_string_free(char* ptr, size_t len);

// Buffers & TypedArrays
EnoResult eno_js_uint8_array_from_bytes(EnoVm* vm, uint8_t const* data, size_t len);
EnoResult eno_js_array_buffer_from_bytes(EnoVm* vm, uint8_t const* data, size_t len);
bool eno_js_extract_bytes(EnoJsValue v, EnoBytes* out);
bool eno_js_write_bytes(EnoJsValue v, size_t offset, uint8_t const* src, size_t len);
void eno_js_bytes_free(uint8_t* ptr, size_t len);

// Objects & Arrays
EnoResult eno_js_object_create(EnoVm* vm);
EnoResult eno_js_object_create_with_proto(EnoVm* vm, EnoJsValue proto);
EnoResult eno_js_array_create(EnoVm* vm, EnoJsValue const* items, size_t len);
size_t eno_js_array_length(EnoVm* vm, EnoJsValue arr, bool* ok);
EnoResult eno_js_object_get(EnoVm* vm, EnoJsValue obj, char const* key, size_t len);
EnoResult eno_js_object_get_index(EnoVm* vm, EnoJsValue obj, uint32_t idx);
EnoResult eno_js_object_set(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val);
EnoResult eno_js_object_set_direct(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val);
EnoResult eno_js_object_set_index(EnoVm* vm, EnoJsValue obj, uint32_t idx, EnoJsValue val);
EnoResult eno_js_object_define_readonly(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val, bool enumerable);
EnoResult eno_js_object_has_own(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, bool* out);
EnoResult eno_js_object_keys(EnoVm* vm, EnoJsValue obj);
EnoResult eno_js_object_for_each_own_prop(EnoVm* vm, EnoJsValue obj, void* ctx, EnoOwnPropVisitFn visit_fn);
EnoResult eno_js_object_own_keys(EnoVm* vm, EnoJsValue obj);
EnoResult eno_js_object_set_prototype(EnoVm* vm, EnoJsValue obj, EnoJsValue proto);
EnoResult eno_js_object_get_prototype(EnoVm* vm, EnoJsValue obj);
EnoResult eno_js_instance_of(EnoVm* vm, EnoJsValue val, EnoJsValue ctor, bool* out);

// Functions & calls
EnoResult eno_js_function_create(
    EnoVm* vm,
    char const* name,
    size_t name_len,
    int32_t length,
    uint64_t fn_id,
    bool is_constructor);
EnoResult eno_js_call(
    EnoVm* vm,
    EnoJsValue fn,
    EnoJsValue this_val,
    EnoJsValue const* args,
    size_t arg_count);
EnoResult eno_js_construct(
    EnoVm* vm,
    EnoJsValue ctor,
    EnoJsValue const* args,
    size_t arg_count);

// Errors & JSON
EnoJsValue eno_js_error_create(
    EnoVm* vm,
    uint8_t kind,
    char const* msg,
    size_t msg_len,
    char const* code,
    size_t code_len);
bool eno_js_error_format(EnoVm* vm, EnoJsValue err, EnoString* out);
EnoResult eno_js_json_parse(EnoVm* vm, char const* json, size_t len);
EnoResult eno_js_json_stringify(EnoVm* vm, EnoJsValue val, EnoJsValue replacer, EnoJsValue space);

// Promises
EnoResult eno_js_promise_create(EnoVm* vm, EnoPromiseCapHandle** out_cap, EnoJsValue* out_promise);
EnoResult eno_js_promise_resolve(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue val);
EnoResult eno_js_promise_reject(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue err);
void eno_js_promise_cap_destroy(EnoPromiseCapHandle* cap);
int32_t eno_js_promise_state(EnoJsValue promise, EnoJsValue* out_result);
void eno_js_promise_mark_handled(EnoJsValue promise);

// Scripts, modules & microtasks
EnoResult eno_js_eval_script(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len);
EnoResult eno_js_check_script(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len);
EnoResult eno_js_check_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len);
EnoResult eno_js_parse_source_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len,
    EnoModuleHandle** out_module);
EnoResult eno_js_parse_json_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len,
    EnoModuleHandle** out_module);
EnoResult eno_js_parse_builtin_esm_module(
    EnoVm* vm,
    char const* specifier,
    size_t specifier_len,
    EnoJsValue exports_obj,
    char const* code,
    size_t code_len,
    EnoModuleHandle** out_module);
EnoResult eno_js_module_run(EnoVm* vm, EnoModuleHandle* module);
EnoResult eno_js_module_get_export(EnoVm* vm, EnoModuleHandle* module, char const* name, size_t name_len);
EnoResult eno_js_module_namespace(
    EnoVm* vm,
    EnoModuleHandle* module,
    char const* const* keys,
    size_t const* key_lens,
    size_t key_count);
void eno_js_module_destroy(EnoModuleHandle* module);
bool eno_js_get_cached_module(EnoVm* vm, char const* key, size_t key_len, EnoModuleHandle** out_module);

void eno_js_drain_microtasks(EnoVm* vm);
bool eno_js_has_pending_microtasks(EnoVm* vm);
uint64_t eno_js_get_async_context_id(EnoVm* vm);
void eno_js_set_async_context_id(EnoVm* vm, uint64_t id);
size_t eno_js_take_unhandled_rejections(EnoVm* vm, EnoRootHandle*** out_promises);
void eno_js_root_array_free(EnoRootHandle** ptr, size_t count);

// GC Roots, Weak refs, External slots, Finalizers & N-API helpers
EnoRootHandle* eno_js_root_create(EnoJsValue val);
EnoJsValue eno_js_root_value(EnoRootHandle* root);
void eno_js_root_destroy(EnoRootHandle* root);

EnoWeakHandle* eno_js_weak_create(EnoJsValue val);
bool eno_js_weak_get(EnoWeakHandle* weak, EnoJsValue* out_val);
void eno_js_weak_destroy(EnoWeakHandle* weak);

void eno_js_drain_finalizers(EnoVm* vm);
EnoResult eno_js_external_create(EnoVm* vm, uint64_t slot_id, EnoFinalizerHandle** out_fin);
bool eno_js_external_get_slot(EnoVm* vm, EnoJsValue val, uint64_t* out_slot_id);
EnoResult eno_js_object_set_private_slot(EnoVm* vm, EnoJsValue obj, uint8_t slot_kind, uint64_t val);
bool eno_js_object_get_private_slot(EnoVm* vm, EnoJsValue obj, uint8_t slot_kind, uint64_t* out_val);
bool eno_js_object_clear_private_slot(EnoVm* vm, EnoJsValue obj, uint8_t slot_kind);
EnoResult eno_js_object_attach_finalizer(
    EnoVm* vm,
    EnoJsValue obj,
    uint64_t finalizer_id,
    EnoFinalizerHandle** out_fin);
void eno_js_finalizer_disarm(EnoFinalizerHandle* fin);
void eno_js_finalizer_handle_destroy(EnoFinalizerHandle* fin);

int32_t eno_js_buffer_info(
    EnoJsValue v,
    uint8_t** out_ptr,
    size_t* out_byte_len,
    int32_t* out_ta_kind,
    EnoJsValue* out_ab,
    size_t* out_byte_offset);
EnoResult eno_js_arraybuffer_create(EnoVm* vm, size_t byte_length, uint8_t** out_ptr);
EnoResult eno_js_arraybuffer_detach(EnoVm* vm, EnoJsValue ab);
bool eno_js_arraybuffer_is_detached(EnoJsValue ab);
EnoResult eno_js_typedarray_create(
    EnoVm* vm,
    int32_t ta_kind,
    size_t length,
    EnoJsValue ab,
    size_t byte_offset);
bool eno_js_is_dataview(EnoJsValue v);
EnoResult eno_js_dataview_create(EnoVm* vm, size_t byte_length, EnoJsValue ab, size_t byte_offset);

EnoResult eno_js_date_create(EnoVm* vm, double time_ms);
bool eno_js_is_date(EnoJsValue v);
bool eno_js_date_value(EnoJsValue v, double* out_time);

EnoResult eno_js_bigint_from_words(
    EnoVm* vm,
    bool is_negative,
    size_t word_count,
    uint64_t const* words);
bool eno_js_bigint_to_words(
    EnoJsValue v,
    bool* out_is_negative,
    size_t* inout_word_count,
    uint64_t* out_words);

bool eno_js_strict_equals(EnoJsValue lhs, EnoJsValue rhs);
EnoJsValue eno_js_get_new_target(EnoVm* vm);

EnoResult eno_js_object_get_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key);
EnoResult eno_js_object_set_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key, EnoJsValue val);
EnoResult eno_js_object_has_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key, bool* out);
EnoResult eno_js_object_has_own_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key, bool* out);
EnoResult eno_js_object_delete_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key, bool* out);
EnoResult eno_js_object_define_prop_val(
    EnoVm* vm,
    EnoJsValue obj,
    EnoJsValue key,
    bool has_value,
    EnoJsValue value,
    bool has_getter,
    EnoJsValue getter,
    bool has_setter,
    EnoJsValue setter,
    bool writable,
    bool enumerable,
    bool configurable);
EnoResult eno_js_object_set_integrity(EnoVm* vm, EnoJsValue obj, bool sealed);
EnoResult eno_js_object_get_all_property_names(
    EnoVm* vm,
    EnoJsValue obj,
    bool own_only,
    uint32_t filter,
    bool numbers_to_strings);

void* eno_js_vm_get_gc_heap(EnoVm* vm);
void eno_js_gc_visitor_visit_val(void* visitor, EnoJsValue val);
EnoResult eno_js_wasm_owner_create(EnoVm* vm, void* wasm_cell);
uint64_t eno_js_wasm_box_value(EnoVm* vm, EnoJsValue val);
EnoJsValue eno_js_wasm_unbox_value(uint64_t host_ref);
EnoResult eno_js_arraybuffer_from_external_storage(
    EnoVm* vm,
    EnoJsValue owner_cell,
    uint64_t handle_bits,
    size_t fixed_byte_len);

#ifdef __cplusplus
}
#endif
