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
#include <LibGC/PrimitiveStorage.h>
#include <LibGC/Root.h>
#include <LibGC/Weak.h>
#include <LibJS/CyclicModule.h>
#include <LibJS/EmbeddingABIConversions.h>
#include <LibJS/Module.h>
#include <LibJS/ParserError.h>
#include <LibJS/Runtime/AbstractOperations.h>
#include <LibJS/Runtime/Array.h>
#include <LibJS/Runtime/ArrayBuffer.h>
#include <LibJS/Runtime/BigInt.h>
#include <LibJS/Runtime/Completion.h>
#include <LibJS/Runtime/DataView.h>
#include <LibJS/Runtime/Date.h>
#include <LibJS/Runtime/Error.h>
#include <LibJS/Runtime/ErrorData.h>
#include <LibJS/Runtime/ExecutionContext.h>
#include <LibJS/Runtime/FunctionObject.h>
#include <LibJS/Runtime/GlobalObject.h>
#include <LibJS/Runtime/HostFunction.h>
#include <LibJS/Runtime/Intrinsics.h>
#include <LibJS/Runtime/JSONObject.h>
#include <LibJS/Runtime/JobCallback.h>
#include <LibJS/Runtime/Object.h>
#include <LibJS/Runtime/PrimitiveString.h>
#include <LibJS/Runtime/Promise.h>
#include <LibJS/Runtime/PromiseCapability.h>
#include <LibJS/Runtime/PromiseConstructor.h>
#include <LibJS/Runtime/PromiseJob.h>
#include <LibJS/Runtime/PropertyAttributes.h>
#include <LibJS/Runtime/PropertyDescriptor.h>
#include <LibJS/Runtime/PropertyKey.h>
#include <LibJS/Runtime/Realm.h>
#include <LibJS/Runtime/Symbol.h>
#include <LibJS/Runtime/TypedArray.h>
#include <LibJS/Runtime/VM.h>
#include <LibJS/Runtime/Value.h>
#include <LibJS/Runtime/ValueInlines.h>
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
void eno_shim_promise_set_is_handled(void* promise_obj_ptr);
void eno_shim_module_get_export(
    void* vm_ptr,
    void* module_ptr,
    uint8_t const* name_ptr,
    size_t name_len,
    bool* out_is_err,
    uint64_t* out_val_bits);
}

struct EnoRootHandle {
    GC::Root<JS::Value> value;
};

struct EnoPromiseCapHandle {
    GC::Root<JS::PromiseCapability> capability;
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

inline void write_eno_string(AK::ByteString const& bytes, EnoString* out)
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

inline void write_eno_utf16_as_utf8(AK::Utf16String const& utf16, EnoString* out)
{
    write_eno_string(utf16.to_byte_string(), out);
}

class EnoStateCell final : public GC::Cell {
    GC_CELL(EnoStateCell, GC::Cell);
    GC_DECLARE_ALLOCATOR(EnoStateCell);

public:
    virtual ~EnoStateCell() override = default;

    virtual void visit_edges(Visitor& visitor) override
    {
        Base::visit_edges(visitor);
        for (auto& job : pending_jobs)
            job.visit_edges(visitor);
        for (auto& promise : unhandled_rejections)
            visitor.visit(promise);
        for (auto& entry : builtin_exports)
            visitor.visit(entry.value);
        for (auto& entry : modules)
            visitor.visit(entry.value);
        for (auto& sym : private_syms)
            visitor.visit(sym);
    }

    AK::Vector<JS::PromiseJob> pending_jobs;
    AK::Vector<uint64_t> pending_job_ctx_ids;
    AK::Vector<GC::Ptr<JS::Promise>> unhandled_rejections;
    AK::HashMap<FlatPtr, AK::ByteString> module_filenames;
    AK::HashMap<FlatPtr, AK::ByteString> script_filenames;
    AK::HashMap<FlatPtr, AK::ByteString> builtin_module_specifiers;
    AK::HashMap<AK::ByteString, GC::Ptr<JS::Object>> builtin_exports;
    AK::HashMap<AK::ByteString, GC::Ptr<JS::Module>> modules;
    GC::Ptr<JS::Symbol> private_syms[5] { nullptr, nullptr, nullptr, nullptr, nullptr };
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

GC::Ptr<JS::Symbol> ensure_private_sym(EnoVm* vm, uint8_t idx)
{
    if (!vm || !vm->state || idx >= 5)
        return nullptr;
    if (vm->state->private_syms[idx])
        return vm->state->private_syms[idx];
    auto sym_ctor_res = vm->realm->global_object().get("Symbol"_utf16_fly_string);
    if (sym_ctor_res.is_error())
        return nullptr;
    static char const* const names[5] = {
        "eno.napi.external",
        "eno.napi.wrap",
        "eno.napi.tag_lo",
        "eno.napi.tag_hi",
        "eno.napi.finalizers",
    };
    auto desc = JS::PrimitiveString::create(*vm->vm, utf16_from_raw(names[idx], std::strlen(names[idx])));
    auto sym_res = JS::call(*vm->vm, sym_ctor_res.release_value(), JS::js_undefined(), desc);
    if (sym_res.is_error())
        return nullptr;
    auto sv = sym_res.release_value();
    if (!sv.is_symbol())
        return nullptr;
    vm->state->private_syms[idx] = &sv.as_symbol();
    return vm->state->private_syms[idx];
}

bool is_internal_private_symbol(EnoVm* vm, JS::Value key_val)
{
    if (!vm || !vm->state || !key_val.is_symbol())
        return false;
    auto const* ptr = &key_val.as_symbol();
    for (auto const& sym : vm->state->private_syms) {
        if (sym.ptr() == ptr)
            return true;
    }
    return false;
}

EnoCallbackCell::~EnoCallbackCell()
{
    if (m_liveness->alive && m_owner && m_owner->callbacks.drop_fn)
        m_owner->callbacks.drop_fn(m_owner->callbacks.host_ctx, m_fn_id);
}

void eno_spin_event_loop_cb(void* data, JSVM*, JSGoalCondition goal_condition, void* goal_ctx)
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
                auto keys_res = bag->internal_own_property_keys();
                if (!keys_res.is_error()) {
                    for (auto const& k_val : keys_res.value()) {
                        if (!k_val.is_string())
                            continue;
                        auto key_res = JS::PropertyKey::from_value(*wrapper->vm, k_val);
                        if (key_res.is_error())
                            continue;
                        auto val_res = bag->get(key_res.value());
                        if (!val_res.is_error()) {
                            auto key_utf8 = k_val.as_string().utf16_string().to_byte_string();
                            append(
                                sink_ctx,
                                reinterpret_cast<uint8_t const*>(key_utf8.characters()),
                                key_utf8.length(),
                                encode_val(val_res.release_value()));
                        }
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
            encode_val(JS::Value { JS::PrimitiveString::create(*wrapper->vm, utf16_from_raw(url_str.characters(), url_str.length())) }));
        append(
            sink_ctx,
            reinterpret_cast<uint8_t const*>(k_filename),
            sizeof(k_filename) - 1,
            encode_val(JS::Value { JS::PrimitiveString::create(*wrapper->vm, utf16_from_raw(filename->characters(), filename->length())) }));
        auto slash = filename->find_last('/');
        auto dir = slash.has_value() ? filename->substring_view(0, *slash == 0 ? 1 : *slash) : "."sv;
        append(
            sink_ctx,
            reinterpret_cast<uint8_t const*>(k_dirname),
            sizeof(k_dirname) - 1,
            encode_val(JS::Value { JS::PrimitiveString::create(*wrapper->vm, utf16_from_raw(dir.characters_without_null_termination(), dir.length())) }));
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
            *out_err_val_bits = encode_val(JS::Error::create(*wrapper->realm, "No module loader registered"_utf16));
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
        JS::Value err_val = !res.ok
            ? decode_val(res.value)
            : JS::Error::create(*wrapper->realm, "Module resolution failed"_utf16);
        if (out_err_val_bits)
            *out_err_val_bits = encode_val(err_val);
        return false;
    }

    if (out_module_ptr)
        *out_module_ptr = JS::EmbeddingABI::module_to_abi(*loaded_module->module);
    eno_js_module_destroy(loaded_module);
    return true;
}

JSCompletion eno_host_fn_call(JSObject* function, JSVM*)
{
    auto& fn = static_cast<JS::HostFunction&>(*reinterpret_cast<JS::Object*>(function));
    auto cell = fn.host_data();
    auto* cb = static_cast<EnoCallbackCell*>(cell.ptr());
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
        encode_val(vm.this_value()),
        args.data(),
        args.size());
    owner->current_new_target = prev_nt;

    return JSCompletion { res.value, res.ok ? static_cast<uint8_t>(JS_COMPLETION_NORMAL) : static_cast<uint8_t>(JS_COMPLETION_THROW) };
}

JSCompletion eno_host_fn_construct(JSObject* function, JSVM*, JSObject* new_target)
{
    auto& fn = static_cast<JS::HostFunction&>(*reinterpret_cast<JS::Object*>(function));
    auto cell = fn.host_data();
    auto* cb = static_cast<EnoCallbackCell*>(cell.ptr());
    auto& vm = JS::VM::the();

    if (!cb || !cb->owner() || !cb->owner()->callbacks.call_fn)
        return JSCompletion { encode_val(JS::Error::create(*vm.current_realm(), "Invalid constructor"_utf16)), JS_COMPLETION_THROW };

    auto* owner = cb->owner();
    auto& realm = *vm.current_realm();
    GC::Ptr<JS::Object> proto;
    if (new_target) {
        auto* nt = reinterpret_cast<JS::Object*>(new_target);
        auto proto_or_err = nt->get(vm.names.prototype);
        if (!proto_or_err.is_error()) {
            auto proto_val = proto_or_err.release_value();
            if (proto_val.is_object())
                proto = proto_val.as_object();
        }
    }
    if (!proto)
        proto = realm.intrinsics().object_prototype();

    auto instance = JS::Object::create(realm, proto);
    size_t argc = vm.argument_count();
    AK::Vector<EnoJsValue, 8> args;
    args.ensure_capacity(argc);
    for (size_t i = 0; i < argc; ++i)
        args.unchecked_append(encode_val(vm.argument(i)));

    auto prev_nt = owner->current_new_target;
    owner->current_new_target = new_target
        ? encode_val(JS::Value { reinterpret_cast<JS::Object*>(new_target) })
        : eno_js_undefined();
    auto res = owner->callbacks.call_fn(
        owner->callbacks.host_ctx,
        cb->fn_id(),
        encode_val(JS::Value { instance.ptr() }),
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
    auto realm = GC::make_root(vm->current_realm());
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

    JSAgent agent {
        .can_block = true,
        .spin_event_loop_until = eno_spin_event_loop_cb,
        .data = wrapper,
    };
    js_vm_set_agent(JS::EmbeddingABI::vm_to_abi(*wrapper->vm), &agent);

    wrapper->vm->host_enqueue_promise_job = [wrapper](JS::PromiseJob job, GC::Ptr<JS::Realm>) {
        wrapper->state->pending_jobs.append(move(job));
        wrapper->state->pending_job_ctx_ids.append(wrapper->current_async_context_id);
    };

    wrapper->vm->host_make_job_callback = [wrapper](JS::FunctionObject& function_object) -> GC::Ref<JS::JobCallback> {
        GC::Ptr<GC::Cell> custom;
        if (wrapper->current_async_context_id != 0)
            custom = wrapper->vm->heap().allocate<EnoAsyncCtxCell>(wrapper->current_async_context_id);
        return JS::JobCallback::create(*wrapper->vm, function_object, custom);
    };

    wrapper->vm->host_call_job_callback = [wrapper](JS::JobCallback& job_callback, JS::Value this_value, AK::ReadonlySpan<JS::Value> arguments) -> JS::ThrowCompletionOr<JS::Value> {
        uint64_t prev_ctx = wrapper->current_async_context_id;
        uint64_t target_ctx = 0;
        if (auto custom = job_callback.custom_data())
            target_ctx = static_cast<EnoAsyncCtxCell const*>(custom.ptr())->ctx_id();
        wrapper->current_async_context_id = target_ctx;
        auto res = JS::call(*wrapper->vm, job_callback.callback(), this_value, arguments);
        wrapper->current_async_context_id = prev_ctx;
        return res;
    };

    wrapper->vm->host_promise_job_queue_is_empty = [wrapper]() -> bool {
        return wrapper->state->pending_jobs.is_empty();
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
    js_vm_set_agent(JS::EmbeddingABI::vm_to_abi(*wrapper->vm), nullptr);
    wrapper->state->pending_jobs.clear();
    wrapper->state->pending_job_ctx_ids.clear();
    wrapper->state->unhandled_rejections.clear();
    wrapper->state->builtin_exports.clear();
    wrapper->state->modules.clear();
    wrapper->state = nullptr;
    wrapper->realm = nullptr;
    while (!wrapper->vm->execution_context_stack().is_empty())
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
    return encode_val(JS::Value { JS::PrimitiveString::create(*vm->vm, utf16_from_raw(utf8, len)) });
}

EnoJsValue eno_js_bigint_from_i64(EnoVm* vm, int64_t v)
{
    if (!vm)
        return eno_js_undefined();
    return encode_val(JS::Value { JS::BigInt::create_from_i64(*vm->vm, v) });
}

EnoJsValue eno_js_bigint_from_u64(EnoVm* vm, uint64_t v)
{
    if (!vm)
        return eno_js_undefined();
    return encode_val(JS::Value { JS::BigInt::create_from_u64(*vm->vm, v) });
}

EnoValueKind eno_js_value_kind(EnoJsValue raw)
{
    auto v = decode_val(raw);
    if (v.is_undefined())
        return ENO_VAL_UNDEFINED;
    if (v.is_null())
        return ENO_VAL_NULL;
    if (v.is_boolean())
        return ENO_VAL_BOOLEAN;
    if (v.is_int32())
        return ENO_VAL_INT32;
    if (v.is_double())
        return ENO_VAL_DOUBLE;
    if (v.is_string())
        return ENO_VAL_STRING;
    if (v.is_symbol())
        return ENO_VAL_SYMBOL;
    if (v.is_bigint())
        return ENO_VAL_BIGINT;
    if (v.is_object()) {
        auto& obj = v.as_object();
        if (obj.fast_is<JS::Array>())
            return ENO_VAL_ARRAY;
        if (obj.is_function())
            return ENO_VAL_FUNCTION;
        if (obj.fast_is<JS::Promise>())
            return ENO_VAL_PROMISE;
        if (obj.has_error_data())
            return ENO_VAL_ERROR;
        if (obj.fast_is<JS::ArrayBuffer>())
            return ENO_VAL_ARRAY_BUFFER;
        if (obj.fast_is<JS::TypedArrayBase>())
            return ENO_VAL_TYPED_ARRAY;
        return ENO_VAL_OBJECT;
    }
    return ENO_VAL_UNDEFINED;
}

uint64_t eno_js_value_raw_bits(EnoJsValue v)
{
    return v;
}

bool eno_js_to_bool(EnoJsValue v)
{
    return decode_val(v).to_boolean();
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
    auto res = decode_val(v).to_number(*vm->vm);
    if (res.is_error())
        return err_res(res.release_error().value());
    if (out)
        *out = res.value().as_double();
    return ok_res(res.value());
}

EnoResult eno_js_to_utf8(EnoVm* vm, EnoJsValue v, EnoString* out)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(v);
    if (val.is_string()) {
        write_eno_utf16_as_utf8(val.as_string().utf16_string(), out);
        return ok_res(val);
    }
    auto res = val.to_utf16_string(*vm->vm);
    if (res.is_error())
        return err_res(res.release_error().value());
    write_eno_utf16_as_utf8(res.value(), out);
    return ok_res(JS::js_undefined());
}

bool eno_js_string_to_utf8(EnoJsValue v, EnoString* out)
{
    auto val = decode_val(v);
    if (!val.is_string())
        return false;
    write_eno_utf16_as_utf8(val.as_string().utf16_string(), out);
    return true;
}

bool eno_js_value_describe(EnoJsValue v, EnoString* out)
{
    auto val = decode_val(v);
    if (val.is_symbol()) {
        write_eno_utf16_as_utf8(val.as_symbol().descriptive_string(), out);
        return true;
    }
    if (val.is_bigint()) {
        write_eno_utf16_as_utf8(val.as_bigint().to_utf16_string(), out);
        return true;
    }
    write_eno_utf16_as_utf8(val.to_utf16_string_without_side_effects(), out);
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
    auto buf_or_err = AK::ByteBuffer::copy(data, len);
    if (buf_or_err.is_error())
        return err_res(JS::Error::create(*vm->realm, "Out of memory"_utf16));
    auto ab = JS::ArrayBuffer::create(*vm->realm, buf_or_err.release_value());
    auto arr = JS::Uint8Array::create(*vm->realm, len, *ab);
    return ok_res(JS::Value { arr.ptr() });
}

EnoResult eno_js_array_buffer_from_bytes(EnoVm* vm, uint8_t const* data, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto buf_or_err = AK::ByteBuffer::copy(data, len);
    if (buf_or_err.is_error())
        return err_res(JS::Error::create(*vm->realm, "Out of memory"_utf16));
    auto ab = JS::ArrayBuffer::create(*vm->realm, buf_or_err.release_value());
    return ok_res(JS::Value { ab.ptr() });
}

bool eno_js_extract_bytes(EnoJsValue v, EnoBytes* out)
{
    if (!out)
        return false;
    out->ptr = nullptr;
    out->len = 0;

    auto val = decode_val(v);
    if (!val.is_object())
        return false;
    auto& obj = val.as_object();

    JS::ArrayBuffer* ab = nullptr;
    size_t offset = 0;
    size_t length = 0;

    if (obj.fast_is<JS::TypedArrayBase>()) {
        auto& ta = static_cast<JS::TypedArrayBase&>(obj);
        auto witness = JS::make_typed_array_with_buffer_witness_record(ta, JS::ArrayBuffer::Order::Unordered);
        if (JS::is_typed_array_out_of_bounds(witness))
            return false;
        ab = ta.viewed_array_buffer();
        offset = ta.byte_offset();
        length = JS::typed_array_byte_length(witness);
    } else if (obj.fast_is<JS::ArrayBuffer>()) {
        ab = &static_cast<JS::ArrayBuffer&>(obj);
        if (ab->is_detached())
            return false;
        offset = 0;
        length = ab->byte_length();
    } else if (obj.fast_is<JS::DataView>()) {
        auto& dv = static_cast<JS::DataView&>(obj);
        auto witness = JS::make_data_view_with_buffer_witness_record(dv, JS::ArrayBuffer::Order::Unordered);
        if (JS::is_view_out_of_bounds(witness))
            return false;
        ab = dv.viewed_array_buffer();
        offset = dv.byte_offset();
        length = JS::get_view_byte_length(witness);
    } else {
        return false;
    }

    if (!ab || ab->is_detached())
        return false;

    if (length == 0)
        return true;

    auto* buf = static_cast<uint8_t*>(std::malloc(length));
    if (!buf)
        return false;
    ab->copy_to(offset, AK::Bytes { buf, length });
    out->ptr = buf;
    out->len = length;
    return true;
}

bool eno_js_write_bytes(EnoJsValue v, size_t write_offset, uint8_t const* src, size_t len)
{
    auto val = decode_val(v);
    if (!val.is_object())
        return false;
    auto& obj = val.as_object();

    JS::ArrayBuffer* ab = nullptr;
    size_t base_offset = 0;
    size_t byte_len = 0;

    if (obj.fast_is<JS::TypedArrayBase>()) {
        auto& ta = static_cast<JS::TypedArrayBase&>(obj);
        auto witness = JS::make_typed_array_with_buffer_witness_record(ta, JS::ArrayBuffer::Order::Unordered);
        if (JS::is_typed_array_out_of_bounds(witness))
            return false;
        ab = ta.viewed_array_buffer();
        base_offset = ta.byte_offset();
        byte_len = JS::typed_array_byte_length(witness);
    } else if (obj.fast_is<JS::ArrayBuffer>()) {
        ab = &static_cast<JS::ArrayBuffer&>(obj);
        if (ab->is_detached())
            return false;
        byte_len = ab->byte_length();
    } else {
        return false;
    }

    if (!ab || ab->is_detached() || write_offset > byte_len || len > byte_len - write_offset)
        return false;
    if (len > 0 && src)
        ab->overwrite(base_offset + write_offset, src, len);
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
    auto obj = JS::Object::create(*vm->realm, vm->realm->intrinsics().object_prototype());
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
    GC::RootVector<JS::Value> values;
    values.ensure_capacity(len);
    for (size_t i = 0; i < len; ++i)
        values.unchecked_append(decode_val(items[i]));
    auto arr = JS::Array::create_from(*vm->realm, values);
    return ok_res(JS::Value { arr.ptr() });
}

size_t eno_js_array_length(EnoVm* vm, EnoJsValue arr, bool* ok)
{
    if (ok)
        *ok = false;
    if (!vm)
        return 0;
    auto val = decode_val(arr);
    if (!val.is_object())
        return 0;
    auto res = JS::length_of_array_like(*vm->vm, val.as_object());
    if (res.is_error())
        return 0;
    if (ok)
        *ok = true;
    return res.value();
}

EnoResult eno_js_object_get(EnoVm* vm, EnoJsValue obj, char const* key, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(obj);
    if (!val.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    return from_throw_completion(val.as_object().get(key_from_raw(key, len)));
}

EnoResult eno_js_object_get_index(EnoVm* vm, EnoJsValue obj, uint32_t idx)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(obj);
    if (!val.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    return from_throw_completion(val.as_object().get(JS::PropertyKey { idx }));
}

EnoResult eno_js_object_set(EnoVm* vm, EnoJsValue obj, char const* key, size_t len, EnoJsValue val_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto res = target.as_object().set(key_from_raw(key, len), decode_val(val_raw), JS::Object::ShouldThrowExceptions::Yes);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_set_index(EnoVm* vm, EnoJsValue obj, uint32_t idx, EnoJsValue val_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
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
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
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
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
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
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto res = target.as_object().enumerable_own_property_names(JS::Object::PropertyKind::Key);
    if (res.is_error())
        return err_res(res.release_error().value());
    auto keys = res.release_value();
    GC::RootVector<JS::Value> filtered;
    for (auto const& k : keys) {
        if (!is_internal_private_symbol(vm, k))
            filtered.append(k);
    }
    auto arr = JS::Array::create_from(*vm->realm, filtered);
    return ok_res(JS::Value { arr.ptr() });
}

EnoResult eno_js_object_own_keys(EnoVm* vm, EnoJsValue obj)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto res = target.as_object().internal_own_property_keys();
    if (res.is_error())
        return err_res(res.release_error().value());
    auto keys = res.release_value();
    GC::RootVector<JS::Value> filtered;
    for (auto const& k : keys) {
        if (!is_internal_private_symbol(vm, k))
            filtered.append(k);
    }
    auto arr = JS::Array::create_from(*vm->realm, filtered);
    return ok_res(JS::Value { arr.ptr() });
}

EnoResult eno_js_object_set_prototype(EnoVm* vm, EnoJsValue obj, EnoJsValue proto)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto proto_val = decode_val(proto);
    JS::Object* proto_ptr = proto_val.is_object() ? &proto_val.as_object() : nullptr;
    auto res = target.as_object().internal_set_prototype_of(proto_ptr);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::Value(res.value()));
}

EnoResult eno_js_object_get_prototype(EnoVm* vm, EnoJsValue obj)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto res = target.as_object().internal_get_prototype_of();
    if (res.is_error())
        return err_res(res.release_error().value());
    auto* proto = res.value();
    return ok_res(proto ? JS::Value { proto } : JS::js_null());
}

EnoResult eno_js_instance_of(EnoVm* vm, EnoJsValue val, EnoJsValue ctor, bool* out)
{
    if (out)
        *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    auto lhs = decode_val(val);
    auto rhs = decode_val(ctor);
    if (!rhs.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Right-hand side of 'instanceof' is not an object"_utf16));
    auto handler_or_err = rhs.get_method(*vm->vm, JS::PropertyKey { vm->vm->well_known_symbol_has_instance() });
    if (handler_or_err.is_error())
        return err_res(handler_or_err.release_error().value());
    bool matched = false;
    if (auto handler = handler_or_err.release_value()) {
        auto call_res = JS::call(*vm->vm, *handler, rhs, lhs);
        if (call_res.is_error())
            return err_res(call_res.release_error().value());
        matched = call_res.value().to_boolean();
    } else {
        if (!rhs.is_function())
            return err_res(JS::TypeError::create(*vm->realm, "Right-hand side of 'instanceof' is not callable"_utf16));
        if (lhs.is_object()) {
            auto proto_or_err = rhs.as_object().get(vm->vm->names.prototype);
            if (proto_or_err.is_error())
                return err_res(proto_or_err.release_error().value());
            auto target_proto = proto_or_err.release_value();
            if (!target_proto.is_object())
                return err_res(JS::TypeError::create(*vm->realm, "Function has non-object prototype in instanceof check"_utf16));
            GC::Ptr<JS::Object> cursor = &lhs.as_object();
            while (cursor) {
                auto parent_or_err = cursor->internal_get_prototype_of();
                if (parent_or_err.is_error())
                    return err_res(parent_or_err.release_error().value());
                cursor = parent_or_err.release_value();
                if (cursor.ptr() == &target_proto.as_object()) {
                    matched = true;
                    break;
                }
            }
        }
    }
    if (out)
        *out = matched;
    return ok_res(JS::Value(matched));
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
    auto fly_name = AK::Utf16FlyString::from_utf8(AK::StringView { name ? name : "", name_len });
    auto& host_class = is_constructor ? ENO_CTOR_HOST_CLASS : ENO_FN_HOST_CLASS;
    auto fn = JS::HostFunction::create(*vm->realm, host_class, move(fly_name), length, {}, cell.ptr());
    if (is_constructor) {
        auto proto = JS::Object::create(*vm->realm, vm->realm->intrinsics().object_prototype());
        fn->define_direct_property(
            vm->vm->names.prototype,
            JS::Value { proto.ptr() },
            JS::PropertyAttributes { static_cast<u8>(JS::Attribute::Writable) });
        proto->define_direct_property(
            key_from_raw("constructor", 11),
            JS::Value { fn.ptr() },
            JS::PropertyAttributes { static_cast<u8>(JS::Attribute::Writable | JS::Attribute::Configurable) });
    }
    return ok_res(JS::Value { fn.ptr() });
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
    AK::Vector<JS::Value, 8> converted;
    converted.ensure_capacity(arg_count);
    for (size_t i = 0; i < arg_count; ++i)
        converted.unchecked_append(decode_val(args[i]));
    auto res = JS::call(*vm->vm, decode_val(fn), decode_val(this_val), converted.span());
    eno_js_drain_microtasks(vm);
    return from_throw_completion(move(res));
}

EnoResult eno_js_construct(
    EnoVm* vm,
    EnoJsValue ctor,
    EnoJsValue const* args,
    size_t arg_count)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto ctor_val = decode_val(ctor);
    if (!ctor_val.is_constructor())
        return err_res(JS::TypeError::create(*vm->realm, "Value is not a constructor"_utf16));
    AK::Vector<JS::Value, 8> converted;
    converted.ensure_capacity(arg_count);
    for (size_t i = 0; i < arg_count; ++i)
        converted.unchecked_append(decode_val(args[i]));
    auto res = JS::construct_impl(*vm->vm, ctor_val.as_function(), converted.span());
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::Value { res.release_value().ptr() });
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
    auto u16_msg = utf16_from_raw(msg, msg_len);
    GC::Ptr<JS::Error> err;
    switch (kind) {
    case ENO_ERR_TYPE:
        err = JS::TypeError::create(*vm->realm, move(u16_msg));
        break;
    case ENO_ERR_RANGE:
        err = JS::RangeError::create(*vm->realm, move(u16_msg));
        break;
    case ENO_ERR_SYNTAX:
        err = JS::SyntaxError::create(*vm->realm, move(u16_msg));
        break;
    case ENO_ERR_REFERENCE:
        err = JS::ReferenceError::create(*vm->realm, move(u16_msg));
        break;
    default:
        err = JS::Error::create(*vm->realm, move(u16_msg));
        break;
    }
    if (code && code_len > 0) {
        auto code_val = JS::PrimitiveString::create(*vm->vm, utf16_from_raw(code, code_len));
        err->define_direct_property(key_from_raw("code", 4), JS::Value { code_val.ptr() }, JS::default_attributes);
    }
    return encode_val(JS::Value { err.ptr() });
}

bool eno_js_error_format(EnoVm* vm, EnoJsValue err_raw, EnoString* out)
{
    auto val = decode_val(err_raw);
    if (val.is_object() && val.as_object().has_error_data()) {
        auto* error_data = val.as_object().error_data();
        auto name_or_err = vm ? val.as_object().get(key_from_raw("name", 4)) : JS::ThrowCompletionOr<JS::Value> { JS::js_undefined() };
        auto msg_or_err = vm ? val.as_object().get(key_from_raw("message", 7)) : JS::ThrowCompletionOr<JS::Value> { JS::js_undefined() };
        AK::Utf16StringBuilder sb;
        if (!name_or_err.is_error() && !name_or_err.value().is_undefined())
            sb.append(name_or_err.value().to_utf16_string_without_side_effects());
        else
            sb.append("Error"sv);
        if (!msg_or_err.is_error() && !msg_or_err.value().is_undefined()) {
            auto msg_u16 = msg_or_err.value().to_utf16_string_without_side_effects();
            if (!msg_u16.is_empty()) {
                sb.append(": "sv);
                sb.append(msg_u16);
            }
        }
        auto stack = error_data->stack_string(JS::CompactTraceback::Yes);
        if (!stack.is_empty()) {
            sb.append_ascii('\n');
            sb.append(stack);
        }
        write_eno_utf16_as_utf8(sb.to_string(), out);
        return true;
    }
    if (vm) {
        auto str_res = val.to_utf16_string(*vm->vm);
        if (!str_res.is_error()) {
            write_eno_utf16_as_utf8(str_res.value(), out);
            return true;
        }
    }
    write_eno_utf16_as_utf8(val.to_utf16_string_without_side_effects(), out);
    return true;
}

EnoResult eno_js_json_parse(EnoVm* vm, char const* json, size_t len)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto u16 = utf16_from_raw(json, len);
    return from_throw_completion(JS::JSONObject::parse_json(*vm->vm, u16.utf16_view()));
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
    auto u16 = utf16_from_raw(reinterpret_cast<char const*>(str_ptr), str_len);
    if (str_ptr)
        eno_shim_free_utf8(str_ptr, str_len);
    return ok_res(JS::Value { JS::PrimitiveString::create(*vm->vm, move(u16)) });
}

EnoResult eno_js_promise_create(EnoVm* vm, EnoPromiseCapHandle** out_cap, EnoJsValue* out_promise)
{
    if (!vm || !out_cap || !out_promise)
        return err_res(JS::js_undefined());
    auto cap_or_err = JS::new_promise_capability(*vm->vm, JS::Value { vm->realm->intrinsics().promise_constructor() });
    if (cap_or_err.is_error())
        return err_res(cap_or_err.release_error().value());
    auto cap = cap_or_err.release_value();
    auto promise_val = JS::Value { cap->promise() };
    *out_promise = encode_val(promise_val);
    *out_cap = new EnoPromiseCapHandle { GC::make_root(cap) };
    return ok_res(promise_val);
}

EnoResult eno_js_promise_resolve(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue val)
{
    if (!vm || !cap)
        return err_res(JS::js_undefined());
    auto res = JS::call(*vm->vm, *cap->capability->resolve(), JS::js_undefined(), decode_val(val));
    eno_js_drain_microtasks(vm);
    return from_throw_completion(move(res));
}

EnoResult eno_js_promise_reject(EnoVm* vm, EnoPromiseCapHandle* cap, EnoJsValue err)
{
    if (!vm || !cap)
        return err_res(JS::js_undefined());
    auto res = JS::call(*vm->vm, *cap->capability->reject(), JS::js_undefined(), decode_val(err));
    eno_js_drain_microtasks(vm);
    return from_throw_completion(move(res));
}

void eno_js_promise_cap_destroy(EnoPromiseCapHandle* cap)
{
    delete cap;
}

int32_t eno_js_promise_state(EnoJsValue promise_raw, EnoJsValue* out_result)
{
    auto val = decode_val(promise_raw);
    if (!val.is_object() || !val.as_object().fast_is<JS::Promise>())
        return -1;
    auto& promise = static_cast<JS::Promise&>(val.as_object());
    if (out_result)
        *out_result = encode_val(promise.result());
    switch (promise.state()) {
    case JS::Promise::State::Pending:
        return 0;
    case JS::Promise::State::Fulfilled:
        return 1;
    case JS::Promise::State::Rejected:
        return 2;
    }
    return -1;
}

void eno_js_promise_mark_handled(EnoJsValue promise_raw)
{
    auto val = decode_val(promise_raw);
    if (val.is_object() && val.as_object().fast_is<JS::Promise>())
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
        auto msg = errors.is_empty() ? "Syntax error"_utf16 : errors.first().to_utf16_string();
        return err_res(JS::SyntaxError::create(*vm->realm, move(msg)));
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
        auto msg = errors.is_empty() ? "Syntax error"_utf16 : errors.first().to_utf16_string();
        return err_res(JS::SyntaxError::create(*vm->realm, move(msg)));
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
        auto msg = (err_ptr && err_len) ? utf16_from_raw(reinterpret_cast<char const*>(err_ptr), err_len) : "Syntax error"_utf16;
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return err_res(JS::SyntaxError::create(*vm->realm, move(msg)));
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
        auto msg = (err_ptr && err_len) ? utf16_from_raw(reinterpret_cast<char const*>(err_ptr), err_len) : "Syntax error"_utf16;
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return err_res(JS::SyntaxError::create(*vm->realm, move(msg)));
    }
    auto mod = JS::EmbeddingABI::module_from_abi(reinterpret_cast<JSModule*>(mod_ptr));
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
    auto mod = JS::EmbeddingABI::module_from_abi(reinterpret_cast<JSModule*>(mod_ptr));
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
        return err_res(JS::TypeError::create(*vm->realm, "Builtin module exports must be an object"_utf16));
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
        auto msg = (err_ptr && err_len) ? utf16_from_raw(reinterpret_cast<char const*>(err_ptr), err_len) : "Builtin ESM syntax error"_utf16;
        if (err_ptr)
            eno_shim_free_utf8(err_ptr, err_len);
        return err_res(JS::SyntaxError::create(*vm->realm, move(msg)));
    }
    auto mod = JS::EmbeddingABI::module_from_abi(reinterpret_cast<JSModule*>(mod_ptr));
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
    auto& load_cap = module->module->load_requested_modules(nullptr);
    auto& load_promise = static_cast<JS::Promise&>(*load_cap.promise());
    if (load_promise.state() == JS::Promise::State::Pending) {
        auto root_p = GC::make_root(GC::Ptr<JS::Promise> { &load_promise });
        auto check = [](void* ctx) -> bool {
            auto* root = static_cast<GC::Root<JS::Promise>*>(ctx);
            return (*root)->state() != JS::Promise::State::Pending;
        };
        eno_spin_event_loop_cb(vm, JS::EmbeddingABI::vm_to_abi(*vm->vm), check, &root_p);
    }
    if (load_promise.state() == JS::Promise::State::Rejected) {
        eno_shim_promise_set_is_handled(JS::EmbeddingABI::object_to_abi(load_promise));
        return err_res(load_promise.result());
    }
    auto link_res = module->module->link(*vm->vm);
    if (link_res.is_error())
        return err_res(link_res.release_error().value());
    auto eval_res = module->module->evaluate(*vm->vm);
    if (eval_res.is_error())
        return err_res(eval_res.release_error().value());
    auto eval_promise_obj = eval_res.release_value()->promise();
    eno_js_drain_microtasks(vm);
    auto& eval_promise = static_cast<JS::Promise&>(*eval_promise_obj);
    if (eval_promise.state() == JS::Promise::State::Rejected)
        return err_res(eval_promise.result());
    return ok_res(JS::Value { eval_promise_obj.ptr() });
}

EnoResult eno_js_module_get_export(EnoVm* vm, EnoModuleHandle* module, char const* name, size_t name_len)
{
    if (!vm || !module)
        return err_res(JS::js_undefined());
    bool is_err = false;
    uint64_t val_bits = 0;
    eno_shim_module_get_export(
        JS::EmbeddingABI::vm_to_abi(*vm->vm),
        JS::EmbeddingABI::module_to_abi(*module->module),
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
    while (!vm->state->pending_jobs.is_empty() && !vm->vm->interrupt_requested()) {
        auto job = vm->state->pending_jobs.take_first();
        uint64_t job_ctx = vm->state->pending_job_ctx_ids.is_empty()
            ? 0
            : vm->state->pending_job_ctx_ids.take_first();
        uint64_t prev_ctx = vm->current_async_context_id;
        vm->current_async_context_id = job_ctx;
        (void)job.run();
        vm->current_async_context_id = prev_ctx;
    }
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
    return vm && !vm->state->pending_jobs.is_empty();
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
        if (!promise->is_handled()) {
            arr[valid++] = new EnoRootHandle { GC::make_root(JS::Value { promise.ptr() }) };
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
    return new EnoRootHandle { GC::make_root(decode_val(val)) };
}

EnoJsValue eno_js_root_value(EnoRootHandle* root)
{
    if (!root)
        return eno_js_undefined();
    return encode_val(root->value.value());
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
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto sym = ensure_private_sym(vm, 4);
    if (!sym)
        return err_res(JS::Error::create(*vm->realm, "Failed creating finalizer symbol"_utf16));

    auto flag = AK::make_ref_counted<EnoFinalizerFlag>();
    auto cell = vm->vm->heap().allocate<EnoFinalizerCell>(vm, vm->liveness, flag, finalizer_id);
    auto holder = JS::HostFunction::create(*vm->realm, ENO_FIN_HOST_CLASS, ""_utf16_fly_string, 0, {}, cell.ptr());

    auto& target = obj_val.as_object();
    JS::PropertyKey key { *sym };
    auto existing_res = target.get(key);
    GC::Ptr<JS::Array> arr;
    if (!existing_res.is_error() && existing_res.value().is_object() && existing_res.value().as_object().fast_is<JS::Array>()) {
        arr = &static_cast<JS::Array&>(existing_res.release_value().as_object());
    } else {
        auto new_arr = MUST(JS::Array::create(*vm->realm, 0));
        arr = new_arr.ptr();
        target.define_direct_property(key, JS::Value { arr.ptr() }, JS::PropertyAttributes { 0 });
    }
    auto len_res = JS::length_of_array_like(*vm->vm, *arr);
    size_t idx = len_res.is_error() ? 0 : len_res.value();
    MUST(arr->set(JS::PropertyKey { static_cast<u32>(idx) }, JS::Value { holder.ptr() }, JS::Object::ShouldThrowExceptions::Yes));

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
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto sym = ensure_private_sym(vm, slot_kind);
    if (!sym)
        return err_res(JS::Error::create(*vm->realm, "Symbol allocation failed"_utf16));
    auto bi = JS::BigInt::create_from_u64(*vm->vm, val);
    target.as_object().define_direct_property(JS::PropertyKey { *sym }, JS::Value { bi.ptr() }, JS::PropertyAttributes { 0 });
    return ok_res(JS::js_undefined());
}

bool eno_js_object_get_private_slot(EnoVm* vm, EnoJsValue obj_raw, uint8_t slot_kind, uint64_t* out_val)
{
    if (!vm || slot_kind >= 4)
        return false;
    auto target = decode_val(obj_raw);
    if (!target.is_object())
        return false;
    auto sym = vm->state ? vm->state->private_syms[slot_kind] : nullptr;
    if (!sym)
        return false;
    auto has = target.as_object().has_own_property(JS::PropertyKey { *sym });
    if (has.is_error() || !has.value())
        return false;
    auto v_res = target.as_object().get(JS::PropertyKey { *sym });
    if (v_res.is_error())
        return false;
    auto v = v_res.release_value();
    if (!v.is_bigint())
        return false;
    if (out_val) {
        auto words = v.as_bigint().magnitude_words();
        u64 lo = words.size() > 0 ? words[0] : 0;
        u64 hi = words.size() > 1 ? words[1] : 0;
        *out_val = lo | (hi << 32);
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
    auto sym = vm->state ? vm->state->private_syms[slot_kind] : nullptr;
    if (!sym)
        return false;
    auto res = target.as_object().internal_delete(JS::PropertyKey { *sym });
    return !res.is_error() && res.value();
}

static int32_t to_napi_ta_type(JS::TypedArrayBase::Kind kind)
{
    switch (kind) {
    case JS::TypedArrayBase::Kind::Int8Array: return 0;
    case JS::TypedArrayBase::Kind::Uint8Array: return 1;
    case JS::TypedArrayBase::Kind::Uint8ClampedArray: return 2;
    case JS::TypedArrayBase::Kind::Int16Array: return 3;
    case JS::TypedArrayBase::Kind::Uint16Array: return 4;
    case JS::TypedArrayBase::Kind::Int32Array: return 5;
    case JS::TypedArrayBase::Kind::Uint32Array: return 6;
    case JS::TypedArrayBase::Kind::Float32Array: return 7;
    case JS::TypedArrayBase::Kind::Float64Array: return 8;
    case JS::TypedArrayBase::Kind::BigInt64Array: return 9;
    case JS::TypedArrayBase::Kind::BigUint64Array: return 10;
    default: return -1;
    }
}

int32_t eno_js_buffer_info(
    EnoJsValue v,
    uint8_t** out_ptr,
    size_t* out_byte_len,
    int32_t* out_ta_kind,
    EnoJsValue* out_ab,
    size_t* out_byte_offset)
{
    if (out_ptr) *out_ptr = nullptr;
    if (out_byte_len) *out_byte_len = 0;
    if (out_ta_kind) *out_ta_kind = -1;
    if (out_ab) *out_ab = eno_js_undefined();
    if (out_byte_offset) *out_byte_offset = 0;

    auto val = decode_val(v);
    if (!val.is_object())
        return 0;
    auto& obj = val.as_object();

    if (obj.fast_is<JS::ArrayBuffer>()) {
        auto& ab = static_cast<JS::ArrayBuffer&>(obj);
        if (ab.is_detached()) {
            if (out_ab) *out_ab = v;
            return 1;
        }
        size_t len = ab.byte_length();
        if (out_byte_len) *out_byte_len = len;
        if (out_ptr) *out_ptr = len > 0 ? ab.data_at(0) : nullptr;
        if (out_ab) *out_ab = v;
        return 1;
    }
    if (obj.fast_is<JS::TypedArrayBase>()) {
        auto& ta = static_cast<JS::TypedArrayBase&>(obj);
        auto witness = JS::make_typed_array_with_buffer_witness_record(ta, JS::ArrayBuffer::Order::Unordered);
        auto* ab = ta.viewed_array_buffer();
        if (out_ta_kind) *out_ta_kind = to_napi_ta_type(ta.kind());
        if (out_ab && ab) *out_ab = encode_val(JS::Value { ab });
        if (out_byte_offset) *out_byte_offset = ta.byte_offset();
        if (JS::is_typed_array_out_of_bounds(witness) || !ab || ab->is_detached())
            return 2;
        size_t blen = JS::typed_array_byte_length(witness);
        if (out_byte_len) *out_byte_len = blen;
        if (out_ptr) *out_ptr = blen > 0 ? ab->data_at(ta.byte_offset()) : nullptr;
        return 2;
    }
    if (obj.fast_is<JS::DataView>()) {
        auto& dv = static_cast<JS::DataView&>(obj);
        auto witness = JS::make_data_view_with_buffer_witness_record(dv, JS::ArrayBuffer::Order::Unordered);
        auto* ab = dv.viewed_array_buffer();
        if (out_ab && ab) *out_ab = encode_val(JS::Value { ab });
        if (out_byte_offset) *out_byte_offset = dv.byte_offset();
        if (JS::is_view_out_of_bounds(witness) || !ab || ab->is_detached())
            return 3;
        size_t blen = JS::get_view_byte_length(witness);
        if (out_byte_len) *out_byte_len = blen;
        if (out_ptr) *out_ptr = blen > 0 ? ab->data_at(dv.byte_offset()) : nullptr;
        return 3;
    }
    return 0;
}

EnoResult eno_js_arraybuffer_create(EnoVm* vm, size_t byte_length, uint8_t** out_ptr)
{
    if (out_ptr)
        *out_ptr = nullptr;
    if (!vm)
        return err_res(JS::js_undefined());
    auto ab_or_err = JS::ArrayBuffer::create(*vm->realm, byte_length);
    if (ab_or_err.is_error())
        return err_res(ab_or_err.release_error().value());
    auto ab = ab_or_err.release_value();
    if (out_ptr)
        *out_ptr = byte_length > 0 ? ab->data_at(0) : nullptr;
    return ok_res(JS::Value { ab.ptr() });
}

EnoResult eno_js_arraybuffer_detach(EnoVm* vm, EnoJsValue ab_raw)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto val = decode_val(ab_raw);
    if (!val.is_object() || !val.as_object().fast_is<JS::ArrayBuffer>())
        return err_res(JS::TypeError::create(*vm->realm, "Expected ArrayBuffer"_utf16));
    auto& ab = static_cast<JS::ArrayBuffer&>(val.as_object());
    auto res = ab.detach_and_take_data_block(*vm->vm);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::js_undefined());
}

bool eno_js_arraybuffer_is_detached(EnoJsValue ab_raw)
{
    auto val = decode_val(ab_raw);
    if (!val.is_object() || !val.as_object().fast_is<JS::ArrayBuffer>())
        return false;
    return static_cast<JS::ArrayBuffer&>(val.as_object()).is_detached();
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
    auto ab_val = decode_val(ab_raw);
    if (!ab_val.is_object() || !ab_val.as_object().fast_is<JS::ArrayBuffer>())
        return err_res(JS::TypeError::create(*vm->realm, "Expected ArrayBuffer"_utf16));
    auto& ab = static_cast<JS::ArrayBuffer&>(ab_val.as_object());
    JS::TypedArrayBase::Kind js_kind;
    switch (ta_kind) {
    case 0: js_kind = JS::TypedArrayBase::Kind::Int8Array; break;
    case 1: js_kind = JS::TypedArrayBase::Kind::Uint8Array; break;
    case 2: js_kind = JS::TypedArrayBase::Kind::Uint8ClampedArray; break;
    case 3: js_kind = JS::TypedArrayBase::Kind::Int16Array; break;
    case 4: js_kind = JS::TypedArrayBase::Kind::Uint16Array; break;
    case 5: js_kind = JS::TypedArrayBase::Kind::Int32Array; break;
    case 6: js_kind = JS::TypedArrayBase::Kind::Uint32Array; break;
    case 7: js_kind = JS::TypedArrayBase::Kind::Float32Array; break;
    case 8: js_kind = JS::TypedArrayBase::Kind::Float64Array; break;
    case 9: js_kind = JS::TypedArrayBase::Kind::BigInt64Array; break;
    case 10: js_kind = JS::TypedArrayBase::Kind::BigUint64Array; break;
    default: return err_res(JS::RangeError::create(*vm->realm, "Invalid TypedArray kind"_utf16));
    }
    size_t elem_size = JS::typed_array_element_size(js_kind);
    size_t byte_len = length * elem_size;
    if (ab.is_detached() || byte_offset > ab.byte_length() || byte_len > ab.byte_length() - byte_offset)
        return err_res(JS::RangeError::create(*vm->realm, "TypedArray bounds exceed ArrayBuffer"_utf16));
    auto ta = JS::TypedArrayBase::create_from_slots(*vm->realm, js_kind, ab, JS::ByteLength(length), JS::ByteLength(byte_len), byte_offset);
    return ok_res(JS::Value { ta.ptr() });
}

bool eno_js_is_dataview(EnoJsValue v)
{
    auto val = decode_val(v);
    return val.is_object() && val.as_object().fast_is<JS::DataView>();
}

EnoResult eno_js_dataview_create(EnoVm* vm, size_t byte_length, EnoJsValue ab_raw, size_t byte_offset)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto ab_val = decode_val(ab_raw);
    if (!ab_val.is_object() || !ab_val.as_object().fast_is<JS::ArrayBuffer>())
        return err_res(JS::TypeError::create(*vm->realm, "Expected ArrayBuffer"_utf16));
    auto& ab = static_cast<JS::ArrayBuffer&>(ab_val.as_object());
    if (ab.is_detached() || byte_offset > ab.byte_length() || byte_length > ab.byte_length() - byte_offset)
        return err_res(JS::RangeError::create(*vm->realm, "DataView bounds exceed ArrayBuffer"_utf16));
    auto dv = JS::DataView::create(*vm->realm, &ab, JS::ByteLength(byte_length), byte_offset);
    return ok_res(JS::Value { dv.ptr() });
}

EnoResult eno_js_date_create(EnoVm* vm, double time_ms)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto d = JS::Date::create(*vm->realm, time_ms);
    return ok_res(JS::Value { d.ptr() });
}

bool eno_js_is_date(EnoJsValue v)
{
    auto val = decode_val(v);
    return val.is_object() && val.as_object().fast_is<JS::Date>();
}

bool eno_js_date_value(EnoJsValue v, double* out_time)
{
    auto val = decode_val(v);
    if (!val.is_object() || !val.as_object().fast_is<JS::Date>())
        return false;
    if (out_time)
        *out_time = static_cast<JS::Date&>(val.as_object()).date_value();
    return true;
}

EnoResult eno_js_bigint_from_words(
    EnoVm* vm,
    bool is_negative,
    size_t word_count,
    uint64_t const* words)
{
    if (!vm)
        return err_res(JS::js_undefined());
    AK::Vector<u32> words32;
    if (word_count > 0 && words) {
        words32.ensure_capacity(word_count * 2);
        for (size_t i = 0; i < word_count; ++i) {
            words32.unchecked_append(static_cast<u32>(words[i] & 0xFFFFFFFFu));
            words32.unchecked_append(static_cast<u32>(words[i] >> 32));
        }
        while (!words32.is_empty() && words32.last() == 0)
            words32.take_last();
    }
    bool neg = is_negative && !words32.is_empty();
    auto bi = JS::BigInt::create(*vm->vm, neg, words32.span());
    return ok_res(JS::Value { bi.ptr() });
}

bool eno_js_bigint_to_words(
    EnoJsValue v,
    bool* out_is_negative,
    size_t* inout_word_count,
    uint64_t* out_words)
{
    auto val = decode_val(v);
    if (!val.is_bigint())
        return false;
    auto const& bi = val.as_bigint();
    if (out_is_negative)
        *out_is_negative = bi.is_negative();
    auto words32 = bi.magnitude_words();
    size_t needed64 = (words32.size() + 1) / 2;
    if (inout_word_count) {
        size_t cap = *inout_word_count;
        *inout_word_count = needed64;
        if (out_words) {
            size_t n = AK::min(cap, needed64);
            for (size_t i = 0; i < n; ++i) {
                u64 lo = (2 * i < words32.size()) ? words32[2 * i] : 0;
                u64 hi = (2 * i + 1 < words32.size()) ? words32[2 * i + 1] : 0;
                out_words[i] = lo | (hi << 32);
            }
        }
    }
    return true;
}

bool eno_js_strict_equals(EnoJsValue lhs_raw, EnoJsValue rhs_raw)
{
    auto lhs = decode_val(lhs_raw);
    auto rhs = decode_val(rhs_raw);
    if (lhs.is_number() && rhs.is_number())
        return lhs.as_double() == rhs.as_double();
    return JS::same_value(lhs, rhs);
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
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    return from_throw_completion(target.as_object().get(kr.release_value()));
}

EnoResult eno_js_object_set_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, EnoJsValue val)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    auto res = target.as_object().set(kr.release_value(), decode_val(val), JS::Object::ShouldThrowExceptions::Yes);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_has_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    auto res = target.as_object().has_property(kr.release_value());
    if (res.is_error())
        return err_res(res.release_error().value());
    if (out) *out = res.value();
    return ok_res(JS::Value(res.value()));
}

EnoResult eno_js_object_has_own_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    auto res = target.as_object().has_own_property(kr.release_value());
    if (res.is_error())
        return err_res(res.release_error().value());
    if (out) *out = res.value();
    return ok_res(JS::Value(res.value()));
}

EnoResult eno_js_object_delete_val(EnoVm* vm, EnoJsValue obj, EnoJsValue key_val, bool* out)
{
    if (out) *out = false;
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    auto res = target.as_object().internal_delete(kr.release_value());
    if (res.is_error())
        return err_res(res.release_error().value());
    if (out) *out = res.value();
    return ok_res(JS::Value(res.value()));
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
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto kr = JS::PropertyKey::from_value(*vm->vm, decode_val(key_val));
    if (kr.is_error())
        return err_res(kr.release_error().value());
    JS::PropertyDescriptor desc {};
    if (has_getter || has_setter) {
        if (has_getter) {
            auto gv = decode_val(getter);
            if (gv.is_function())
                desc.get = &gv.as_function();
        }
        if (has_setter) {
            auto sv = decode_val(setter);
            if (sv.is_function())
                desc.set = &sv.as_function();
        }
    } else if (has_value) {
        desc.value = decode_val(value);
        desc.writable = writable;
    }
    desc.enumerable = enumerable;
    desc.configurable = configurable;
    auto res = target.as_object().internal_define_own_property(kr.release_value(), desc);
    if (res.is_error())
        return err_res(res.release_error().value());
    if (!res.value())
        return err_res(JS::TypeError::create(*vm->realm, "Cannot define property"_utf16));
    return ok_res(JS::js_undefined());
}

EnoResult eno_js_object_set_integrity(EnoVm* vm, EnoJsValue obj, bool sealed)
{
    if (!vm)
        return err_res(JS::js_undefined());
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));
    auto res = target.as_object().set_integrity_level(
        sealed ? JS::Object::IntegrityLevel::Sealed : JS::Object::IntegrityLevel::Frozen);
    if (res.is_error())
        return err_res(res.release_error().value());
    return ok_res(JS::Value(res.value()));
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
    auto target = decode_val(obj);
    if (!target.is_object())
        return err_res(JS::TypeError::create(*vm->realm, "Expected object"_utf16));

    GC::RootVector<JS::Value> collected;
    AK::HashTable<JS::PropertyKey> seen;

    GC::Ptr<JS::Object> cursor = &target.as_object();
    while (cursor) {
        auto own_res = cursor->internal_own_property_keys();
        if (own_res.is_error())
            return err_res(own_res.release_error().value());
        for (auto const& k_val : own_res.release_value()) {
            if (is_internal_private_symbol(vm, k_val))
                continue;
            if ((filter & (1u << 3)) && !k_val.is_symbol()) // napi_key_skip_strings
                continue;
            if ((filter & (1u << 4)) && k_val.is_symbol()) // napi_key_skip_symbols
                continue;
            auto kr = JS::PropertyKey::from_value(*vm->vm, k_val);
            if (kr.is_error())
                continue;
            auto pk = kr.release_value();
            if (seen.contains(pk))
                continue;

            auto desc_res = cursor->internal_get_own_property(pk);
            if (desc_res.is_error())
                continue;
            auto desc = desc_res.release_value();
            if (!desc.has_value())
                continue;
            if ((filter & 1u) && !desc->writable.value_or(false))
                continue;
            if ((filter & (1u << 1)) && !desc->enumerable.value_or(false))
                continue;
            if ((filter & (1u << 2)) && !desc->configurable.value_or(false))
                continue;

            seen.set(pk);
            if (!numbers_to_strings && pk.is_number()) {
                collected.append(JS::Value(static_cast<double>(pk.as_number())));
            } else {
                collected.append(k_val);
            }
        }
        if (own_only)
            break;
        auto proto_res = cursor->internal_get_prototype_of();
        if (proto_res.is_error())
            break;
        cursor = proto_res.release_value();
    }

    auto arr = JS::Array::create_from(*vm->realm, collected);
    return ok_res(JS::Value { arr.ptr() });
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
    auto holder = JS::HostFunction::create_without_own_properties(
        *vm->realm, ENO_WASM_OWNER_CLASS, {}, nullptr, owner_cell.ptr());
    return ok_res(JS::Value { holder.ptr() });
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
        return err_res(JS::Error::create(*vm->realm, "Null primitive storage handle"_utf16));
    auto owner_v = decode_val(owner_cell_val);
    if (!owner_v.is_object() || !JS::HostFunction::is_engine_class_of(owner_v.as_object()))
        return err_res(JS::TypeError::create(*vm->realm, "Expected Wasm owner cell"_utf16));
    auto& host_fn = static_cast<JS::HostFunction&>(owner_v.as_object());
    if (&host_fn.host_class() != &ENO_WASM_OWNER_CLASS)
        return err_res(JS::TypeError::create(*vm->realm, "Invalid Wasm owner cell"_utf16));
    auto owner_cell = host_fn.host_data();
    if (!owner_cell)
        return err_res(JS::TypeError::create(*vm->realm, "Missing Wasm owner cell"_utf16));

    GC::PrimitiveStorageHandle handle {
        .index = static_cast<u32>(handle_bits & 0xFFFFFFFFu),
        .generation = static_cast<u32>(handle_bits >> 32),
    };
    JS::DataBlock::ExternalPrimitiveStorage storage { *owner_cell, handle, fixed_byte_len };
    JS::DataBlock block { move(storage), JS::DataBlock::Shared::No };
    auto ab = JS::ArrayBuffer::create(*vm->realm, move(block));
    return ok_res(JS::Value { ab.ptr() });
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
