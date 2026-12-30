#include "eno_js_bridge.h"

#include <AK/BitCast.h>
#include <AK/ByteBuffer.h>
#include <AK/ByteString.h>
#include <AK/HashMap.h>
#include <AK/NonnullOwnPtr.h>
#include <AK/NonnullRefPtr.h>
#include <AK/Optional.h>
#include <AK/RefCounted.h>
#include <AK/Span.h>
#include <AK/String.h>
#include <AK/StringView.h>
#include <AK/Utf16FlyString.h>
#include <AK/Utf16String.h>
#include <AK/Utf16View.h>
#include <AK/Vector.h>
#include <LibGC/CAPI.h>
#include <LibGC/CellAllocator.h>
#include <LibGC/Function.h>
#include <LibGC/Heap.h>
#include <LibGC/Root.h>
#include <LibGC/Weak.h>
#include <LibGC/WeakInlines.h>
#include <LibJS/CyclicModule.h>
#include <LibJS/EmbeddingABIConversions.h>
#include <LibJS/Heap/EngineCell.h>
#include <LibJS/HostObjectABI.h>
#include <LibJS/Module.h>
#include <LibJS/ParserError.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/ArrayBuffer.h>
#include <LibJS/Runtime/Completion.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/ExecutionContext.h>
#include <LibJS/Runtime/FunctionObject.h>
#include <LibJS/Runtime/GlobalObject.h>
#include <LibJS/Runtime/JobCallback.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/PromiseJob.h>
#include <LibJS/Runtime/PropertyAttributes.h>
#include <LibJS/Runtime/PropertyKey.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/TypedArray.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Runtime/Value.h>
#include <LibJS/Script.h>
#include <LibJS/ScriptAndModuleABIConversions.h>

#include <cstdlib>
#include <cstring>

extern "C" {
void eno_shim_register_vm(
    void* vm_ptr,
    void* owner_ctx,
    void (*import_meta_fn)(
        void* owner_ctx,
        void* module_ptr,
        void* sink_ctx,
        void (*append)(void* sink_ctx, uint8_t const* key_ptr, size_t key_len, uint64_t val_bits)),
    bool (*resolve_mod_fn)(
        void* owner_ctx,
        uint8_t referrer_kind,
        void* referrer_ptr,
        uint8_t const* spec_ptr,
        size_t spec_len,
        uint8_t const* attr_ptr,
        size_t attr_len,
        void** out_module_ptr,
        uint64_t* out_err_val_bits));
void eno_shim_unregister_vm(void* vm_ptr);
bool eno_shim_execution_context_stack_is_empty(void* vm_ptr);
bool eno_shim_parse_source_text_module(
    void* vm_ptr,
    void* realm_ptr,
    uint8_t const* code_ptr,
    size_t code_len,
    uint8_t const* fname_ptr,
    size_t fname_len,
    uint8_t const* display_ptr,
    size_t display_len,
    void** out_module,
    uint8_t** out_err_ptr,
    size_t* out_err_len);
bool eno_shim_parse_json_module(
    void* vm_ptr,
    void* realm_ptr,
    uint8_t const* code_ptr,
    size_t code_len,
    uint8_t const* fname_ptr,
    size_t fname_len,
    void** out_module,
    uint64_t* out_err_bits);
void eno_shim_json_parse(
    void* vm_ptr,
    uint8_t const* json_ptr,
    size_t json_len,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_json_stringify(
    void* vm_ptr,
    uint64_t val_bits,
    uint64_t replacer_bits,
    uint64_t space_bits,
    bool* out_is_err,
    uint64_t* out_err_bits,
    bool* out_has_str,
    uint8_t** out_str_ptr,
    size_t* out_str_len);
void eno_shim_free_utf8(uint8_t* ptr, size_t len);
void eno_shim_promise_create(
    void* vm_ptr,
    void* realm_ptr,
    void** out_cap_ptr,
    uint64_t* out_promise_bits,
    bool* out_is_err,
    uint64_t* out_err_bits);
void eno_shim_promise_cap_resolve(
    void* vm_ptr,
    void* cap_ptr,
    uint64_t val_bits,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_promise_cap_reject(
    void* vm_ptr,
    void* cap_ptr,
    uint64_t err_bits,
    bool* out_is_err,
    uint64_t* out_bits);
int32_t eno_shim_promise_state(uint64_t promise_bits, uint64_t* out_result_bits);
bool eno_shim_promise_is_handled(void* promise_ptr);
void eno_shim_promise_set_is_handled(void* promise_obj_ptr);
void eno_shim_drain_promise_jobs(void* vm_ptr);
void eno_shim_call_job_callback(
    void* vm_ptr,
    void* job_cb_ptr,
    uint64_t this_bits,
    uint64_t const* args_ptr,
    size_t arg_count,
    void** out_custom_data,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_module_load_link_eval(void* vm_ptr, void* module_ptr, uint64_t* out_load_promise_bits);
void eno_shim_module_link_and_eval(void* vm_ptr, void* module_ptr, bool* out_is_err, uint64_t* out_bits);
void eno_shim_module_get_export(
    void* vm_ptr,
    void* module_ptr,
    uint8_t const* name_ptr,
    size_t name_len,
    bool* out_is_err,
    uint64_t* out_val_bits);
uint64_t eno_shim_create_symbol(void* vm_ptr, void* realm_ptr, uint8_t const* name_ptr, size_t name_len);
uint64_t eno_shim_create_string(void* vm_ptr, uint8_t const* utf8_ptr, size_t utf8_len);
bool eno_shim_string_to_utf8(uint64_t val_bits, uint8_t** out_ptr, size_t* out_len);
void eno_shim_to_utf8(
    void* vm_ptr,
    uint64_t val_bits,
    bool* out_is_err,
    uint64_t* out_err_bits,
    uint8_t** out_ptr,
    size_t* out_len);
void eno_shim_to_utf8_cb(
    void* vm_ptr,
    uint64_t val_bits,
    void* ctx,
    void (*visit_fn)(void* ctx, uint8_t const* ptr, size_t len),
    bool* out_is_err,
    uint64_t* out_err_bits);
void eno_shim_object_for_each_own_prop(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    uint64_t const* priv_syms_ptr,
    size_t priv_syms_len,
    void* ctx,
    bool (*visit_fn)(void* ctx, uint8_t const* key_ptr, size_t key_len, uint64_t val_bits),
    bool* out_is_err,
    uint64_t* out_err_bits);
void eno_shim_value_describe(uint64_t val_bits, uint8_t** out_ptr, size_t* out_len);
int32_t eno_shim_value_kind(uint64_t val_bits);
bool eno_shim_to_bool(uint64_t val_bits);
void eno_shim_to_number(void* vm_ptr, uint64_t val_bits, double* out_double, bool* out_is_err, uint64_t* out_bits);
bool eno_shim_strict_equals(uint64_t lhs_bits, uint64_t rhs_bits);
uint64_t eno_shim_bigint_from_i64(void* vm_ptr, int64_t v);
uint64_t eno_shim_bigint_from_u64(void* vm_ptr, uint64_t v);
uint64_t eno_shim_bigint_from_words(void* vm_ptr, bool is_negative, size_t word_count, uint64_t const* words_ptr);
bool eno_shim_bigint_to_words(uint64_t val_bits, bool* out_is_negative, size_t* inout_word_count, uint64_t* out_words);
uint64_t eno_shim_error_create(
    void* vm_ptr,
    void* realm_ptr,
    uint8_t kind,
    uint8_t const* msg_ptr,
    size_t msg_len,
    uint8_t const* code_ptr,
    size_t code_len);
bool eno_shim_error_format(void* vm_ptr, uint64_t err_bits, uint8_t** out_ptr, size_t* out_len);
uint64_t eno_shim_object_proto_bits(void* vm_ptr, void* realm_ptr);
uint64_t eno_shim_array_create(void* vm_ptr, void* realm_ptr, uint64_t const* items_ptr, size_t len);
size_t eno_shim_array_length(void* vm_ptr, uint64_t val_bits, bool* out_ok);
uint64_t eno_shim_host_function_create(
    void* vm_ptr,
    void* realm_ptr,
    JSHostClass const* host_class_ptr,
    uint8_t const* name_ptr,
    size_t name_len,
    int32_t length,
    bool with_own_props,
    void* cell_ptr);
bool eno_shim_host_function_info(uint64_t val_bits, JSHostClass const** out_host_class, void** out_host_data);
void eno_shim_call(
    void* vm_ptr,
    uint64_t fn_bits,
    uint64_t this_bits,
    uint64_t const* args_ptr,
    size_t arg_count,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_construct(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t ctor_bits,
    uint64_t const* args_ptr,
    size_t arg_count,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_instance_of(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t lhs_bits,
    uint64_t rhs_bits,
    bool* out_matched,
    bool* out_is_err,
    uint64_t* out_err_bits);
void eno_shim_object_keys(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    uint64_t const* priv_syms_ptr,
    size_t priv_syms_len,
    bool own_only_all,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_get_all_property_names(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    uint64_t const* priv_syms_ptr,
    size_t priv_syms_len,
    bool own_only,
    uint32_t filter,
    bool numbers_to_strings,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_set_prototype(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    uint64_t proto_bits,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_get_prototype(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_op_val(
    void* vm_ptr,
    void* realm_ptr,
    uint8_t op,
    uint64_t obj_bits,
    uint64_t key_bits,
    uint64_t val_bits,
    bool* out_bool,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_define_prop_val(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    uint64_t key_bits,
    bool has_value,
    uint64_t value_bits,
    bool has_getter,
    uint64_t getter_bits,
    bool has_setter,
    uint64_t setter_bits,
    bool writable,
    bool enumerable,
    bool configurable,
    bool* out_is_err,
    uint64_t* out_bits);
void eno_shim_object_set_integrity(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t obj_bits,
    bool sealed,
    bool* out_is_err,
    uint64_t* out_bits);
int32_t eno_shim_buffer_info(
    uint64_t val_bits,
    uint8_t** out_ptr,
    size_t* out_byte_len,
    int32_t* out_ta_kind,
    uint64_t* out_ab_bits,
    size_t* out_byte_offset);
void eno_shim_arraybuffer_create(
    void* vm_ptr,
    void* realm_ptr,
    size_t byte_length,
    uint8_t const* data_ptr,
    size_t data_len,
    uint8_t** out_ptr,
    bool* out_is_err,
    uint64_t* out_bits);
uint64_t eno_shim_arraybuffer_from_external(
    void* vm_ptr,
    void* realm_ptr,
    void* owner_cell_ptr,
    uint32_t handle_index,
    uint32_t handle_generation,
    size_t fixed_byte_len);
uint64_t eno_shim_uint8_array_from_bytes(
    void* vm_ptr,
    void* realm_ptr,
    uint8_t const* data_ptr,
    size_t len);
void eno_shim_arraybuffer_detach(
    void* vm_ptr,
    void* realm_ptr,
    uint64_t ab_bits,
    bool* out_is_err,
    uint64_t* out_bits);
bool eno_shim_arraybuffer_is_detached(uint64_t ab_bits);
void eno_shim_typedarray_create(
    void* vm_ptr,
    void* realm_ptr,
    int32_t ta_kind,
    size_t length,
    uint64_t ab_bits,
    size_t byte_offset,
    bool* out_is_err,
    uint64_t* out_bits);
bool eno_shim_is_dataview(uint64_t val_bits);
void eno_shim_dataview_create(
    void* vm_ptr,
    void* realm_ptr,
    size_t byte_length,
    uint64_t ab_bits,
    size_t byte_offset,
    bool* out_is_err,
    uint64_t* out_bits);
uint64_t eno_shim_date_create(void* vm_ptr, void* realm_ptr, double time_ms);
bool eno_shim_is_date(uint64_t val_bits);
bool eno_shim_date_value(uint64_t val_bits, double* out_time);
}

struct EnoRootHandle {
    bool is_cell { false };
    GC::Root<JS::Cell> cell;
    EnoJsValue raw { 0 };
};

struct EnoPromiseCapHandle {
    GC::Root<JS::EngineCell> capability;
};

struct EnoModuleHandle {
    GC::Root<JS::Module> module;
};

namespace {

struct EnoLivenessFlag : public AK::RefCounted<EnoLivenessFlag> {
    bool alive { true };
};

struct EnoFinalizerFlag : public AK::RefCounted<EnoFinalizerFlag> {
    bool disarmed { false };
};

} // namespace

struct EnoWeakHandle {
    bool is_cell { false };
    GC::Weak<GC::Cell> cell;
    EnoJsValue value_raw { 0 };
};

struct EnoFinalizerHandle {
    AK::NonnullRefPtr<EnoFinalizerFlag> flag;
};

namespace {

inline JS::Value decode_val(EnoJsValue raw)
{
    return bit_cast<JS::Value>(raw);
}

inline EnoJsValue encode_val(JS::Value val)
{
    return val.encoded();
}

inline EnoResult ok_res(JS::Value val)
{
    return EnoResult { true, encode_val(val) };
}

inline EnoResult err_res(JS::Value err)
{
    return EnoResult { false, encode_val(err) };
}

inline EnoResult from_throw_completion(JS::ThrowCompletionOr<JS::Value> result)
{
    if (result.is_error())
        return err_res(result.release_error().value());
    return ok_res(result.release_value());
}

inline AK::Utf16String utf16_from_raw(char const* ptr, size_t len)
{
    if (!ptr || len == 0)
        return {};
    return AK::Utf16String::from_utf8_with_replacement_character(AK::StringView { ptr, len });
}

inline JS::PropertyKey key_from_raw(char const* ptr, size_t len)
{
    return JS::PropertyKey { AK::Utf16FlyString::from_utf8(AK::StringView { ptr ? ptr : "", len }) };
}

[[maybe_unused]] inline void write_eno_string(AK::ByteString const& bytes, EnoString* out)
{
    if (!out)
        return;
    if (bytes.is_empty()) {
        out->ptr = nullptr;
        out->len = 0;
        return;
    }
    char* buf = static_cast<char*>(std::malloc(bytes.length()));
    if (buf) {
        std::memcpy(buf, bytes.characters(), bytes.length());
        out->ptr = buf;
        out->len = bytes.length();
    } else {
        out->ptr = nullptr;
        out->len = 0;
    }
}

inline void write_shim_utf8(uint8_t* ptr, size_t len, EnoString* out)
{
    if (out) {
        if (!ptr || len == 0) {
            out->ptr = nullptr;
            out->len = 0;
        } else {
            char* buf = static_cast<char*>(std::malloc(len));
            if (buf) {
                std::memcpy(buf, ptr, len);
                out->ptr = buf;
                out->len = len;
            } else {
                out->ptr = nullptr;
                out->len = 0;
            }
        }
    }
    if (ptr)
        eno_shim_free_utf8(ptr, len);
}

inline EnoJsValue make_err_val(EnoVm* vm, uint8_t kind, char const* msg, size_t msg_len);

class EnoStateCell final : public GC::Cell {
    GC_CELL(EnoStateCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoStateCell);

public:
    virtual ~EnoStateCell() override = default;

    virtual void visit_edges(Visitor& visitor) override
    {
        Base::visit_edges(visitor);
        for (auto& promise : unhandled_rejections)
            visitor.visit(promise);
        for (auto& entry : builtin_exports)
            visitor.visit(entry.value);
        for (auto& entry : modules)
            visitor.visit(entry.value);
        for (auto& sym : private_syms) {
            if (sym.is_cell())
                visitor.visit(&sym.as_cell());
        }
    }

    AK::Vector<GC::Ptr<JS::Promise>> unhandled_rejections;
    AK::HashMap<FlatPtr, AK::ByteString> module_filenames;
    AK::HashMap<FlatPtr, AK::ByteString> script_filenames;
    AK::HashMap<FlatPtr, AK::ByteString> builtin_module_specifiers;
    AK::HashMap<AK::ByteString, GC::Ptr<JS::Object>> builtin_exports;
    AK::HashMap<AK::ByteString, GC::Ptr<JS::Module>> modules;
    JS::Value private_syms[5] {
        JS::js_undefined(),
        JS::js_undefined(),
        JS::js_undefined(),
        JS::js_undefined(),
        JS::js_undefined(),
    };
};

GC_DEFINE_ALLOCATOR(EnoStateCell);

class EnoCallbackCell final : public GC::Cell {
    GC_CELL(EnoCallbackCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoCallbackCell);

public:
    EnoCallbackCell(EnoVm* owner, AK::NonnullRefPtr<EnoLivenessFlag> liveness, uint64_t fn_id)
        : m_owner(owner)
        , m_liveness(move(liveness))
        , m_fn_id(fn_id)
    {
    }

    virtual ~EnoCallbackCell() override;

    EnoVm* owner() const { return m_owner; }
    uint64_t fn_id() const { return m_fn_id; }

private:
    EnoVm* m_owner { nullptr };
    AK::NonnullRefPtr<EnoLivenessFlag> m_liveness;
    uint64_t m_fn_id { 0 };
};

GC_DEFINE_ALLOCATOR(EnoCallbackCell);

class EnoAsyncCtxCell final : public GC::Cell {
    GC_CELL(EnoAsyncCtxCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoAsyncCtxCell);

public:
    explicit EnoAsyncCtxCell(uint64_t ctx_id)
        : m_ctx_id(ctx_id)
    {
    }

    uint64_t ctx_id() const { return m_ctx_id; }

private:
    uint64_t m_ctx_id { 0 };
};

GC_DEFINE_ALLOCATOR(EnoAsyncCtxCell);

class EnoFinalizerCell final : public GC::Cell {
    GC_CELL(EnoFinalizerCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoFinalizerCell);

public:
    EnoFinalizerCell(
        EnoVm* owner,
        AK::NonnullRefPtr<EnoLivenessFlag> liveness,
        AK::NonnullRefPtr<EnoFinalizerFlag> flag,
        uint64_t finalizer_id)
        : m_owner(owner)
        , m_liveness(move(liveness))
        , m_flag(move(flag))
        , m_finalizer_id(finalizer_id)
    {
    }

    virtual ~EnoFinalizerCell() override;

private:
    EnoVm* m_owner { nullptr };
    AK::NonnullRefPtr<EnoLivenessFlag> m_liveness;
    AK::NonnullRefPtr<EnoFinalizerFlag> m_flag;
    uint64_t m_finalizer_id { 0 };
};

GC_DEFINE_ALLOCATOR(EnoFinalizerCell);

} // namespace

struct EnoVm {
    AK::NonnullRefPtr<JS::VM> vm;
    AK::NonnullOwnPtr<JS::ExecutionContext> root_execution_context;
    GC::Root<JS::Realm> realm;
    GC::Root<EnoStateCell> state;
    AK::NonnullRefPtr<EnoLivenessFlag> liveness;
    EnoHostCallbacks callbacks;
    bool draining_microtasks { false };
    uint64_t current_async_context_id { 0 };
    EnoJsValue current_new_target { 0 };
    AK::Vector<uint64_t> pending_finalizers;
};

namespace {

EnoFinalizerCell::~EnoFinalizerCell()
{
    if (m_liveness->alive && !m_flag->disarmed && m_owner)
        m_owner->pending_finalizers.append(m_finalizer_id);
}

JSCompletion eno_noop_finalizer_call(JSObject*, JSVM*)
{
    return JSCompletion { encode_val(JS::js_undefined()), JS_COMPLETION_NORMAL };
}

constexpr JSHostFunctionHooks ENO_FIN_HOOKS {
    .call = eno_noop_finalizer_call,
    .construct = nullptr,
    .finalize = nullptr,
};

constexpr JSHostClass ENO_FIN_HOST_CLASS {
    .kind = JS_HOST_CLASS_FUNCTION,
    .flags = 0,
    .name = "EnoFinalizer",
    .name_length = 12,
    .parent = nullptr,
    .hooks = &ENO_FIN_HOOKS,
    .user_data = nullptr,
};

inline EnoJsValue make_err_val(EnoVm* vm, uint8_t kind, char const* msg, size_t msg_len)
{
    if (!vm || !vm->realm)
        return encode_val(JS::js_undefined());
    return eno_shim_error_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        kind,
        reinterpret_cast<uint8_t const*>(msg ? msg : ""),
        msg_len,
        nullptr,
        0);
}

inline EnoResult err_msg_res(EnoVm* vm, uint8_t kind, char const* msg)
{
    return EnoResult { false, make_err_val(vm, kind, msg, msg ? std::strlen(msg) : 0) };
}

JS::Value ensure_private_sym(EnoVm* vm, uint8_t idx)
{
    if (!vm || !vm->state || idx >= 5)
        return JS::js_undefined();
    if (vm->state->private_syms[idx].is_symbol())
        return vm->state->private_syms[idx];
    static char const* const names[5] = {
        "eno.napi.external",
        "eno.napi.wrap",
        "eno.napi.tag_lo",
        "eno.napi.tag_hi",
        "eno.napi.finalizers",
    };
    auto raw = eno_shim_create_symbol(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        reinterpret_cast<uint8_t const*>(names[idx]),
        std::strlen(names[idx]));
    auto sv = decode_val(raw);
    if (!sv.is_symbol())
        return JS::js_undefined();
    vm->state->private_syms[idx] = sv;
    return sv;
}

void collect_private_syms(EnoVm* vm, uint64_t out_syms[5], size_t* out_len)
{
    size_t count = 0;
    if (vm && vm->state) {
        for (auto const& sym : vm->state->private_syms) {
            if (sym.is_symbol())
                out_syms[count++] = sym.encoded();
        }
    }
    *out_len = count;
}

EnoCallbackCell::~EnoCallbackCell()
{
    if (m_liveness->alive && m_owner && m_owner->callbacks.drop_fn)
        m_owner->callbacks.drop_fn(m_owner->callbacks.host_ctx, m_fn_id);
}

void eno_spin_event_loop_cb(void* data, JSVM*, EnoGoalCheckFn goal_condition, void* goal_ctx)
{
    auto* owner = static_cast<EnoVm*>(data);
    if (!owner || !owner->callbacks.spin_event_loop_fn) {
        while (!goal_condition(goal_ctx))
            eno_js_drain_microtasks(owner);
        return;
    }

    owner->callbacks.spin_event_loop_fn(owner->callbacks.host_ctx, owner, goal_condition, goal_ctx);
}

void eno_fill_import_meta(
    void* owner_ctx,
    void* module_ptr,
    void* sink_ctx,
    void (*append)(void* sink_ctx, uint8_t const* key_ptr, size_t key_len, uint64_t val_bits))
{
    auto* wrapper = static_cast<EnoVm*>(owner_ctx);
    if (!wrapper || !wrapper->liveness->alive || !wrapper->state || !module_ptr || !append)
        return;

    auto mod_addr = bit_cast<FlatPtr>(module_ptr);
    if (auto builtin_spec = wrapper->state->builtin_module_specifiers.get(mod_addr); builtin_spec.has_value()) {
        if (auto exports_obj = wrapper->state->builtin_exports.get(*builtin_spec); exports_obj.has_value()) {
            static constexpr char k_eno_exports[] = "__enoExports";
            append(
                sink_ctx,
                reinterpret_cast<uint8_t const*>(k_eno_exports),
                sizeof(k_eno_exports) - 1,
                encode_val(JS::Value { exports_obj->ptr() }));
        }
        return;
    }

    if (auto filename = wrapper->state->module_filenames.get(mod_addr); filename.has_value()) {
        if (wrapper->callbacks.populate_import_meta_fn) {
            auto bag = JS::Object::create(*wrapper->realm, nullptr);
            auto bag_root = GC::make_root(bag);
            auto res = wrapper->callbacks.populate_import_meta_fn(
                wrapper->callbacks.host_ctx,
                wrapper,
                encode_val(JS::Value { bag.ptr() }),
                filename->characters(),
                filename->length());
            if (res.ok) {
                auto keys_res = eno_js_object_own_keys(wrapper, encode_val(JS::Value { bag.ptr() }));
                if (keys_res.ok) {
                    bool ok_len = false;
                    size_t len = eno_js_array_length(wrapper, keys_res.value, &ok_len);
                    for (size_t i = 0; ok_len && i < len; ++i) {
                        auto k_res = eno_js_object_get_index(wrapper, keys_res.value, static_cast<uint32_t>(i));
                        if (!k_res.ok || !decode_val(k_res.value).is_string())
                            continue;
                        EnoString key_utf8 {};
                        if (!eno_js_string_to_utf8(k_res.value, &key_utf8))
                            continue;
                        auto val_res = eno_js_object_get_val(wrapper, encode_val(JS::Value { bag.ptr() }), k_res.value);
                        if (val_res.ok) {
                            append(
                                sink_ctx,
                                reinterpret_cast<uint8_t const*>(key_utf8.ptr ? key_utf8.ptr : ""),
                                key_utf8.len,
                                val_res.value);
                        }
                        eno_js_string_free(key_utf8.ptr, key_utf8.len);
                    }
                }
                return;
            }
        }
        auto url_str = AK::ByteString::formatted("file://{}", *filename);
        static constexpr char k_url[] = "url";
        static constexpr char k_filename[] = "filename";
        static constexpr char k_dirname[] = "dirname";
        append(
            sink_ctx,
            reinterpret_cast<uint8_t const*>(k_url),
            sizeof(k_url) - 1,
            eno_js_string(wrapper, url_str.characters(), url_str.length()));
        append(
            sink_ctx,
            reinterpret_cast<uint8_t const*>(k_filename),
            sizeof(k_filename) - 1,
            eno_js_string(wrapper, filename->characters(), filename->length()));
        auto slash = filename->find_last('/');
        auto dir = slash.has_value() ? filename->substring_view(0, *slash == 0 ? 1 : *slash) : "."sv;
        append(
            sink_ctx,
            reinterpret_cast<uint8_t const*>(k_dirname),
            sizeof(k_dirname) - 1,
            eno_js_string(wrapper, dir.characters_without_null_termination(), dir.length()));
    }
}

bool eno_resolve_imported_module(
    void* owner_ctx,
    uint8_t referrer_kind,
    void* referrer_ptr,
    uint8_t const* spec_ptr,
    size_t spec_len,
    uint8_t const* attr_ptr,
    size_t attr_len,
    void** out_module_ptr,
    uint64_t* out_err_val_bits)
{
    auto* wrapper = static_cast<EnoVm*>(owner_ctx);
    if (!wrapper || !wrapper->liveness->alive || !wrapper->state || !wrapper->callbacks.resolve_module_fn) {
        if (wrapper && wrapper->realm && out_err_val_bits)
            *out_err_val_bits = make_err_val(wrapper, ENO_ERR_ERROR, "No module loader registered", 27);
        return false;
    }

    AK::ByteString referrer_str;
    if (referrer_kind == 0) {
        if (auto found = wrapper->state->script_filenames.get(bit_cast<FlatPtr>(referrer_ptr)); found.has_value())
            referrer_str = *found;
    } else if (referrer_kind == 1) {
        if (auto found = wrapper->state->module_filenames.get(bit_cast<FlatPtr>(referrer_ptr)); found.has_value())
            referrer_str = *found;
    } else if (referrer_kind == 2) {
        referrer_str = "<realm>"sv;
    }

    EnoModuleHandle* loaded_module = nullptr;
    auto res = wrapper->callbacks.resolve_module_fn(
        wrapper->callbacks.host_ctx,
        wrapper,
        referrer_str.characters(),
        referrer_str.length(),
        reinterpret_cast<char const*>(spec_ptr),
        spec_len,
        reinterpret_cast<char const*>(attr_ptr),
        attr_len,
        &loaded_module);

    if (!res.ok || !loaded_module) {
        EnoJsValue err_val = !res.ok
            ? res.value
            : make_err_val(wrapper, ENO_ERR_ERROR, "Module resolution failed", 24);
        if (out_err_val_bits)
            *out_err_val_bits = err_val;
        return false;
    }

    if (out_module_ptr)
        *out_module_ptr = JS::EmbeddingABI::cell_to_abi<JSModule>(*loaded_module->module);
    eno_js_module_destroy(loaded_module);
    return true;
}

JSCompletion eno_host_fn_call(JSObject* function, JSVM*)
{
    void* cell_ptr = nullptr;
    eno_shim_host_function_info(
        encode_val(JS::Value { reinterpret_cast<JS::Object*>(function) }),
        nullptr,
        &cell_ptr);
    auto* cb = static_cast<EnoCallbackCell*>(cell_ptr);
    if (!cb || !cb->owner() || !cb->owner()->callbacks.call_fn)
        return JSCompletion { encode_val(JS::js_undefined()), JS_COMPLETION_NORMAL };

    auto* owner = cb->owner();
    auto& vm = *owner->vm;
    size_t argc = vm.argument_count();
    AK::Vector<EnoJsValue, 8> args;
    args.ensure_capacity(argc);
    for (size_t i = 0; i < argc; ++i)
        args.unchecked_append(encode_val(vm.argument(i)));

    auto prev_nt = owner->current_new_target;
    owner->current_new_target = eno_js_undefined();
    auto res = owner->callbacks.call_fn(
        owner->callbacks.host_ctx,
        cb->fn_id(),
        encode_val(vm.running_execution_context().this_value.value_or(JS::js_undefined())),
        args.data(),
        args.size());
    owner->current_new_target = prev_nt;

    return JSCompletion { res.value, res.ok ? static_cast<uint8_t>(JS_COMPLETION_NORMAL) : static_cast<uint8_t>(JS_COMPLETION_THROW) };
}

JSCompletion eno_host_fn_construct(JSObject* function, JSVM*, JSObject* new_target)
{
    void* cell_ptr = nullptr;
    eno_shim_host_function_info(
        encode_val(JS::Value(reinterpret_cast<JS::Object*>(function))),
        nullptr,
        &cell_ptr);
    auto* cb = static_cast<EnoCallbackCell*>(cell_ptr);
    auto& vm = JS::VM::the();

    auto cur_realm = vm.running_execution_context().realm();
    if (!cb || !cb->owner() || !cb->owner()->callbacks.call_fn || !cur_realm) {
        auto err = cur_realm
            ? eno_shim_error_create(
                JS::EmbeddingABI::vm_to_abi(vm),
                JS::EmbeddingABI::realm_to_abi(*cur_realm),
                ENO_ERR_ERROR,
                reinterpret_cast<uint8_t const*>("Invalid constructor"),
                19,
                nullptr,
                0)
            : encode_val(JS::js_undefined());
        return JSCompletion { err, JS_COMPLETION_THROW };
    }

    auto* owner = cb->owner();
    auto& realm = *cur_realm;
    GC::Ptr<JS::Object> proto;
    if (new_target) {
        auto* nt = reinterpret_cast<JS::Object*>(new_target);
        auto proto_or_err = nt->get("prototype"_utf16_fly_string);
        if (!proto_or_err.is_error()) {
            auto proto_val = proto_or_err.release_value();
            if (proto_val.is_object())
                proto = proto_val.as_object();
        }
    }
    if (!proto) {
        auto obj_proto = decode_val(eno_shim_object_proto_bits(
            JS::EmbeddingABI::vm_to_abi(vm),
            JS::EmbeddingABI::realm_to_abi(realm)));
        if (obj_proto.is_object())
            proto = obj_proto.as_object();
    }

    auto instance = JS::Object::create(realm, proto);
    size_t argc = vm.argument_count();
    AK::Vector<EnoJsValue, 8> args;
    args.ensure_capacity(argc);
    for (size_t i = 0; i < argc; ++i)
        args.unchecked_append(encode_val(vm.argument(i)));

    auto prev_nt = owner->current_new_target;
    owner->current_new_target = new_target
        ? encode_val(JS::Value(reinterpret_cast<JS::Object*>(new_target)))
        : eno_js_undefined();
    auto res = owner->callbacks.call_fn(
        owner->callbacks.host_ctx,
        cb->fn_id(),
        encode_val(JS::Value(instance.ptr())),
        args.data(),
        args.size());
    owner->current_new_target = prev_nt;

    if (!res.ok)
        return JSCompletion { res.value, JS_COMPLETION_THROW };

    auto ret = decode_val(res.value);
    if (ret.is_object())
        return JSCompletion { reinterpret_cast<uintptr_t>(&ret.as_object()), JS_COMPLETION_NORMAL };

    return JSCompletion { reinterpret_cast<uintptr_t>(instance.ptr()), JS_COMPLETION_NORMAL };
}

constexpr JSHostFunctionHooks ENO_FN_HOOKS {
    .call = eno_host_fn_call,
    .construct = nullptr,
    .finalize = nullptr,
};

constexpr JSHostFunctionHooks ENO_CTOR_HOOKS {
    .call = eno_host_fn_call,
    .construct = eno_host_fn_construct,
    .finalize = nullptr,
};

constexpr JSHostClass ENO_FN_HOST_CLASS {
    .kind = JS_HOST_CLASS_FUNCTION,
    .flags = 0,
    .name = "EnoNativeFunction",
    .name_length = 17,
    .parent = nullptr,
    .hooks = &ENO_FN_HOOKS,
    .user_data = nullptr,
};

constexpr JSHostClass ENO_CTOR_HOST_CLASS {
    .kind = JS_HOST_CLASS_FUNCTION,
    .flags = JS_HOST_CLASS_HAS_CONSTRUCTOR,
    .name = "EnoNativeConstructor",
    .name_length = 20,
    .parent = nullptr,
    .hooks = &ENO_CTOR_HOOKS,
    .user_data = nullptr,
};

} // namespace

EnoVm* eno_js_vm_create(EnoHostCallbacks callbacks)
{
    auto vm = JS::VM::create();
    auto root_ec = MUST(JS::Realm::initialize_host_defined_realm(*vm, nullptr, nullptr));
    auto realm = GC::make_root(root_ec->realm());
    auto state = GC::make_root(vm->heap().allocate<EnoStateCell>());
    auto liveness = AK::make_ref_counted<EnoLivenessFlag>();

    auto* wrapper = new EnoVm {
        .vm = move(vm),
        .root_execution_context = move(root_ec),
        .realm = move(realm),
        .state = move(state),
        .liveness = move(liveness),
        .callbacks = callbacks,
        .draining_microtasks = false,
        .current_async_context_id = 0,
        .current_new_target = 0,
        .pending_finalizers = {},
    };

    wrapper->vm->host_make_job_callback = [wrapper](JS::FunctionObject& function_object) -> GC::Ref<JS::JobCallback> {
        GC::Ptr<GC::Cell> custom;
        if (wrapper->current_async_context_id != 0)
            custom = wrapper->vm->heap().allocate<EnoAsyncCtxCell>(wrapper->current_async_context_id);
        return JS::JobCallback::create(*wrapper->vm, function_object, custom);
    };

    wrapper->vm->host_call_job_callback = [wrapper](JS::JobCallback& job_callback, JS::Value this_value, AK::ReadonlySpan<JS::Value> arguments) -> JS::ThrowCompletionOr<JS::Value> {
        void* custom = nullptr;
        eno_shim_call_job_callback(
            JS::EmbeddingABI::vm_to_abi(*wrapper->vm),
            &job_callback,
            0,
            nullptr,
            0,
            &custom,
            nullptr,
            nullptr);
        uint64_t prev_ctx = wrapper->current_async_context_id;
        uint64_t target_ctx = custom ? static_cast<EnoAsyncCtxCell const*>(custom)->ctx_id() : 0;
        wrapper->current_async_context_id = target_ctx;

        AK::Vector<uint64_t, 8> raw_args;
        raw_args.ensure_capacity(arguments.size());
        for (auto const& arg : arguments)
            raw_args.unchecked_append(encode_val(arg));

        bool is_err = false;
        uint64_t out_bits = 0;
        eno_shim_call_job_callback(
            JS::EmbeddingABI::vm_to_abi(*wrapper->vm),
            &job_callback,
            encode_val(this_value),
            raw_args.data(),
            raw_args.size(),
            nullptr,
            &is_err,
            &out_bits);
        wrapper->current_async_context_id = prev_ctx;
        if (is_err)
            return JS::Completion { JS::Completion::Type::Throw, decode_val(out_bits) };
        return decode_val(out_bits);
    };

    wrapper->vm->host_promise_rejection_tracker = [wrapper](JS::Promise& promise, JS::Promise::RejectionOperation operation) {
        if (operation == JS::Promise::RejectionOperation::Reject) {
            for (auto const& existing : wrapper->state->unhandled_rejections) {
                if (existing.ptr() == &promise)
                    return;
            }
            wrapper->state->unhandled_rejections.append(&promise);
        } else {
            wrapper->state->unhandled_rejections.remove_all_matching([&](auto const& candidate) {
                return candidate.ptr() == &promise;
            });
        }
    };

    eno_shim_register_vm(
        JS::EmbeddingABI::vm_to_abi(*wrapper->vm),
        wrapper,
        eno_fill_import_meta,
        eno_resolve_imported_module);

    return wrapper;
}

void eno_js_vm_destroy(EnoVm* wrapper)
{
    if (!wrapper)
        return;
    eno_js_drain_finalizers(wrapper);
    wrapper->liveness->alive = false;
    eno_shim_unregister_vm(JS::EmbeddingABI::vm_to_abi(*wrapper->vm));
    wrapper->vm->host_promise_rejection_tracker = nullptr;
    wrapper->vm->host_enqueue_promise_job = nullptr;
    wrapper->vm->host_promise_job_queue_is_empty = nullptr;
    wrapper->state->unhandled_rejections.clear();
    wrapper->state->builtin_exports.clear();
    wrapper->state->modules.clear();
    wrapper->state = nullptr;
    wrapper->realm = nullptr;
    while (!eno_shim_execution_context_stack_is_empty(JS::EmbeddingABI::vm_to_abi(*wrapper->vm)))
        wrapper->vm->pop_execution_context();
    delete wrapper;
}

EnoJsValue eno_js_global_object(EnoVm* vm)
{
    if (!vm)
        return eno_js_undefined();
    return encode_val(JS::Value { &vm->realm->global_object() });
}

void eno_js_collect_garbage(EnoVm* vm)
{
    if (vm)
        vm->vm->heap().collect_garbage();
}

EnoJsValue eno_js_undefined(void)
{
    return encode_val(JS::js_undefined());
}

EnoJsValue eno_js_null(void)
{
    return encode_val(JS::js_null());
}

EnoJsValue eno_js_bool(bool v)
{
    return encode_val(JS::Value(v));
}

EnoJsValue eno_js_int32(int32_t v)
{
    return encode_val(JS::Value(v));
}

EnoJsValue eno_js_number(double v)
{
    return encode_val(JS::Value(v));
}

EnoJsValue eno_js_string(EnoVm* vm, char const* utf8, size_t len)
{
    if (!vm)
        return eno_js_undefined();
    return eno_shim_create_string(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        reinterpret_cast<uint8_t const*>(utf8 ? utf8 : ""),
        utf8 ? len : 0);
}

EnoJsValue eno_js_bigint_from_i64(EnoVm* vm, int64_t v)
{
    if (!vm)
        return eno_js_undefined();
    return eno_shim_bigint_from_i64(JS::EmbeddingABI::vm_to_abi(*vm->vm), v);
}

EnoJsValue eno_js_bigint_from_u64(EnoVm* vm, uint64_t v)
{
    if (!vm)
        return eno_js_undefined();
    return eno_shim_bigint_from_u64(JS::EmbeddingABI::vm_to_abi(*vm->vm), v);
}

EnoValueKind eno_js_value_kind(EnoJsValue raw)
{
    return static_cast<EnoValueKind>(eno_shim_value_kind(raw));
}

uint64_t eno_js_value_raw_bits(EnoJsValue v)
{
    return v;
}

bool eno_js_to_bool(EnoJsValue v)
{
    return eno_shim_to_bool(v);
}

int32_t eno_js_as_int32(EnoJsValue v)
{
    auto val = decode_val(v);
    if (val.is_int32())
        return val.as_i32();
    return 0;
}

double eno_js_as_double(EnoJsValue v)
{
    auto val = decode_val(v);
    if (val.is_number())
        return val.as_double();
    return 0.0;
}

EnoResult eno_js_to_number(EnoVm* vm, EnoJsValue v, double* out)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    double d = 0.0;
    eno_shim_to_number(JS::EmbeddingABI::vm_to_abi(*vm->vm), v, &d, &is_err, &out_bits);
    if (is_err)
        return EnoResult { false, out_bits };
    if (out)
        *out = d;
    return EnoResult { true, out_bits };
}

EnoResult eno_js_to_utf8(EnoVm* vm, EnoJsValue v, EnoString* out)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t err_bits = 0;
    uint8_t* ptr = nullptr;
    size_t len = 0;
    eno_shim_to_utf8(JS::EmbeddingABI::vm_to_abi(*vm->vm), v, &is_err, &err_bits, &ptr, &len);
    if (is_err) {
        if (ptr)
            eno_shim_free_utf8(ptr, len);
        return EnoResult { false, err_bits };
    }
    write_shim_utf8(ptr, len, out);
    return EnoResult { true, err_bits };
}

EnoResult eno_js_to_utf8_cb(EnoVm* vm, EnoJsValue v, void* ctx, EnoUtf8VisitFn visit_fn)
{
    if (!vm || !visit_fn)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t err_bits = 0;
    eno_shim_to_utf8_cb(JS::EmbeddingABI::vm_to_abi(*vm->vm), v, ctx, visit_fn, &is_err, &err_bits);
    return EnoResult { !is_err, err_bits };
}

bool eno_js_string_to_utf8(EnoJsValue v, EnoString* out)
{
    uint8_t* ptr = nullptr;
    size_t len = 0;
    if (!eno_shim_string_to_utf8(v, &ptr, &len))
        return false;
    write_shim_utf8(ptr, len, out);
    return true;
}

bool eno_js_value_describe(EnoJsValue v, EnoString* out)
{
    uint8_t* ptr = nullptr;
    size_t len = 0;
    eno_shim_value_describe(v, &ptr, &len);
    write_shim_utf8(ptr, len, out);
    return true;
}

void eno_js_string_free(char* ptr, size_t)
{
    std::free(ptr);
}

EnoResult eno_js_uint8_array_from_bytes(EnoVm* vm, uint8_t const* data, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    return EnoResult {
        true,
        eno_shim_uint8_array_from_bytes(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            data,
            len),
    };
}

EnoResult eno_js_array_buffer_from_bytes(EnoVm* vm, uint8_t const* data, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_arraybuffer_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        len,
        data,
        len,
        nullptr,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

bool eno_js_extract_bytes(EnoJsValue v, EnoBytes* out)
{
    if (!out)
        return false;
    out->ptr = nullptr;
    out->len = 0;

    uint8_t* src_ptr = nullptr;
    size_t length = 0;
    uint64_t ab_bits = 0;
    int32_t kind = eno_shim_buffer_info(v, &src_ptr, &length, nullptr, &ab_bits, nullptr);
    if (kind == 0 || eno_shim_arraybuffer_is_detached(ab_bits))
        return false;
    if (length == 0)
        return true;
    if (!src_ptr)
        return false;

    auto* buf = static_cast<uint8_t*>(std::malloc(length));
    if (!buf)
        return false;
    std::memcpy(buf, src_ptr, length);
    out->ptr = buf;
    out->len = length;
    return true;
}

bool eno_js_write_bytes(EnoJsValue v, size_t write_offset, uint8_t const* src, size_t len)
{
    uint8_t* dst_ptr = nullptr;
    size_t byte_len = 0;
    uint64_t ab_bits = 0;
    int32_t kind = eno_shim_buffer_info(v, &dst_ptr, &byte_len, nullptr, &ab_bits, nullptr);
    if ((kind != 1 && kind != 2) || eno_shim_arraybuffer_is_detached(ab_bits))
        return false;
    if (write_offset > byte_len || len > byte_len - write_offset)
        return false;
    if (len > 0 && src && dst_ptr)
        std::memcpy(dst_ptr + write_offset, src, len);
    return true;
}

void eno_js_bytes_free(uint8_t* ptr, size_t)
{
    std::free(ptr);
}

EnoResult eno_js_object_create(EnoVm* vm)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto proto = decode_val(eno_shim_object_proto_bits(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm)));
    auto obj = JS::Object::create(*vm->realm, proto.is_object() ? &proto.as_object() : nullptr);
    return ok_res(JS::Value { obj.ptr() });
}

EnoResult eno_js_object_create_with_proto(EnoVm* vm, EnoJsValue proto)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto proto_val = decode_val(proto);
    GC::Ptr<JS::Object> proto_ptr;
    if (proto_val.is_object())
        proto_ptr = &proto_val.as_object();
    auto obj = JS::Object::create(*vm->realm, proto_ptr);
    return ok_res(JS::Value { obj.ptr() });
}

EnoResult eno_js_array_create(EnoVm* vm, EnoJsValue const* items, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    return EnoResult {
        true,
        eno_shim_array_create(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            items,
            len),
    };
}

size_t eno_js_array_length(EnoVm* vm, EnoJsValue arr, bool* ok)
{
    if (ok)
        *ok = false;
    if (!vm)
        return 0;
    return eno_shim_array_length(JS::EmbeddingABI::vm_to_abi(*vm->vm), arr, ok);
}

EnoResult eno_js_object_get(EnoVm* vm, EnoJsValue obj, char const* key, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(obj);
    if (!val.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    return from_throw_completion(val.as_object().get(key_from_raw(key, len)));
}

EnoResult eno_js_object_get_index(EnoVm* vm, EnoJsValue obj, uint32_t idx)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(obj);
    if (!val.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    return from_throw_completion(val.as_object().get(JS::PropertyKey { idx }));
}

EnoResult eno_js_object_set(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    auto res = target.as_object().set(key_from_raw(key, len), decode_val(val_raw), JS::Object::ShouldThrowExceptions::Yes);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_set_direct(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    target.as_object().define_direct_property(key_from_raw(key, len), decode_val(val_raw), JS::default_attributes);
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_set_index(EnoVm* vm, EnoJsValue obj, uint32_t idx, EnoJsValue val_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    auto res = target.as_object().set(JS::PropertyKey { idx }, decode_val(val_raw), JS::Object::ShouldThrowExceptions::Yes);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_define_readonly(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val_raw, bool enumerable)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    JS::PropertyAttributes attrs { static_cast<u8>(enumerable ? JS::Attribute::Enumerable : 0) };
    target.as_object().define_direct_property(key_from_raw(key, len), decode_val(val_raw), attrs);
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_has_own(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, bool* out)
{
    if (out)
        *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    auto res = target.as_object().has_own_property(key_from_raw(key, len));
    if (res.is_error())
        return err_res(res.release_error().value());
    if (out)
        *out = res.value();
    return ok_res(JS::Value(res.value()));
}

EnoResult eno_js_object_keys(EnoVm* vm, EnoJsValue obj)
{
    if (!vm)
        return err_res(JS::js_undefined());
    uint64_t syms[5];
    size_t syms_len = 0;
    collect_private_syms(vm, syms, &syms_len);
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_keys(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        syms,
        syms_len,
        false,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_for_each_own_prop(EnoVm* vm, EnoJsValue obj, void* ctx, EnoOwnPropVisitFn visit_fn)
{
    if (!vm || !visit_fn)
        return err_res(JS::js_undefined());
    uint64_t syms[5];
    size_t syms_len = 0;
    collect_private_syms(vm, syms, &syms_len);
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_for_each_own_prop(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        syms,
        syms_len,
        ctx,
        visit_fn,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_own_keys(EnoVm* vm, EnoJsValue obj)
{
    if (!vm)
        return err_res(JS::js_undefined());
    uint64_t syms[5];
    size_t syms_len = 0;
    collect_private_syms(vm, syms, &syms_len);
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_keys(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        syms,
        syms_len,
        true,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_set_prototype(EnoVm* vm, EnoJsValue obj, EnoJsValue proto)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_set_prototype(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        proto,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_get_prototype(EnoVm* vm, EnoJsValue obj)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_get_prototype(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_instance_of(EnoVm* vm, EnoJsValue val, EnoJsValue ctor, bool* out)
{
    if (out)
        *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    bool matched = false;
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_instance_of(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        val,
        ctor,
        &matched,
        &is_err,
        &out_bits);
    if (is_err)
        return EnoResult { false, out_bits };
    if (out)
        *out = matched;
    return EnoResult { true, out_bits };
}

EnoResult eno_js_function_create(
    EnoVm* vm,
    char const* name,
    size_t name_len,
    int32_t length,
    uint64_t fn_id,
    bool is_constructor)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto cell = vm->vm->heap().allocate<EnoCallbackCell>(vm, vm->liveness, fn_id);
    auto& host_class = is_constructor ? ENO_CTOR_HOST_CLASS : ENO_FN_HOST_CLASS;
    auto fn_bits = eno_shim_host_function_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        &host_class,
        reinterpret_cast<uint8_t const*>(name ? name : ""),
        name ? name_len : 0,
        length,
        true,
        cell.ptr());
    if (is_constructor) {
        auto obj_proto = decode_val(eno_shim_object_proto_bits(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm)));
        auto proto = JS::Object::create(*vm->realm, obj_proto.is_object() ? &obj_proto.as_object() : nullptr);
        auto fn_val = decode_val(fn_bits);
        if (fn_val.is_object()) {
            fn_val.as_object().define_direct_property(
                key_from_raw("prototype", 9),
                JS::Value { proto.ptr() },
                JS::PropertyAttributes { static_cast<u8>(JS::Attribute::Writable) });
        }
        proto->define_direct_property(
            key_from_raw("constructor", 11),
            fn_val,
            JS::PropertyAttributes { static_cast<u8>(JS::Attribute::Writable | JS::Attribute::Configurable) });
    }
    return EnoResult { true, fn_bits };
}

EnoResult eno_js_call(
    EnoVm* vm,
    EnoJsValue fn,
    EnoJsValue this_val,
    EnoJsValue const* args,
    size_t arg_count)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_call(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        fn,
        this_val,
        args,
        arg_count,
        &is_err,
        &out_bits);
    eno_js_drain_microtasks(vm);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_construct(
    EnoVm* vm,
    EnoJsValue ctor,
    EnoJsValue const* args,
    size_t arg_count)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_construct(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        ctor,
        args,
        arg_count,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoJsValue eno_js_error_create(
    EnoVm* vm,
    uint8_t kind,
    char const* msg,
    size_t msg_len,
    char const* code,
    size_t code_len)
{
    if (!vm)
        return eno_js_undefined();
    return eno_shim_error_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        kind,
        reinterpret_cast<uint8_t const*>(msg ? msg : ""),
        msg ? msg_len : 0,
        reinterpret_cast<uint8_t const*>(code ? code : ""),
        code ? code_len : 0);
}

bool eno_js_error_format(EnoVm* vm, EnoJsValue err_raw, EnoString* out)
{
    uint8_t* ptr = nullptr;
    size_t len = 0;
    if (!eno_shim_error_format(vm ? JS::EmbeddingABI::vm_to_abi(*vm->vm) : nullptr, err_raw, &ptr, &len))
        return false;
    write_shim_utf8(ptr, len, out);
    return true;
}

EnoResult eno_js_json_parse(EnoVm* vm, char const* json, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_json_parse(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        reinterpret_cast<uint8_t const*>(json ? json : ""),
        json ? len : 0,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_json_stringify(EnoVm* vm, EnoJsValue val, EnoJsValue replacer, EnoJsValue space)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t err_bits = 0;
    bool has_str = false;
    uint8_t* str_ptr = nullptr;
    size_t str_len = 0;
    eno_shim_json_stringify(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        val,
        replacer,
        space,
        &is_err,
        &err_bits,
        &has_str,
        &str_ptr,
        &str_len);
    if (is_err)
        return err_res(decode_val(err_bits));
    if (!has_str)
        return ok_res(JS::js_undefined());
    auto s = eno_js_string(vm, reinterpret_cast<char const*>(str_ptr), str_len);
    if (str_ptr)
        eno_shim_free_utf8(str_ptr, str_len);
    return EnoResult { true, s };
}

EnoResult eno_js_promise_create(EnoVm* vm, EnoPromiseCapHandle** out_cap, EnoJsValue* out_promise)
{
    if (!vm || !out_cap || !out_promise)
        return err_res(JS::js_undefined());
    void* cap_ptr = nullptr;
    uint64_t promise_bits = 0;
    bool is_err = false;
    uint64_t err_bits = 0;
    eno_shim_promise_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        &cap_ptr,
        &promise_bits,
        &is_err,
        &err_bits);
    if (is_err)
        return EnoResult { false, err_bits };
    *out_promise = promise_bits;
    *out_cap = new EnoPromiseCapHandle {
        GC::make_root(GC::Ref<JS::EngineCell> { *reinterpret_cast<JS::EngineCell*>(cap_ptr) })
    };
    return EnoResult { true, promise_bits };
}

EnoResult eno_js_promise_resolve(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue val)
{
    if (!vm || !cap)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_promise_cap_resolve(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        cap->capability.ptr(),
        val,
        &is_err,
        &out_bits);
    eno_js_drain_microtasks(vm);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_promise_reject(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue err)
{
    if (!vm || !cap)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_promise_cap_reject(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        cap->capability.ptr(),
        err,
        &is_err,
        &out_bits);
    eno_js_drain_microtasks(vm);
    return EnoResult { !is_err, out_bits };
}

void eno_js_promise_cap_destroy(EnoPromiseCapHandle* cap)
{
    delete cap;
}

int32_t eno_js_promise_state(EnoJsValue promise_raw, EnoJsValue* out_result)
{
    return eno_shim_promise_state(promise_raw, out_result);
}

void eno_js_promise_mark_handled(EnoJsValue promise_raw)
{
    auto val = decode_val(promise_raw);
    if (val.is_object())
        eno_shim_promise_set_is_handled(JS::EmbeddingABI::object_to_abi(val.as_object()));
}

EnoResult eno_js_eval_script(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto u16_code = utf16_from_raw(code, code_len);
    auto u16_display = utf16_from_raw(filename, filename_len);
    AK::StringView fname_view { filename ? filename : "<eval>", filename_len ? filename_len : 6 };
    auto parsed = JS::Script::parse(u16_code.utf16_view(), *vm->realm, fname_view, u16_display.utf16_view(), nullptr, 1);
    if (parsed.is_error()) {
        auto errors = parsed.release_error();
        auto msg = errors.is_empty() ? AK::ByteString("Syntax error") : errors.first().message.to_byte_string();
        return EnoResult { false, make_err_val(vm, ENO_ERR_SYNTAX, msg.characters(), msg.length()) };
    }
    auto script = parsed.release_value();
    vm->state->script_filenames.set(bit_cast<FlatPtr>(script.ptr()), AK::ByteString { fname_view });
    auto res = vm->vm->run(*script);
    eno_js_drain_microtasks(vm);
    return from_throw_completion(move(res));
}

EnoResult eno_js_check_script(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto u16_code = utf16_from_raw(code, code_len);
    auto u16_display = utf16_from_raw(filename, filename_len);
    AK::StringView fname_view { filename ? filename : "<check>", filename_len ? filename_len : 7 };
    auto parsed = JS::Script::parse(u16_code.utf16_view(), *vm->realm, fname_view, u16_display.utf16_view(), nullptr, 1);
    if (parsed.is_error()) {
        auto errors = parsed.release_error();
        auto msg = errors.is_empty() ? AK::ByteString("Syntax error") : errors.first().message.to_byte_string();
        return EnoResult { false, make_err_val(vm, ENO_ERR_SYNTAX, msg.characters(), msg.length()) };
    }
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_check_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    AK::StringView fname_view = (filename && filename_len) ? AK::StringView { filename, filename_len } : "<check>"sv;
    void* mod_ptr = nullptr;
    uint8_t* err_ptr = nullptr;
    size_t err_len = 0;
    if (!eno_shim_parse_source_text_module(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            reinterpret_cast<uint8_t const*>(code ? code : ""),
            code ? code_len : 0,
            reinterpret_cast<uint8_t const*>(fname_view.characters_without_null_termination()),
            fname_view.length(),
            reinterpret_cast<uint8_t const*>(filename ? filename : ""),
            filename ? filename_len : 0,
            &mod_ptr,
            &err_ptr,
            &err_len)) {
        EnoJsValue err = make_err_val(
            vm,
            ENO_ERR_SYNTAX,
            reinterpret_cast<char const*>(err_ptr ? err_ptr : reinterpret_cast<uint8_t const*>("Syntax error")),
            (err_ptr && err_len) ? err_len : 12);
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return EnoResult { false, err };
    }
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_parse_source_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len,
    EnoModuleHandle** out_module)
{
    if (!vm || !out_module)
        return err_res(JS::js_undefined());
    AK::StringView fname_view = (filename && filename_len) ? AK::StringView { filename, filename_len } : "<module>"sv;
    void* mod_ptr = nullptr;
    uint8_t* err_ptr = nullptr;
    size_t err_len = 0;
    if (!eno_shim_parse_source_text_module(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            reinterpret_cast<uint8_t const*>(code ? code : ""),
            code ? code_len : 0,
            reinterpret_cast<uint8_t const*>(fname_view.characters_without_null_termination()),
            fname_view.length(),
            reinterpret_cast<uint8_t const*>(filename ? filename : ""),
            filename ? filename_len : 0,
            &mod_ptr,
            &err_ptr,
            &err_len)) {
        EnoJsValue err = make_err_val(
            vm,
            ENO_ERR_SYNTAX,
            reinterpret_cast<char const*>(err_ptr ? err_ptr : reinterpret_cast<uint8_t const*>("Syntax error")),
            (err_ptr && err_len) ? err_len : 12);
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return EnoResult { false, err };
    }
    auto mod = GC::Ref<JS::Module> { JS::EmbeddingABI::cell_ref_from_abi<JS::Module>(reinterpret_cast<JSModule*>(mod_ptr)) };
    AK::ByteString fname_owned { fname_view };
    vm->state->module_filenames.set(bit_cast<FlatPtr>(mod.ptr()), fname_owned);
    vm->state->modules.set(fname_owned, mod.ptr());
    *out_module = new EnoModuleHandle { GC::make_root(mod) };
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_parse_json_module(
    EnoVm* vm,
    char const* code,
    size_t code_len,
    char const* filename,
    size_t filename_len,
    EnoModuleHandle** out_module)
{
    if (!vm || !out_module)
        return err_res(JS::js_undefined());
    AK::ByteString fname_owned { (filename && filename_len) ? AK::StringView { filename, filename_len } : "<json>"sv };
    void* mod_ptr = nullptr;
    uint64_t err_bits = 0;
    if (!eno_shim_parse_json_module(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            reinterpret_cast<uint8_t const*>(code ? code : ""),
            code ? code_len : 0,
            reinterpret_cast<uint8_t const*>(fname_owned.characters()),
            fname_owned.length(),
            &mod_ptr,
            &err_bits)) {
        return err_res(decode_val(err_bits));
    }
    auto mod = GC::Ref<JS::Module> { JS::EmbeddingABI::cell_ref_from_abi<JS::Module>(reinterpret_cast<JSModule*>(mod_ptr)) };
    vm->state->modules.set(fname_owned, mod.ptr());
    *out_module = new EnoModuleHandle { GC::make_root(mod) };
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_parse_builtin_esm_module(
    EnoVm* vm,
    char const* specifier,
    size_t specifier_len,
    EnoJsValue exports_obj_raw,
    char const* code,
    size_t code_len,
    EnoModuleHandle** out_module)
{
    if (!vm || !out_module)
        return err_res(JS::js_undefined());
    auto exports_val = decode_val(exports_obj_raw);
    if (!exports_val.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Builtin module exports must be an object");
    AK::ByteString spec_str { AK::StringView { specifier ? specifier : "", specifier_len } };
    auto virtual_name = AK::ByteString::formatted("eno-builtin:{}", spec_str);
    void* mod_ptr = nullptr;
    uint8_t* err_ptr = nullptr;
    size_t err_len = 0;
    if (!eno_shim_parse_source_text_module(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            reinterpret_cast<uint8_t const*>(code ? code : ""),
            code ? code_len : 0,
            reinterpret_cast<uint8_t const*>(virtual_name.characters()),
            virtual_name.length(),
            reinterpret_cast<uint8_t const*>(virtual_name.characters()),
            virtual_name.length(),
            &mod_ptr,
            &err_ptr,
            &err_len)) {
        EnoJsValue err = make_err_val(
            vm,
            ENO_ERR_SYNTAX,
            reinterpret_cast<char const*>(err_ptr ? err_ptr : reinterpret_cast<uint8_t const*>("Builtin ESM syntax error")),
            (err_ptr && err_len) ? err_len : 24);
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return EnoResult { false, err };
    }
    auto mod = GC::Ref<JS::Module> { JS::EmbeddingABI::cell_ref_from_abi<JS::Module>(reinterpret_cast<JSModule*>(mod_ptr)) };
    vm->state->builtin_exports.set(spec_str, &exports_val.as_object());
    vm->state->builtin_module_specifiers.set(bit_cast<FlatPtr>(mod.ptr()), spec_str);
    vm->state->module_filenames.set(bit_cast<FlatPtr>(mod.ptr()), virtual_name);
    vm->state->modules.set(virtual_name, mod.ptr());
    *out_module = new EnoModuleHandle { GC::make_root(mod) };
    return ok_res(JS::js_undefined());
}

bool eno_js_get_cached_module(EnoVm* vm, char const* key, size_t key_len, EnoModuleHandle** out_module)
{
    if (!vm || !key || !out_module)
        return false;
    AK::ByteString k { AK::StringView { key, key_len } };
    if (auto found = vm->state->modules.get(k); found.has_value() && *found) {
        *out_module = new EnoModuleHandle { GC::make_root(GC::Ref<JS::Module> { **found }) };
        return true;
    }
    return false;
}

EnoResult eno_js_module_run(EnoVm* vm, EnoModuleHandle* module)
{
    if (!vm || !module)
        return err_res(JS::js_undefined());
    uint64_t load_promise_bits = 0;
    eno_shim_module_load_link_eval(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::cell_to_abi<JSModule>(*module->module),
        &load_promise_bits);
    uint64_t res_bits = 0;
    int32_t st = eno_shim_promise_state(load_promise_bits, &res_bits);
    if (st == 0) {
        struct WaitCtx {
            EnoJsValue promise_bits;
            GC::Root<JS::Cell> root;
        };
        auto p_val = decode_val(load_promise_bits);
        WaitCtx wctx { load_promise_bits, p_val.is_cell() ? GC::make_root(&p_val.as_cell()) : GC::Root<JS::Cell> {} };
        auto check = [](void* ctx) -> bool {
            auto* w = static_cast<WaitCtx*>(ctx);
            return eno_shim_promise_state(w->promise_bits, nullptr) != 0;
        };
        eno_spin_event_loop_cb(vm, JS::EmbeddingABI::vm_to_abi(*vm->vm), check, &wctx);
        st = eno_shim_promise_state(wctx.promise_bits, &res_bits);
    }
    if (st == 2) {
        auto p_val = decode_val(load_promise_bits);
        if (p_val.is_object())
            eno_shim_promise_set_is_handled(JS::EmbeddingABI::object_to_abi(p_val.as_object()));
        return EnoResult { false, res_bits };
    }
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_module_link_and_eval(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::cell_to_abi<JSModule>(*module->module),
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_module_get_export(EnoVm* vm, EnoModuleHandle* module, char const* name, size_t name_len)
{
    if (!vm || !module)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t val_bits = 0;
    eno_shim_module_get_export(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::cell_to_abi<JSModule>(*module->module),
        reinterpret_cast<uint8_t const*>(name ? name : ""),
        name ? name_len : 0,
        &is_err,
        &val_bits);
    return is_err ? err_res(decode_val(val_bits)) : ok_res(decode_val(val_bits));
}

EnoResult eno_js_module_namespace(
    EnoVm* vm,
    EnoModuleHandle* module,
    char const* const* keys,
    size_t const* key_lens,
    size_t key_count)
{
    if (!vm || !module)
        return err_res(JS::js_undefined());
    auto obj = JS::Object::create(*vm->realm, nullptr);
    for (size_t i = 0; i < key_count; ++i) {
        auto val_res = eno_js_module_get_export(vm, module, keys[i], key_lens[i]);
        if (!val_res.ok)
            return val_res;
        obj->define_direct_property(key_from_raw(keys[i], key_lens[i]), decode_val(val_res.value), JS::default_attributes);
    }
    return ok_res(JS::Value { obj.ptr() });
}

void eno_js_module_destroy(EnoModuleHandle* module)
{
    delete module;
}

void eno_js_drain_microtasks(EnoVm* vm)
{
    if (!vm || vm->draining_microtasks)
        return;
    vm->draining_microtasks = true;
    eno_shim_drain_promise_jobs(JS::EmbeddingABI::vm_to_abi(*vm->vm));
    vm->draining_microtasks = false;
    eno_js_drain_finalizers(vm);
}

uint64_t eno_js_get_async_context_id(EnoVm* vm)
{
    return vm ? vm->current_async_context_id : 0;
}

void eno_js_set_async_context_id(EnoVm* vm, uint64_t id)
{
    if (vm)
        vm->current_async_context_id = id;
}

bool eno_js_has_pending_microtasks(EnoVm* vm)
{
    return vm && !js_vm_default_host_promise_job_queue_is_empty(JS::EmbeddingABI::vm_to_abi(*vm->vm));
}

size_t eno_js_take_unhandled_rejections(EnoVm* vm, EnoRootHandle*** out_promises)
{
    if (!vm || !out_promises)
        return 0;
    *out_promises = nullptr;
    size_t count = vm->state->unhandled_rejections.size();
    if (count == 0)
        return 0;
    auto** arr = static_cast<EnoRootHandle**>(std::malloc(sizeof(EnoRootHandle*) * count));
    if (!arr)
        return 0;
    size_t valid = 0;
    for (auto const& promise : vm->state->unhandled_rejections) {
        if (!eno_shim_promise_is_handled(JS::EmbeddingABI::object_to_abi(*promise))) {
            arr[valid++] = new EnoRootHandle {
                true,
                GC::make_root(reinterpret_cast<JS::Cell*>(promise.ptr())),
                encode_val(JS::Value(promise.ptr())),
            };
        }
    }
    vm->state->unhandled_rejections.clear();
    if (valid == 0) {
        std::free(arr);
        return 0;
    }
    *out_promises = arr;
    return valid;
}

void eno_js_root_array_free(EnoRootHandle** ptr, size_t count)
{
    if (!ptr)
        return;
    for (size_t i = 0; i < count; ++i)
        delete ptr[i];
    std::free(ptr);
}

EnoRootHandle* eno_js_root_create(EnoJsValue val)
{
    auto v = decode_val(val);
    if (v.is_cell())
        return new EnoRootHandle { true, GC::make_root(&v.as_cell()), val };
    return new EnoRootHandle { false, {}, val };
}

EnoJsValue eno_js_root_value(EnoRootHandle* root)
{
    if (!root)
        return eno_js_undefined();
    return root->raw;
}

void eno_js_root_destroy(EnoRootHandle* root)
{
    delete root;
}

void eno_js_drain_finalizers(EnoVm* vm)
{
    if (!vm || !vm->liveness->alive || !vm->callbacks.finalize_fn)
        return;
    while (!vm->pending_finalizers.is_empty()) {
        auto id = vm->pending_finalizers.take_first();
        vm->callbacks.finalize_fn(vm->callbacks.host_ctx, id);
    }
}

EnoWeakHandle* eno_js_weak_create(EnoJsValue val)
{
    auto v = decode_val(val);
    if (v.is_cell()) {
        return new EnoWeakHandle { true, GC::Weak<GC::Cell> { &v.as_cell() }, val };
    }
    return new EnoWeakHandle { false, nullptr, val };
}

bool eno_js_weak_get(EnoWeakHandle* weak, EnoJsValue* out_val)
{
    if (!weak || !out_val)
        return false;
    if (!weak->is_cell) {
        *out_val = weak->value_raw;
        return true;
    }
    if (!weak->cell.ptr()) {
        *out_val = eno_js_undefined();
        return false;
    }
    *out_val = weak->value_raw;
    return true;
}

void eno_js_weak_destroy(EnoWeakHandle* weak)
{
    delete weak;
}

EnoResult eno_js_object_attach_finalizer(
    EnoVm* vm,
    EnoJsValue obj_raw,
    uint64_t finalizer_id,
    EnoFinalizerHandle** out_fin)
{
    if (out_fin)
        *out_fin = nullptr;
    if (!vm)
        return err_res(JS::js_undefined());
    auto obj_val = decode_val(obj_raw);
    if (!obj_val.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    auto sym = ensure_private_sym(vm, 4);
    if (!sym.is_symbol())
        return err_msg_res(vm, ENO_ERR_ERROR, "Failed creating finalizer symbol");

    auto flag = AK::make_ref_counted<EnoFinalizerFlag>();
    auto cell = vm->vm->heap().allocate<EnoFinalizerCell>(vm, vm->liveness, flag, finalizer_id);
    auto holder_bits = eno_shim_host_function_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        &ENO_FIN_HOST_CLASS,
        nullptr,
        0,
        0,
        true,
        cell.ptr());

    auto existing_res = eno_js_object_get_val(vm, obj_raw, encode_val(sym));
    EnoJsValue arr_val = 0;
    if (existing_res.ok && eno_js_value_kind(existing_res.value) == ENO_VAL_ARRAY) {
        arr_val = existing_res.value;
    } else {
        arr_val = eno_shim_array_create(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            nullptr,
            0);
        eno_js_object_define_prop_val(
            vm, obj_raw, encode_val(sym),
            true, arr_val, false, 0, false, 0,
            false, false, false);
    }
    bool ok_len = false;
    size_t idx = eno_js_array_length(vm, arr_val, &ok_len);
    (void)eno_js_object_set_index(vm, arr_val, static_cast<uint32_t>(ok_len ? idx : 0), holder_bits);

    if (out_fin)
        *out_fin = new EnoFinalizerHandle { move(flag) };
    return ok_res(JS::js_undefined());
}

void eno_js_finalizer_disarm(EnoFinalizerHandle* fin)
{
    if (fin)
        fin->flag->disarmed = true;
}

void eno_js_finalizer_handle_destroy(EnoFinalizerHandle* fin)
{
    delete fin;
}

EnoResult eno_js_external_create(EnoVm* vm, uint64_t slot_id, EnoFinalizerHandle** out_fin)
{
    if (out_fin)
        *out_fin = nullptr;
    if (!vm)
        return err_res(JS::js_undefined());
    auto obj = JS::Object::create(*vm->realm, nullptr);
    auto set_res = eno_js_object_set_private_slot(vm, encode_val(JS::Value { obj.ptr() }), 0, slot_id);
    if (!set_res.ok)
        return set_res;
    auto fin_res = eno_js_object_attach_finalizer(vm, encode_val(JS::Value { obj.ptr() }), slot_id, out_fin);
    if (!fin_res.ok)
        return fin_res;
    return ok_res(JS::Value { obj.ptr() });
}

bool eno_js_external_get_slot(EnoVm* vm, EnoJsValue val, uint64_t* out_slot_id)
{
    return eno_js_object_get_private_slot(vm, val, 0, out_slot_id);
}

EnoResult eno_js_object_set_private_slot(EnoVm* vm, EnoJsValue obj_raw, uint8_t slot_kind, uint64_t val)
{
    if (!vm || slot_kind >= 4)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj_raw);
    if (!target.is_object())
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected object");
    auto sym = ensure_private_sym(vm, slot_kind);
    if (!sym.is_symbol())
        return err_msg_res(vm, ENO_ERR_ERROR, "Symbol allocation failed");
    auto bi = eno_js_bigint_from_u64(vm, val);
    return eno_js_object_define_prop_val(
        vm, obj_raw, encode_val(sym),
        true, bi, false, 0, false, 0,
        false, false, false);
}

bool eno_js_object_get_private_slot(EnoVm* vm, EnoJsValue obj_raw, uint8_t slot_kind, uint64_t* out_val)
{
    if (!vm || slot_kind >= 4)
        return false;
    auto target = decode_val(obj_raw);
    if (!target.is_object())
        return false;
    auto sym = vm->state ? vm->state->private_syms[slot_kind] : JS::js_undefined();
    if (!sym.is_symbol())
        return false;
    bool has = false;
    auto has_res = eno_js_object_has_own_val(vm, obj_raw, encode_val(sym), &has);
    if (!has_res.ok || !has)
        return false;
    auto v_res = eno_js_object_get_val(vm, obj_raw, encode_val(sym));
    if (!v_res.ok || !decode_val(v_res.value).is_bigint())
        return false;
    if (out_val) {
        size_t wc = 1;
        uint64_t w = 0;
        if (!eno_shim_bigint_to_words(v_res.value, nullptr, &wc, &w))
            return false;
        *out_val = wc > 0 ? w : 0;
    }
    return true;
}

bool eno_js_object_clear_private_slot(EnoVm* vm, EnoJsValue obj_raw, uint8_t slot_kind)
{
    if (!vm || slot_kind >= 4)
        return false;
    auto target = decode_val(obj_raw);
    if (!target.is_object())
        return false;
    auto sym = vm->state ? vm->state->private_syms[slot_kind] : JS::js_undefined();
    if (!sym.is_symbol())
        return false;
    bool out = false;
    auto res = eno_js_object_delete_val(vm, obj_raw, encode_val(sym), &out);
    return res.ok && out;
}

int32_t eno_js_buffer_info(
    EnoJsValue v,
    uint8_t** out_ptr,
    size_t* out_byte_len,
    int32_t* out_ta_kind,
    EnoJsValue* out_ab,
    size_t* out_byte_offset)
{
    return eno_shim_buffer_info(v, out_ptr, out_byte_len, out_ta_kind, out_ab, out_byte_offset);
}

EnoResult eno_js_arraybuffer_create(EnoVm* vm, size_t byte_length, uint8_t** out_ptr)
{
    if (out_ptr)
        *out_ptr = nullptr;
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_arraybuffer_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        byte_length,
        nullptr,
        0,
        out_ptr,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_arraybuffer_detach(EnoVm* vm, EnoJsValue ab_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_arraybuffer_detach(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        ab_raw,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

bool eno_js_arraybuffer_is_detached(EnoJsValue ab_raw)
{
    return eno_shim_arraybuffer_is_detached(ab_raw);
}

EnoResult eno_js_typedarray_create(
    EnoVm* vm,
    int32_t ta_kind,
    size_t length,
    EnoJsValue ab_raw,
    size_t byte_offset)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_typedarray_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        ta_kind,
        length,
        ab_raw,
        byte_offset,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

bool eno_js_is_dataview(EnoJsValue v)
{
    return eno_shim_is_dataview(v);
}

EnoResult eno_js_dataview_create(EnoVm* vm, size_t byte_length, EnoJsValue ab_raw, size_t byte_offset)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_dataview_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        byte_length,
        ab_raw,
        byte_offset,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_date_create(EnoVm* vm, double time_ms)
{
    if (!vm)
        return err_res(JS::js_undefined());
    return EnoResult {
        true,
        eno_shim_date_create(
            JS::EmbeddingABI::vm_to_abi(*vm->vm),
            JS::EmbeddingABI::realm_to_abi(*vm->realm),
            time_ms),
    };
}

bool eno_js_is_date(EnoJsValue v)
{
    return eno_shim_is_date(v);
}

bool eno_js_date_value(EnoJsValue v, double* out_time)
{
    return eno_shim_date_value(v, out_time);
}

EnoResult eno_js_bigint_from_words(
    EnoVm* vm,
    bool is_negative,
    size_t word_count,
    uint64_t const* words)
{
    if (!vm)
        return err_res(JS::js_undefined());
    return EnoResult {
        true,
        eno_shim_bigint_from_words(JS::EmbeddingABI::vm_to_abi(*vm->vm), is_negative, word_count, words),
    };
}

bool eno_js_bigint_to_words(
    EnoJsValue v,
    bool* out_is_negative,
    size_t* inout_word_count,
    uint64_t* out_words)
{
    return eno_shim_bigint_to_words(v, out_is_negative, inout_word_count, out_words);
}

bool eno_js_strict_equals(EnoJsValue lhs_raw, EnoJsValue rhs_raw)
{
    return eno_shim_strict_equals(lhs_raw, rhs_raw);
}

EnoJsValue eno_js_get_new_target(EnoVm* vm)
{
    if (!vm || vm->current_new_target == 0)
        return eno_js_undefined();
    return vm->current_new_target;
}

EnoResult eno_js_object_get_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_op_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        0,
        obj,
        key_val,
        0,
        nullptr,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_set_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, EnoJsValue val)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_op_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        1,
        obj,
        key_val,
        val,
        nullptr,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_has_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_op_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        2,
        obj,
        key_val,
        0,
        out,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_has_own_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_op_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        3,
        obj,
        key_val,
        0,
        out,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_delete_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_op_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        4,
        obj,
        key_val,
        0,
        out,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_define_prop_val(
    EnoVm* vm,
    EnoJsValue obj,
    EnoJsValue key_val,
    bool has_value,
    EnoJsValue value,
    bool has_getter,
    EnoJsValue getter,
    bool has_setter,
    EnoJsValue setter,
    bool writable,
    bool enumerable,
    bool configurable)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_define_prop_val(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        key_val,
        has_value,
        value,
        has_getter,
        getter,
        has_setter,
        setter,
        writable,
        enumerable,
        configurable,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_set_integrity(EnoVm* vm, EnoJsValue obj, bool sealed)
{
    if (!vm)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_set_integrity(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        sealed,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

EnoResult eno_js_object_get_all_property_names(
    EnoVm* vm,
    EnoJsValue obj,
    bool own_only,
    uint32_t filter,
    bool numbers_to_strings)
{
    if (!vm)
        return err_res(JS::js_undefined());
    uint64_t syms[5];
    size_t syms_len = 0;
    collect_private_syms(vm, syms, &syms_len);
    bool is_err = false;
    uint64_t out_bits = 0;
    eno_shim_object_get_all_property_names(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        obj,
        syms,
        syms_len,
        own_only,
        filter,
        numbers_to_strings,
        &is_err,
        &out_bits);
    return EnoResult { !is_err, out_bits };
}

class EnoWasmOwnerCell final : public GC::Cell {
    GC_CELL(EnoWasmOwnerCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoWasmOwnerCell);

public:
    explicit EnoWasmOwnerCell(void* wasm_cell)
        : m_wasm_cell(wasm_cell)
    {
    }
    virtual ~EnoWasmOwnerCell() override = default;

    virtual void visit_edges(Visitor& visitor) override
    {
        Cell::visit_edges(visitor);
        if (m_wasm_cell)
            visitor.visit(reinterpret_cast<GC::Cell*>(m_wasm_cell));
    }

private:
    void* m_wasm_cell { nullptr };
};

GC_DEFINE_ALLOCATOR(EnoWasmOwnerCell);

class EnoWasmBoxCell final : public GC::Cell {
    GC_CELL(EnoWasmBoxCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoWasmBoxCell);

public:
    explicit EnoWasmBoxCell(JS::Value value)
        : m_value(value)
    {
    }
    virtual ~EnoWasmBoxCell() override = default;

    virtual void visit_edges(Visitor& visitor) override
    {
        Cell::visit_edges(visitor);
        if (m_value.is_cell())
            visitor.visit(&m_value.as_cell());
    }

    JS::Value value() const { return m_value; }

private:
    JS::Value m_value;
};

GC_DEFINE_ALLOCATOR(EnoWasmBoxCell);

static JSCompletion eno_wasm_owner_call(JSObject*, JSVM*)
{
    return JSCompletion { JS::js_undefined().encoded(), JS_COMPLETION_NORMAL };
}

static constexpr JSHostFunctionHooks ENO_WASM_OWNER_HOOKS {
    .call = eno_wasm_owner_call,
    .construct = nullptr,
    .finalize = nullptr,
};

static JSHostClass const ENO_WASM_OWNER_CLASS {
    .kind = JS_HOST_CLASS_FUNCTION,
    .flags = 0,
    .name = "WasmOwner",
    .name_length = 9,
    .parent = nullptr,
    .hooks = &ENO_WASM_OWNER_HOOKS,
    .user_data = nullptr,
};

void* eno_js_vm_get_gc_heap(EnoVm* vm)
{
    if (!vm)
        return nullptr;
    return static_cast<void*>(&vm->vm->heap());
}

EnoResult eno_js_wasm_owner_create(EnoVm* vm, void* wasm_cell)
{
    if (!vm || !vm->realm)
        return err_res(JS::js_undefined());
    auto owner_cell = vm->vm->heap().allocate<EnoWasmOwnerCell>(wasm_cell);
    auto holder_bits = eno_shim_host_function_create(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        &ENO_WASM_OWNER_CLASS,
        nullptr,
        0,
        0,
        false,
        owner_cell.ptr());
    return EnoResult { true, holder_bits };
}

EnoResult eno_js_arraybuffer_from_external_storage(
    EnoVm* vm,
    EnoJsValue owner_cell_val,
    uint64_t handle_bits,
    size_t fixed_byte_len)
{
    if (!vm || !vm->realm)
        return err_res(JS::js_undefined());
    if (handle_bits == 0)
        return err_msg_res(vm, ENO_ERR_ERROR, "Null primitive storage handle");
    JSHostClass const* hc = nullptr;
    void* owner_cell = nullptr;
    if (!eno_shim_host_function_info(owner_cell_val, &hc, &owner_cell))
        return err_msg_res(vm, ENO_ERR_TYPE, "Expected Wasm owner cell");
    if (hc != &ENO_WASM_OWNER_CLASS)
        return err_msg_res(vm, ENO_ERR_TYPE, "Invalid Wasm owner cell");
    if (!owner_cell)
        return err_msg_res(vm, ENO_ERR_TYPE, "Missing Wasm owner cell");

    auto ab_bits = eno_shim_arraybuffer_from_external(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::realm_to_abi(*vm->realm),
        owner_cell,
        static_cast<u32>(handle_bits & 0xFFFFFFFFu),
        static_cast<u32>(handle_bits >> 32),
        fixed_byte_len);
    return EnoResult { true, ab_bits };
}

void eno_js_gc_visitor_visit_val(void* visitor_ptr, EnoJsValue val_raw)
{
    if (!visitor_ptr)
        return;
    auto val = decode_val(val_raw);
    if (val.is_cell())
        reinterpret_cast<GC::Cell::Visitor*>(visitor_ptr)->visit(&val.as_cell());
}

uint64_t eno_js_wasm_box_value(EnoVm* vm, EnoJsValue val_raw)
{
    if (!vm)
        return 0;
    auto cell = vm->vm->heap().allocate<EnoWasmBoxCell>(decode_val(val_raw));
    return static_cast<uint64_t>(reinterpret_cast<uintptr_t>(cell.ptr())) | 0b10ULL;
}

EnoJsValue eno_js_wasm_unbox_value(uint64_t host_ref)
{
    uintptr_t ptr = static_cast<uintptr_t>(host_ref & ~0b11ULL);
    if (!ptr)
        return encode_val(JS::js_undefined());
    return encode_val(reinterpret_cast<EnoWasmBoxCell*>(ptr)->value());
}
