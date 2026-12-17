#![allow(non_camel_case_types, non_upper_case_globals, clippy::missing_safety_doc)]

use crate::process::EnoNodeVersion;
use eno_ext::host::runtime_host;
use eno_js::{
    BufferKind, ErrorKind, JsFinalizer, JsRoot, JsValue, JsVm, JsWeak, PropDescSpec, ValueKind,
};
use libloading::Library;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::ptr::{self};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use tokio::sync::mpsc;

// ---- Node-API C ABI Types (Node v22 / N-API v1..v10) ----

pub type napi_status = c_int;
pub type napi_valuetype = c_int;
pub type napi_typedarray_type = c_int;
pub type napi_property_attributes = c_int;
pub type napi_key_collection_mode = c_int;
pub type napi_key_filter = c_int;
pub type napi_key_conversion = c_int;
pub type napi_threadsafe_function_release_mode = c_int;
pub type napi_threadsafe_function_call_mode = c_int;

pub const NAPI_AUTO_LENGTH: usize = usize::MAX;
pub const NAPI_CURRENT_VERSION: u32 = 9;

// napi_status values
pub const napi_ok: napi_status = 0;
pub const napi_invalid_arg: napi_status = 1;
pub const napi_object_expected: napi_status = 2;
pub const napi_string_expected: napi_status = 3;
pub const napi_name_expected: napi_status = 4;
pub const napi_function_expected: napi_status = 5;
pub const napi_number_expected: napi_status = 6;
pub const napi_boolean_expected: napi_status = 7;
pub const napi_array_expected: napi_status = 8;
pub const napi_generic_failure: napi_status = 9;
pub const napi_pending_exception: napi_status = 10;
pub const napi_cancelled: napi_status = 11;
pub const napi_escape_called_twice: napi_status = 12;
pub const napi_handle_scope_mismatch: napi_status = 13;
pub const napi_callback_scope_mismatch: napi_status = 14;
pub const napi_queue_full: napi_status = 15;
pub const napi_closing: napi_status = 16;
pub const napi_bigint_expected: napi_status = 17;
pub const napi_date_expected: napi_status = 18;
pub const napi_arraybuffer_expected: napi_status = 19;
pub const napi_detachable_arraybuffer_expected: napi_status = 20;
pub const napi_would_deadlock: napi_status = 21;
pub const napi_no_external_buffers_allowed: napi_status = 22;
pub const napi_cannot_run_js: napi_status = 23;

// napi_valuetype values
pub const napi_undefined: napi_valuetype = 0;
pub const napi_null: napi_valuetype = 1;
pub const napi_boolean: napi_valuetype = 2;
pub const napi_number: napi_valuetype = 3;
pub const napi_string: napi_valuetype = 4;
pub const napi_symbol: napi_valuetype = 5;
pub const napi_object: napi_valuetype = 6;
pub const napi_function: napi_valuetype = 7;
pub const napi_external: napi_valuetype = 8;
pub const napi_bigint: napi_valuetype = 9;

// napi_property_attributes bitflags
pub const napi_default: napi_property_attributes = 0;
pub const napi_writable: napi_property_attributes = 1 << 0;
pub const napi_enumerable: napi_property_attributes = 1 << 1;
pub const napi_configurable: napi_property_attributes = 1 << 2;
pub const napi_static: napi_property_attributes = 1 << 10;

#[repr(C)]
pub struct napi_env__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_value__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_ref__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_handle_scope__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_escapable_handle_scope__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_callback_info__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_deferred__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_async_work__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_async_context__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_callback_scope__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_threadsafe_function__ {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct napi_async_cleanup_hook_handle__ {
    _unused: [u8; 0],
}

pub type napi_env = *mut napi_env__;
pub type node_api_basic_env = napi_env;
pub type napi_value = *mut napi_value__;
pub type napi_ref = *mut napi_ref__;
pub type napi_handle_scope = *mut napi_handle_scope__;
pub type napi_escapable_handle_scope = *mut napi_escapable_handle_scope__;
pub type napi_callback_info = *mut napi_callback_info__;
pub type napi_deferred = *mut napi_deferred__;
pub type napi_async_work = *mut napi_async_work__;
pub type napi_async_context = *mut napi_async_context__;
pub type napi_callback_scope = *mut napi_callback_scope__;
pub type napi_threadsafe_function = *mut napi_threadsafe_function__;
pub type napi_async_cleanup_hook_handle = *mut napi_async_cleanup_hook_handle__;

pub type napi_callback = unsafe extern "C" fn(napi_env, napi_callback_info) -> napi_value;
pub type napi_finalize = unsafe extern "C" fn(napi_env, *mut c_void, *mut c_void);
pub type node_api_basic_finalize = napi_finalize;
pub type node_api_noenv_finalize = napi_finalize;
pub type napi_async_execute_callback = unsafe extern "C" fn(napi_env, *mut c_void);
pub type napi_async_complete_callback = unsafe extern "C" fn(napi_env, napi_status, *mut c_void);
pub type napi_threadsafe_function_call_js =
    unsafe extern "C" fn(napi_env, napi_value, *mut c_void, *mut c_void);
pub type napi_cleanup_hook = unsafe extern "C" fn(*mut c_void);
pub type napi_async_cleanup_hook = unsafe extern "C" fn(napi_async_cleanup_hook_handle, *mut c_void);
pub type napi_addon_register_func = unsafe extern "C" fn(napi_env, napi_value) -> napi_value;

#[repr(C)]
pub struct napi_extended_error_info {
    pub error_message: *const c_char,
    pub engine_reserved: *mut c_void,
    pub engine_error_code: u32,
    pub error_code: napi_status,
}

#[repr(C)]
pub struct napi_node_version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub release: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct napi_type_tag {
    pub lower: u64,
    pub upper: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct napi_property_descriptor {
    pub utf8name: *const c_char,
    pub name: napi_value,
    pub method: Option<napi_callback>,
    pub getter: Option<napi_callback>,
    pub setter: Option<napi_callback>,
    pub value: napi_value,
    pub attributes: napi_property_attributes,
    pub data: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct napi_module {
    pub nm_version: c_int,
    pub nm_flags: c_uint,
    pub nm_filename: *const c_char,
    pub nm_register_func: Option<napi_addon_register_func>,
    pub nm_modname: *const c_char,
    pub nm_priv: *mut c_void,
    pub reserved: [*mut c_void; 4],
}

// ---- Internal Runtime Structures ----

const SLOT_WRAP: u8 = 1;
const SLOT_TAG_LO: u8 = 2;
const SLOT_TAG_HI: u8 = 3;

struct NapiValueBox {
    root: JsRoot,
}

struct HandleScope {
    id: usize,
    handles: Vec<*mut NapiValueBox>,
    escapable: bool,
    escaped: bool,
}

struct CallbackInfoFrame {
    this_val: JsValue,
    args: Vec<JsValue>,
    data: *mut c_void,
    new_target: JsValue,
}

enum RefState {
    Strong(JsRoot),
    Weak(JsWeak),
    Dead,
}

struct NapiRef {
    ref_count: u32,
    state: RefState,
}

struct FinalizerRecord {
    env: *mut NapiEnv,
    native_data: *mut c_void,
    cb: Option<napi_finalize>,
    hint: *mut c_void,
    _guard: Option<JsFinalizer>,
}

struct WrapRecord {
    env: *mut NapiEnv,
    native_data: *mut c_void,
    cb: Option<napi_finalize>,
    hint: *mut c_void,
    guard: Option<JsFinalizer>,
    finalizer_id: u64,
}

struct AsyncCleanupHookEntry {
    env: *mut NapiEnv,
    hook: napi_async_cleanup_hook,
    arg: *mut c_void,
    handle_id: Option<u64>,
    removed: bool,
}

struct NapiAsyncContext {
    _resource: JsRoot,
    _resource_name: JsRoot,
    async_id: u64,
}

struct NapiCallbackScope {
    prev_async_id: u64,
}

struct NapiAsyncWork {
    execute: Option<napi_async_execute_callback>,
    complete: Option<napi_async_complete_callback>,
    data: *mut c_void,
    _resource: Option<JsRoot>,
    _resource_name: JsRoot,
    state: Arc<AtomicU8>, // 0=Idle, 1=Queued, 2=Running, 3=Completed, 4=Cancelled
}

const WORK_IDLE: u8 = 0;
const WORK_QUEUED: u8 = 1;
const WORK_RUNNING: u8 = 2;
const WORK_COMPLETED: u8 = 3;
const WORK_CANCELLED: u8 = 4;

struct TsfnState {
    thread_count: usize,
    closing: bool,
    queue: VecDeque<usize>,
    max_queue_size: usize,
    refd: bool,
    finalized: bool,
}

enum TsfnSignal {
    Wake,
}

struct NapiTsfn {
    inner: Mutex<TsfnState>,
    cv: Condvar,
    tx: mpsc::UnboundedSender<TsfnSignal>,
    context: *mut c_void,
    handle_id: u64,
    // Keep JS-thread closure/state out of Send structs; accessed only by spawn_local loop.
    active_ptr: std::sync::atomic::AtomicBool,
}

unsafe impl Send for NapiTsfn {}
unsafe impl Sync for NapiTsfn {}

pub(crate) struct NapiSharedState {
    vm: JsVm,
    alive: bool,
    next_id: u64,
    next_scope_id: usize,
    scopes: Vec<HandleScope>,
    unscoped_handles: Vec<*mut NapiValueBox>,
    pending_exception: Option<JsRoot>,
    val_undefined: *mut NapiValueBox,
    val_null: *mut NapiValueBox,
    val_true: *mut NapiValueBox,
    val_false: *mut NapiValueBox,
    finalizers: HashMap<u64, FinalizerRecord>,
    wraps: HashMap<u64, WrapRecord>,
    deferred_boxes: HashSet<usize>,
    active_tsfns: HashMap<usize, Arc<NapiTsfn>>,
    external_memory: i64,
    module_envs: Vec<*mut NapiEnv>,
    default_env: *mut NapiEnv,
}

pub(crate) struct NapiEnv {
    shared: *mut NapiSharedState,
    last_error_code: napi_status,
    last_error_msg: CString,
    last_error_info: napi_extended_error_info,
    instance_data: Option<(*mut c_void, Option<napi_finalize>, *mut c_void)>,
    cleanup_hooks: Vec<(Option<napi_cleanup_hook>, *mut c_void)>,
    async_cleanup_hooks: HashMap<usize, Box<AsyncCleanupHookEntry>>,
    module_filename: CString,
}

impl std::ops::Deref for NapiEnv {
    type Target = NapiSharedState;
    fn deref(&self) -> &Self::Target {
        unsafe { &*self.shared }
    }
}

impl std::ops::DerefMut for NapiEnv {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.shared }
    }
}

#[repr(transparent)]
struct SyncNodeVersion(napi_node_version);
unsafe impl Sync for SyncNodeVersion {}

static NODE_RELEASE_CSTR: &CStr = c"node";
static NODE_VERSION_STRUCT: SyncNodeVersion = SyncNodeVersion(napi_node_version {
    major: EnoNodeVersion::MAJOR,
    minor: EnoNodeVersion::MINOR,
    patch: EnoNodeVersion::PATCH,
    release: NODE_RELEASE_CSTR.as_ptr(),
});

static MODULE_CACHE: Mutex<Option<HashMap<PathBuf, RegisteredModule>>> = Mutex::new(None);
static LOADED_LIBS: Mutex<Option<HashMap<PathBuf, &'static Library>>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct RegisteredModule {
    reg_func: Option<napi_addon_register_func>,
}

thread_local! {
    static NAPI_SHARED: RefCell<HashMap<usize, *mut NapiSharedState>> = RefCell::new(HashMap::new());
    static PENDING_CTOR_MODULE: RefCell<Option<RegisteredModule>> = RefCell::new(None);
}

impl NapiSharedState {
    fn new(vm: &JsVm) -> *mut Self {
        let alloc_perm = |v: JsValue| {
            Box::into_raw(Box::new(NapiValueBox { root: v.root() }))
        };
        let shared = Box::into_raw(Box::new(Self {
            vm: vm.clone(),
            alive: true,
            next_id: 1,
            next_scope_id: 1,
            scopes: Vec::new(),
            unscoped_handles: Vec::new(),
            pending_exception: None,
            val_undefined: alloc_perm(vm.undefined()),
            val_null: alloc_perm(vm.null()),
            val_true: alloc_perm(vm.bool(true)),
            val_false: alloc_perm(vm.bool(false)),
            finalizers: HashMap::new(),
            wraps: HashMap::new(),
            deferred_boxes: HashSet::new(),
            active_tsfns: HashMap::new(),
            external_memory: 0,
            module_envs: Vec::new(),
            default_env: ptr::null_mut(),
        }));
        let default_env = unsafe { (*shared).alloc_module_env("") };
        unsafe { (*shared).default_env = default_env };
        shared
    }

    fn alloc_module_env(&mut self, filename: &str) -> *mut NapiEnv {
        let empty_msg = CString::new("").unwrap();
        let fname = CString::new(filename.as_bytes()).unwrap_or_else(|_| CString::new("").unwrap());
        let mut boxed = Box::new(NapiEnv {
            shared: self as *mut NapiSharedState,
            last_error_code: napi_ok,
            last_error_msg: empty_msg,
            last_error_info: napi_extended_error_info {
                error_message: ptr::null(),
                engine_reserved: ptr::null_mut(),
                engine_error_code: 0,
                error_code: napi_ok,
            },
            instance_data: None,
            cleanup_hooks: Vec::new(),
            async_cleanup_hooks: HashMap::new(),
            module_filename: fname,
        });
        boxed.last_error_info.error_message = boxed.last_error_msg.as_ptr();
        let ptr = Box::into_raw(boxed);
        self.module_envs.push(ptr);
        ptr
    }

    fn push_scope(&mut self, escapable: bool) -> usize {
        let id = self.next_scope_id;
        self.next_scope_id += 1;
        self.scopes.push(HandleScope {
            id,
            handles: Vec::new(),
            escapable,
            escaped: false,
        });
        id
    }

    fn pop_scope(&mut self, expected_id: usize) -> bool {
        let Some(top) = self.scopes.last() else {
            return false;
        };
        if top.id != expected_id {
            return false;
        }
        let scope = self.scopes.pop().unwrap();
        for ptr in scope.handles {
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
        true
    }

    fn wrap_val(&mut self, val: JsValue) -> napi_value {
        let boxed = Box::into_raw(Box::new(NapiValueBox { root: val.root() }));
        if let Some(scope) = self.scopes.last_mut() {
            scope.handles.push(boxed);
        } else {
            self.unscoped_handles.push(boxed);
        }
        boxed.cast()
    }

    fn escape_to_parent(&mut self, scope_id: usize, val: JsValue) -> Result<napi_value, napi_status> {
        let Some(top) = self.scopes.last_mut() else {
            return Err(napi_handle_scope_mismatch);
        };
        if top.id != scope_id || !top.escapable {
            return Err(napi_handle_scope_mismatch);
        }
        if top.escaped {
            return Err(napi_escape_called_twice);
        }
        top.escaped = true;
        let boxed = Box::into_raw(Box::new(NapiValueBox { root: val.root() }));
        if self.scopes.len() >= 2 {
            let parent_idx = self.scopes.len() - 2;
            self.scopes[parent_idx].handles.push(boxed);
        } else {
            self.unscoped_handles.push(boxed);
        }
        Ok(boxed.cast())
    }

    fn next_uid(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn run_finalizer_id(&mut self, fin_id: u64) {
        if let Some(mut wrap) = self.wraps.remove(&fin_id) {
            wrap.guard.take();
            if let Some(cb) = wrap.cb {
                unsafe { cb(wrap.env.cast(), wrap.native_data, wrap.hint) };
            }
            return;
        }
        if let Some(rec) = self.finalizers.remove(&fin_id) {
            if let Some(cb) = rec.cb {
                unsafe { cb(rec.env.cast(), rec.native_data, rec.hint) };
            }
        }
    }

    fn shutdown(&mut self) {
        if !self.alive {
            return;
        }
        self.alive = false;

        // 1. Run env cleanup hooks in LIFO order across module envs
        for &mod_ptr in self.module_envs.iter().rev() {
            let me = unsafe { &mut *mod_ptr };
            let hooks = std::mem::take(&mut me.cleanup_hooks);
            for (cb_opt, arg) in hooks.into_iter().rev() {
                if let Some(cb) = cb_opt {
                    unsafe { cb(arg) };
                }
            }
            let mut async_keys: Vec<usize> = me.async_cleanup_hooks.keys().copied().collect();
            for key in async_keys.drain(..) {
                if let Some(entry) = me.async_cleanup_hooks.get_mut(&key) {
                    if !entry.removed {
                        let h_ptr = ((&mut **entry) as *mut AsyncCleanupHookEntry)
                            .cast::<napi_async_cleanup_hook_handle__>();
                        unsafe { (entry.hook)(h_ptr, entry.arg) };
                    }
                }
            }
        }

        // 2. Drain JS GC finalizers & run remaining wrap/external finalizers
        self.vm.drain_finalizers();
        let remaining_wraps: Vec<u64> = self.wraps.keys().copied().collect();
        for id in remaining_wraps {
            self.run_finalizer_id(id);
        }
        let remaining_fins: Vec<u64> = self.finalizers.keys().copied().collect();
        for id in remaining_fins {
            self.run_finalizer_id(id);
        }

        // 3. Clean up per-module instance_data finalizers
        for &mod_ptr in self.module_envs.iter().rev() {
            let me = unsafe { &mut *mod_ptr };
            if let Some((data, cb_opt, hint)) = me.instance_data.take() {
                if let Some(cb) = cb_opt {
                    unsafe { cb(mod_ptr.cast(), data, hint) };
                }
            }
        }

        // 4. Release any remaining TSFN handles
        let tsfns = std::mem::take(&mut self.active_tsfns);
        for (_ptr, arc) in tsfns {
            arc.active_ptr.store(false, Ordering::Release);
            let mut st = arc.inner.lock().unwrap();
            st.closing = true;
            arc.cv.notify_all();
        }

        // 5. Drop all rooted JS handles before LibGC Heap::~Heap() runs
        self.pending_exception = None;
        while let Some(top) = self.scopes.pop() {
            for p in top.handles {
                unsafe { drop(Box::from_raw(p)) };
            }
        }
        for p in self.unscoped_handles.drain(..) {
            unsafe { drop(Box::from_raw(p)) };
        }
        for p in [self.val_undefined, self.val_null, self.val_true, self.val_false] {
            if !p.is_null() {
                unsafe { drop(Box::from_raw(p)) };
            }
        }
        self.val_undefined = ptr::null_mut();
        self.val_null = ptr::null_mut();
        self.val_true = ptr::null_mut();
        self.val_false = ptr::null_mut();

        // 6. Free per-module NapiEnv structs
        let mods = std::mem::take(&mut self.module_envs);
        for mod_ptr in mods {
            unsafe { drop(Box::from_raw(mod_ptr)) };
        }
        self.default_env = ptr::null_mut();
    }
}

impl NapiEnv {
    fn set_error(&mut self, code: napi_status, msg: &str) -> napi_status {
        self.last_error_code = code;
        self.last_error_msg = CString::new(msg).unwrap_or_else(|_| CString::new("N-API error").unwrap());
        self.last_error_info = napi_extended_error_info {
            error_message: self.last_error_msg.as_ptr(),
            engine_reserved: ptr::null_mut(),
            engine_error_code: 0,
            error_code: code,
        };
        code
    }

    fn clear_error(&mut self) {
        self.last_error_code = napi_ok;
        self.last_error_info.error_code = napi_ok;
    }

    fn set_js_exception(&mut self, err: JsValue) -> napi_status {
        self.pending_exception = Some(err.root());
        self.set_error(napi_pending_exception, "Pending JavaScript exception")
    }
}

fn ensure_shared_state(vm: &JsVm) -> *mut NapiSharedState {
    let key = vm.dispatch_id();
    if let Some(existing) = NAPI_SHARED.with(|m| m.borrow().get(&key).copied()) {
        return existing;
    }
    let shared_ptr = NapiSharedState::new(vm);
    NAPI_SHARED.with(|m| {
        m.borrow_mut().insert(key, shared_ptr);
    });

    vm.set_finalize_hook(move |fin_id| {
        NAPI_SHARED.with(|m| {
            if let Some(&sp) = m.borrow().get(&key) {
                unsafe { (*sp).run_finalizer_id(fin_id) };
            }
        });
    });

    vm.on_destroy(Box::new(move || {
        let taken = NAPI_SHARED.with(|m| m.borrow_mut().remove(&key));
        if let Some(sp) = taken {
            unsafe {
                (*sp).shutdown();
                drop(Box::from_raw(sp));
            }
        }
    }));

    shared_ptr
}

pub fn ensure_napi_env(vm: &JsVm) -> napi_env {
    let sp = ensure_shared_state(vm);
    unsafe { (*sp).default_env.cast() }
}

pub fn drain_napi_work(vm: &JsVm) {
    vm.drain_finalizers();
}

// ---- Addon Loading Entrypoint ----

pub fn load_napi_module(
    vm: &JsVm,
    module_obj: JsValue,
    filename: &str,
) -> Result<JsValue, JsValue> {
    let sp = ensure_shared_state(vm);
    let abs_path = std::fs::canonicalize(filename).unwrap_or_else(|_| PathBuf::from(filename));
    let abs_str = abs_path.to_string_lossy();
    let env_ptr = unsafe { (*sp).alloc_module_env(&abs_str) }.cast::<napi_env__>();
    let e = unsafe { &mut *env_ptr.cast::<NapiEnv>() };

    let reg_entry = load_or_lookup_addon(&abs_path)
        .map_err(|msg| vm.create_error(ErrorKind::Error, &msg, None))?;

    let scope_id = e.push_scope(false);
    let initial_exports = vm
        .get(module_obj, "exports")
        .unwrap_or_else(|_| vm.create_object());
    let exports_handle = e.wrap_val(initial_exports);

    let reg_fn = reg_entry
        .reg_func
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Module did not register a N-API entry point", None))?;

    let ret_handle = unsafe { reg_fn(env_ptr, exports_handle) };

    let pending_exc = e.pending_exception.take();
    let result_js = if !ret_handle.is_null() {
        Some(unsafe { val_from_handle(ret_handle) }.root())
    } else {
        None
    };

    e.pop_scope(scope_id);
    vm.drain_microtasks();

    if let Some(exc) = pending_exc {
        return Err(exc.value());
    }

    if let Some(ret_root) = result_js {
        let val = ret_root.value();
        let _ = vm.set(module_obj, "exports", val);
        Ok(val)
    } else {
        Ok(vm
            .get(module_obj, "exports")
            .unwrap_or_else(|_| vm.undefined()))
    }
}

fn load_or_lookup_addon(path: &Path) -> Result<RegisteredModule, String> {
    ensure_napi_symbols_linked();

    if let Some(cached) = MODULE_CACHE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(path).copied())
    {
        return Ok(cached);
    }

    PENDING_CTOR_MODULE.with(|c| *c.borrow_mut() = None);

    let lib = unsafe { Library::new(path) }
        .map_err(|e| format!("Failed loading native module '{}': {e}", path.display()))?;

    // Standard N-API v1..v10 exported symbol takes precedence if present (or constructor registration).
    let reg_from_sym: Option<napi_addon_register_func> = unsafe {
        lib.get::<napi_addon_register_func>(b"napi_register_module_v1\0")
            .ok()
            .map(|sym| *sym)
    };

    let ctor_reg = PENDING_CTOR_MODULE.with(|c| c.borrow_mut().take());
    let reg = if let Some(f) = reg_from_sym {
        RegisteredModule { reg_func: Some(f) }
    } else if let Some(cr) = ctor_reg {
        cr
    } else {
        return Err(format!(
            "Native addon '{}' is not a valid Node-API module (missing napi_register_module_v1)",
            path.display()
        ));
    };

    let leaked_lib: &'static Library = Box::leak(Box::new(lib));
    LOADED_LIBS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(path.to_path_buf(), leaked_lib);
    MODULE_CACHE
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(path.to_path_buf(), reg);

    Ok(reg)
}

// ---- Pointer & Helper Utilities ----

#[inline]
unsafe fn val_from_handle(h: napi_value) -> JsValue {
    let box_ref = unsafe { &*h.cast::<NapiValueBox>() };
    box_ref.root.value()
}

#[inline]
unsafe fn env_mut<'a>(env: napi_env) -> Result<&'a mut NapiEnv, napi_status> {
    if env.is_null() {
        return Err(napi_invalid_arg);
    }
    let e = unsafe { &mut *env.cast::<NapiEnv>() };
    e.clear_error();
    Ok(e)
}

#[inline]
unsafe fn env_checked<'a>(env: napi_env) -> Result<&'a mut NapiEnv, napi_status> {
    let e = unsafe { env_mut(env)? };
    if e.pending_exception.is_some() {
        return Err(e.set_error(napi_pending_exception, "Pending JavaScript exception"));
    }
    Ok(e)
}

macro_rules! try_env {
    ($env:expr) => {
        match unsafe { env_checked($env) } {
            Ok(e) => e,
            Err(code) => return code,
        }
    };
}

macro_rules! check_arg {
    ($e:expr, $cond:expr) => {
        if !($cond) {
            return $e.set_error(napi_invalid_arg, "Invalid argument");
        }
    };
}

unsafe fn read_utf8_input(ptr: *const c_char, len: usize) -> Result<String, napi_status> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err(napi_invalid_arg);
    }
    let bytes = if len == NAPI_AUTO_LENGTH {
        unsafe { CStr::from_ptr(ptr) }.to_bytes()
    } else {
        unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }
    };
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

unsafe fn read_latin1_input(ptr: *const c_char, len: usize) -> Result<String, napi_status> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err(napi_invalid_arg);
    }
    let bytes = if len == NAPI_AUTO_LENGTH {
        unsafe { CStr::from_ptr(ptr) }.to_bytes()
    } else {
        unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }
    };
    Ok(bytes.iter().map(|&b| b as char).collect())
}

unsafe fn read_utf16_input(ptr: *const u16, len: usize) -> Result<String, napi_status> {
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err(napi_invalid_arg);
    }
    let slice = if len == NAPI_AUTO_LENGTH {
        let mut n = 0usize;
        while unsafe { *ptr.add(n) } != 0 {
            n += 1;
        }
        unsafe { std::slice::from_raw_parts(ptr, n) }
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    Ok(String::from_utf16_lossy(slice))
}

unsafe fn read_opt_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
}

fn make_napi_callback(
    vm: &JsVm,
    env_raw: *mut NapiEnv,
    name: &str,
    cb: napi_callback,
    data: *mut c_void,
) -> Result<JsValue, JsValue> {
    vm.create_function(name, 0, move |vm, this, args| {
        invoke_napi_callback(vm, env_raw, this, args, cb, data)
    })
}

fn make_napi_constructor(
    vm: &JsVm,
    env_raw: *mut NapiEnv,
    name: &str,
    cb: napi_callback,
    data: *mut c_void,
) -> Result<JsValue, JsValue> {
    vm.create_constructor(name, 0, move |vm, this, args| {
        invoke_napi_callback(vm, env_raw, this, args, cb, data)
    })
}

fn invoke_napi_callback(
    vm: &JsVm,
    env_raw: *mut NapiEnv,
    this: JsValue,
    args: &[JsValue],
    cb: napi_callback,
    data: *mut c_void,
) -> Result<JsValue, JsValue> {
    let e = unsafe { &mut *env_raw };
    let scope_id = e.push_scope(false);
    let mut frame = CallbackInfoFrame {
        this_val: this,
        args: args.to_vec(),
        data,
        new_target: vm.new_target(),
    };
    let info_ptr = (&mut frame as *mut CallbackInfoFrame).cast::<napi_callback_info__>();
    let env_ptr = env_raw.cast::<napi_env__>();

    let ret_handle = unsafe { cb(env_ptr, info_ptr) };

    let ret_root = if !ret_handle.is_null() {
        Some(unsafe { val_from_handle(ret_handle) }.root())
    } else {
        None
    };
    let exc_root = e.pending_exception.take();
    e.pop_scope(scope_id);

    if let Some(err) = exc_root {
        return Err(err.value());
    }
    Ok(ret_root.map(|r| r.value()).unwrap_or_else(|| vm.undefined()))
}

fn property_desc_spec(e: &mut NapiEnv, desc: &napi_property_descriptor) -> PropDescSpec {
    let attrs = desc.attributes;
    let writable = (attrs & napi_writable) != 0;
    let enumerable = (attrs & napi_enumerable) != 0;
    let configurable = (attrs & napi_configurable) != 0;

    let env_raw = e as *mut NapiEnv;
    let prop_name = if !desc.utf8name.is_null() {
        unsafe { read_opt_cstr(desc.utf8name) }.unwrap_or_default()
    } else {
        String::new()
    };

    if let Some(method_cb) = desc.method {
        let fn_val = make_napi_callback(&e.vm, env_raw, &prop_name, method_cb, desc.data)
            .unwrap_or_else(|_| e.vm.undefined());
        return PropDescSpec {
            value: Some(fn_val),
            getter: None,
            setter: None,
            writable,
            enumerable,
            configurable,
        };
    }

    if desc.getter.is_some() || desc.setter.is_some() {
        let getter = desc.getter.and_then(|g| {
            make_napi_callback(&e.vm, env_raw, &format!("get {prop_name}"), g, desc.data).ok()
        });
        let setter = desc.setter.and_then(|s| {
            make_napi_callback(&e.vm, env_raw, &format!("set {prop_name}"), s, desc.data).ok()
        });
        return PropDescSpec {
            value: None,
            getter,
            setter,
            writable: false,
            enumerable,
            configurable,
        };
    }

    let val = if desc.value.is_null() {
        e.vm.undefined()
    } else {
        unsafe { val_from_handle(desc.value) }
    };
    PropDescSpec {
        value: Some(val),
        getter: None,
        setter: None,
        writable,
        enumerable,
        configurable,
    }
}

fn define_one_property(
    e: &mut NapiEnv,
    target: JsValue,
    desc: &napi_property_descriptor,
) -> Result<(), JsValue> {
    let key = if !desc.name.is_null() {
        unsafe { val_from_handle(desc.name) }
    } else if !desc.utf8name.is_null() {
        let s = unsafe { CStr::from_ptr(desc.utf8name) }.to_string_lossy();
        e.vm.string(&s)
    } else {
        return Err(e.vm.create_error(ErrorKind::TypeError, "Property name missing", None));
    };
    let spec = property_desc_spec(e, desc);
    e.vm.define_prop_val(target, key, spec)
}

fn typedarray_elem_size(ta_kind: i32) -> Option<usize> {
    match ta_kind {
        0 | 1 | 2 => Some(1),
        3 | 4 => Some(2),
        5 | 6 | 7 => Some(4),
        8 | 9 | 10 => Some(8),
        _ => None,
    }
}

fn wrap_as_buffer(vm: &JsVm, ab: JsValue, byte_offset: usize, byte_len: usize) -> Result<JsValue, JsValue> {
    let ta = vm.create_typed_array(1, byte_len, ab, byte_offset)?;
    if let Ok(buf_ctor) = vm.get(vm.global(), "Buffer") {
        if let Ok(buf_proto) = vm.get(buf_ctor, "prototype") {
            let _ = vm.set_prototype(ta, buf_proto);
        }
    }
    Ok(ta)
}

fn make_js_error(vm: &JsVm, kind: ErrorKind, code: Option<&str>, msg: &str) -> JsValue {
    vm.create_error(kind, msg, code)
}

fn error_from_napi_vals(
    e: &mut NapiEnv,
    kind: ErrorKind,
    code_h: napi_value,
    msg_h: napi_value,
) -> Result<JsValue, napi_status> {
    if msg_h.is_null() {
        return Err(e.set_error(napi_string_expected, "Expected message string"));
    }
    let msg_val = unsafe { val_from_handle(msg_h) };
    if msg_val.kind() != ValueKind::String {
        return Err(e.set_error(napi_string_expected, "Error message must be a string"));
    }
    let msg_str = msg_val.as_string().unwrap_or_default();

    let code_str = if !code_h.is_null() {
        let code_val = unsafe { val_from_handle(code_h) };
        if code_val.kind() != ValueKind::Undefined {
            if code_val.kind() != ValueKind::String {
                return Err(e.set_error(napi_string_expected, "Error code must be a string"));
            }
            code_val.as_string()
        } else {
            None
        }
    } else {
        None
    };

    Ok(make_js_error(&e.vm, kind, code_str.as_deref(), &msg_str))
}

unsafe fn create_error_impl(
    env: napi_env,
    kind: ErrorKind,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    match error_from_napi_vals(e, kind, code, msg) {
        Ok(err_val) => {
            unsafe { *result = e.wrap_val(err_val) };
            napi_ok
        }
        Err(st) => st,
    }
}

unsafe fn throw_error_impl(
    env: napi_env,
    kind: ErrorKind,
    code: *const c_char,
    msg: *const c_char,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !msg.is_null());
    let msg_s = unsafe { CStr::from_ptr(msg) }.to_string_lossy().into_owned();
    let code_s = unsafe { read_opt_cstr(code) };
    let err = make_js_error(&e.vm, kind, code_s.as_deref(), &msg_s);
    e.pending_exception = Some(err.root());
    napi_ok
}

// =========================================================================
// EXPORTED C ABI FUNCTIONS (v1 - v10)
// =========================================================================

// ---- Module Registration & Version ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_module_register(mod_: *mut napi_module) {
    if mod_.is_null() {
        return;
    }
    let m = unsafe { &*mod_ };
    PENDING_CTOR_MODULE.with(|c| {
        *c.borrow_mut() = Some(RegisteredModule {
            reg_func: m.nm_register_func,
        });
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_last_error_info(
    env: napi_env,
    result: *mut *const napi_extended_error_info,
) -> napi_status {
    if env.is_null() || result.is_null() {
        return napi_invalid_arg;
    }
    let e = unsafe { &*env.cast::<NapiEnv>() };
    unsafe { *result = &e.last_error_info as *const napi_extended_error_info };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_version(env: node_api_basic_env, result: *mut u32) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe { *result = NAPI_CURRENT_VERSION };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_node_version(
    env: node_api_basic_env,
    version: *mut *const napi_node_version,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !version.is_null());
    unsafe { *version = &NODE_VERSION_STRUCT.0 as *const napi_node_version };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_get_module_file_name(
    env: node_api_basic_env,
    result: *mut *const c_char,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe { *result = e.module_filename.as_ptr() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_uv_event_loop(
    env: napi_env,
    loop_: *mut *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !loop_.is_null());
    unsafe { *loop_ = ptr::null_mut() };
    e.set_error(napi_generic_failure, "libuv event loop is not used in Eno")
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_error(
    location: *const c_char,
    location_len: usize,
    message: *const c_char,
    message_len: usize,
) -> ! {
    let loc = unsafe { read_utf8_input(location, location_len) }.unwrap_or_default();
    let msg = unsafe { read_utf8_input(message, message_len) }.unwrap_or_default();
    eprintln!("FATAL ERROR: {loc}: {msg}");
    std::process::abort();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_exception(env: napi_env, err: napi_value) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !err.is_null());
    let val = unsafe { val_from_handle(err) };
    let msg = e.vm.format_error(val);
    eprintln!("Uncaught {msg}");
    napi_ok
}

// ---- Singletons ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_undefined(env: napi_env, result: *mut napi_value) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe { *result = e.val_undefined.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_null(env: napi_env, result: *mut napi_value) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe { *result = e.val_null.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_global(env: napi_env, result: *mut napi_value) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let g = e.vm.global();
    unsafe { *result = e.wrap_val(g) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_boolean(
    env: napi_env,
    value: bool,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe {
        *result = if value { e.val_true } else { e.val_false }.cast();
    }
    napi_ok
}

// ---- Primitives & Strings & Symbols & Errors ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_object(env: napi_env, result: *mut napi_value) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let obj = e.vm.create_object();
    unsafe { *result = e.wrap_val(obj) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array(env: napi_env, result: *mut napi_value) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let arr = e.vm.create_array(&[]);
    unsafe { *result = e.wrap_val(arr) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array_with_length(
    env: napi_env,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let arr = e.vm.create_array(&[]);
    let _ = e.vm.set(arr, "length", e.vm.number(length as f64));
    unsafe { *result = e.wrap_val(arr) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_double(
    env: napi_env,
    value: f64,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let v = e.vm.number(value);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int32(
    env: napi_env,
    value: i32,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let v = e.vm.int32(value);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_uint32(
    env: napi_env,
    value: u32,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let v = e.vm.number(value as f64);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int64(
    env: napi_env,
    value: i64,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let v = e.vm.number(value as f64);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf8(
    env: napi_env,
    str_: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let s = match unsafe { read_utf8_input(str_, length) } {
        Ok(s) => s,
        Err(c) => return e.set_error(c, "Invalid string argument"),
    };
    let v = e.vm.string(&s);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_latin1(
    env: napi_env,
    str_: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let s = match unsafe { read_latin1_input(str_, length) } {
        Ok(s) => s,
        Err(c) => return e.set_error(c, "Invalid latin1 string"),
    };
    let v = e.vm.string(&s);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf16(
    env: napi_env,
    str_: *const u16,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let s = match unsafe { read_utf16_input(str_, length) } {
        Ok(s) => s,
        Err(c) => return e.set_error(c, "Invalid utf16 string"),
    };
    let v = e.vm.string(&s);
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_latin1(
    env: napi_env,
    str_: *mut c_char,
    length: usize,
    finalize_callback: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
    copied: *mut bool,
) -> napi_status {
    let status = unsafe { napi_create_string_latin1(env, str_, length, result) };
    if status != napi_ok {
        return status;
    }
    if !copied.is_null() {
        unsafe { *copied = true };
    } else if let Some(cb) = finalize_callback {
        unsafe { cb(env, str_.cast(), finalize_hint) };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_utf16(
    env: napi_env,
    str_: *mut u16,
    length: usize,
    finalize_callback: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
    copied: *mut bool,
) -> napi_status {
    let status = unsafe { napi_create_string_utf16(env, str_, length, result) };
    if status != napi_ok {
        return status;
    }
    if !copied.is_null() {
        unsafe { *copied = true };
    } else if let Some(cb) = finalize_callback {
        unsafe { cb(env, str_.cast(), finalize_hint) };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_latin1(
    env: napi_env,
    str_: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    unsafe { napi_create_string_latin1(env, str_, length, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf8(
    env: napi_env,
    str_: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    unsafe { napi_create_string_utf8(env, str_, length, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf16(
    env: napi_env,
    str_: *const u16,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    unsafe { napi_create_string_utf16(env, str_, length, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_symbol(
    env: napi_env,
    description: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let sym_fn = match e.vm.get(e.vm.global(), "Symbol") {
        Ok(v) => v,
        Err(err) => return e.set_js_exception(err),
    };
    let args = if description.is_null() {
        Vec::new()
    } else {
        vec![unsafe { val_from_handle(description) }]
    };
    match e.vm.call(sym_fn, e.vm.undefined(), &args) {
        Ok(sym) => {
            unsafe { *result = e.wrap_val(sym) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_symbol_for(
    env: napi_env,
    utf8description: *const c_char,
    length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let desc = match unsafe { read_utf8_input(utf8description, length) } {
        Ok(s) => s,
        Err(c) => return e.set_error(c, "Invalid symbol description"),
    };
    let sym_fn = match e.vm.get(e.vm.global(), "Symbol") {
        Ok(v) => v,
        Err(err) => return e.set_js_exception(err),
    };
    let for_fn = match e.vm.get(sym_fn, "for") {
        Ok(v) => v,
        Err(err) => return e.set_js_exception(err),
    };
    match e.vm.call(for_fn, sym_fn, &[e.vm.string(&desc)]) {
        Ok(sym) => {
            unsafe { *result = e.wrap_val(sym) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_function(
    env: napi_env,
    utf8name: *const c_char,
    length: usize,
    cb: Option<napi_callback>,
    data: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null() && cb.is_some());
    let name = if utf8name.is_null() {
        String::new()
    } else {
        unsafe { read_utf8_input(utf8name, length) }.unwrap_or_default()
    };
    let env_raw = e as *mut NapiEnv;
    match make_napi_callback(&e.vm, env_raw, &name, cb.unwrap(), data) {
        Ok(f) => {
            unsafe { *result = e.wrap_val(f) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_error(
    env: napi_env,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
) -> napi_status {
    unsafe { create_error_impl(env, ErrorKind::Error, code, msg, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_type_error(
    env: napi_env,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
) -> napi_status {
    unsafe { create_error_impl(env, ErrorKind::TypeError, code, msg, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_range_error(
    env: napi_env,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
) -> napi_status {
    unsafe { create_error_impl(env, ErrorKind::RangeError, code, msg, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_syntax_error(
    env: napi_env,
    code: napi_value,
    msg: napi_value,
    result: *mut napi_value,
) -> napi_status {
    unsafe { create_error_impl(env, ErrorKind::SyntaxError, code, msg, result) }
}

// ---- Value Inspection & Extraction ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_typeof(
    env: napi_env,
    value: napi_value,
    result: *mut napi_valuetype,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let t = if e.vm.external_slot(v).is_some() {
        napi_external
    } else {
        match v.kind() {
            ValueKind::Undefined => napi_undefined,
            ValueKind::Null => napi_null,
            ValueKind::Boolean => napi_boolean,
            ValueKind::Int32 | ValueKind::Double => napi_number,
            ValueKind::String => napi_string,
            ValueKind::Symbol => napi_symbol,
            ValueKind::BigInt => napi_bigint,
            ValueKind::Function => napi_function,
            ValueKind::Array
            | ValueKind::Promise
            | ValueKind::Error
            | ValueKind::ArrayBuffer
            | ValueKind::TypedArray
            | ValueKind::Object => napi_object,
        }
    };
    unsafe { *result = t };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_double(
    env: napi_env,
    value: napi_value,
    result: *mut f64,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(n) = v.as_f64() else {
        return e.set_error(napi_number_expected, "Number expected");
    };
    unsafe { *result = n };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int32(
    env: napi_env,
    value: napi_value,
    result: *mut i32,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(n) = v.as_f64() else {
        return e.set_error(napi_number_expected, "Number expected");
    };
    let i = if n.is_finite() {
        n.trunc() as i64 as i32
    } else {
        0
    };
    unsafe { *result = i };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_uint32(
    env: napi_env,
    value: napi_value,
    result: *mut u32,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(n) = v.as_f64() else {
        return e.set_error(napi_number_expected, "Number expected");
    };
    let u = if n.is_finite() {
        n.trunc() as i64 as u32
    } else {
        0
    };
    unsafe { *result = u };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int64(
    env: napi_env,
    value: napi_value,
    result: *mut i64,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(n) = v.as_f64() else {
        return e.set_error(napi_number_expected, "Number expected");
    };
    let i = if n.is_finite() { n.trunc() as i64 } else { 0 };
    unsafe { *result = i };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bool(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    if !v.is_bool() {
        return e.set_error(napi_boolean_expected, "Boolean expected");
    }
    unsafe { *result = v.to_bool() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf8(
    env: napi_env,
    value: napi_value,
    buf: *mut c_char,
    bufsize: usize,
    result: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(s) = v.as_string() else {
        return e.set_error(napi_string_expected, "String expected");
    };
    if buf.is_null() {
        check_arg!(e, !result.is_null());
        unsafe { *result = s.len() };
        return napi_ok;
    }
    if bufsize == 0 {
        if !result.is_null() {
            unsafe { *result = 0 };
        }
        return napi_ok;
    }
    let max_copy = bufsize - 1;
    let mut copy_len = s.len().min(max_copy);
    while copy_len > 0 && !s.is_char_boundary(copy_len) {
        copy_len -= 1;
    }
    unsafe {
        if copy_len > 0 {
            ptr::copy_nonoverlapping(s.as_ptr(), buf.cast::<u8>(), copy_len);
        }
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_latin1(
    env: napi_env,
    value: napi_value,
    buf: *mut c_char,
    bufsize: usize,
    result: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(s) = v.as_string() else {
        return e.set_error(napi_string_expected, "String expected");
    };
    let latin1: Vec<u8> = s.chars().map(|c| (c as u32 & 0xFF) as u8).collect();
    if buf.is_null() {
        check_arg!(e, !result.is_null());
        unsafe { *result = latin1.len() };
        return napi_ok;
    }
    if bufsize == 0 {
        if !result.is_null() {
            unsafe { *result = 0 };
        }
        return napi_ok;
    }
    let copy_len = latin1.len().min(bufsize - 1);
    unsafe {
        if copy_len > 0 {
            ptr::copy_nonoverlapping(latin1.as_ptr(), buf.cast::<u8>(), copy_len);
        }
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf16(
    env: napi_env,
    value: napi_value,
    buf: *mut u16,
    bufsize: usize,
    result: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(s) = v.as_string() else {
        return e.set_error(napi_string_expected, "String expected");
    };
    let utf16: Vec<u16> = s.encode_utf16().collect();
    if buf.is_null() {
        check_arg!(e, !result.is_null());
        unsafe { *result = utf16.len() };
        return napi_ok;
    }
    if bufsize == 0 {
        if !result.is_null() {
            unsafe { *result = 0 };
        }
        return napi_ok;
    }
    let copy_len = utf16.len().min(bufsize - 1);
    unsafe {
        if copy_len > 0 {
            ptr::copy_nonoverlapping(utf16.as_ptr(), buf, copy_len);
        }
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
    }
    napi_ok
}

// ---- Coercion ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_bool(
    env: napi_env,
    value: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let b = unsafe { val_from_handle(value) }.to_bool();
    unsafe { *result = if b { e.val_true } else { e.val_false }.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_number(
    env: napi_env,
    value: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let num_fn = match e.vm.get(e.vm.global(), "Number") {
        Ok(f) => f,
        Err(err) => return e.set_js_exception(err),
    };
    match e.vm.call(num_fn, e.vm.undefined(), &[v]) {
        Ok(res) => {
            unsafe { *result = e.wrap_val(res) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_object(
    env: napi_env,
    value: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    if v.is_nullish() {
        let err = e.vm.create_error(ErrorKind::TypeError, "Cannot convert undefined or null to object", None);
        return e.set_js_exception(err);
    }
    let obj_fn = match e.vm.get(e.vm.global(), "Object") {
        Ok(f) => f,
        Err(err) => return e.set_js_exception(err),
    };
    match e.vm.call(obj_fn, e.vm.undefined(), &[v]) {
        Ok(res) => {
            unsafe { *result = e.wrap_val(res) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_string(
    env: napi_env,
    value: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    match e.vm.to_utf8(v) {
        Ok(s) => {
            let sv = e.vm.string(&s);
            unsafe { *result = e.wrap_val(sv) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

// ---- Prototype, Properties, Elements, Object Integrity ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_prototype(
    env: napi_env,
    object: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(object) };
    if !v.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let obj_ctor = match e.vm.get(e.vm.global(), "Object") {
        Ok(o) => o,
        Err(err) => return e.set_js_exception(err),
    };
    let get_proto = match e.vm.get(obj_ctor, "getPrototypeOf") {
        Ok(f) => f,
        Err(err) => return e.set_js_exception(err),
    };
    match e.vm.call(get_proto, obj_ctor, &[v]) {
        Ok(p) => {
            unsafe { *result = e.wrap_val(p) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property_names(
    env: napi_env,
    object: napi_value,
    result: *mut napi_value,
) -> napi_status {
    // Default enumerable properties including prototype chain, excluding symbols, converting numbers
    unsafe {
        napi_get_all_property_names(
            env,
            object,
            0,      // napi_key_include_prototypes
            2 | 16, // napi_key_enumerable | napi_key_skip_symbols
            2,      // napi_key_numbers_to_strings
            result,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_all_property_names(
    env: napi_env,
    object: napi_value,
    key_mode: napi_key_collection_mode,
    key_filter: napi_key_filter,
    key_conversion: napi_key_conversion,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(object) };
    if !v.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let own_only = key_mode == 1; // napi_key_own_only
    let numbers_to_strings = key_conversion == 2; // napi_key_numbers_to_strings
    match e
        .vm
        .get_all_property_names(v, own_only, key_filter as u32, numbers_to_strings)
    {
        Ok(arr) => {
            unsafe { *result = e.wrap_val(arr) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_property(
    env: napi_env,
    object: napi_value,
    key: napi_value,
    value: napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !key.is_null() && !value.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let k = unsafe { val_from_handle(key) };
    let v = unsafe { val_from_handle(value) };
    match e.vm.set_val(obj, k, v) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_property(
    env: napi_env,
    object: napi_value,
    key: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !key.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.has_val(obj, unsafe { val_from_handle(key) }) {
        Ok(b) => {
            unsafe { *result = b };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property(
    env: napi_env,
    object: napi_value,
    key: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !key.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.get_val(obj, unsafe { val_from_handle(key) }) {
        Ok(v) => {
            unsafe { *result = e.wrap_val(v) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_property(
    env: napi_env,
    object: napi_value,
    key: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !key.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.delete_val(obj, unsafe { val_from_handle(key) }) {
        Ok(b) => {
            if !result.is_null() {
                unsafe { *result = b };
            }
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_own_property(
    env: napi_env,
    object: napi_value,
    key: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !key.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.has_own_val(obj, unsafe { val_from_handle(key) }) {
        Ok(b) => {
            unsafe { *result = b };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_named_property(
    env: napi_env,
    object: napi_value,
    utf8name: *const c_char,
    value: napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !utf8name.is_null() && !value.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let k = unsafe { CStr::from_ptr(utf8name) }.to_string_lossy();
    match e.vm.set(obj, &k, unsafe { val_from_handle(value) }) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_named_property(
    env: napi_env,
    object: napi_value,
    utf8name: *const c_char,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !utf8name.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let k = unsafe { CStr::from_ptr(utf8name) }.to_string_lossy();
    let kv = e.vm.string(&k);
    match e.vm.has_val(obj, kv) {
        Ok(b) => {
            unsafe { *result = b };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_named_property(
    env: napi_env,
    object: napi_value,
    utf8name: *const c_char,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !utf8name.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let k = unsafe { CStr::from_ptr(utf8name) }.to_string_lossy();
    match e.vm.get(obj, &k) {
        Ok(v) => {
            unsafe { *result = e.wrap_val(v) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_element(
    env: napi_env,
    object: napi_value,
    index: u32,
    value: napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !value.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.set_index(obj, index, unsafe { val_from_handle(value) }) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_element(
    env: napi_env,
    object: napi_value,
    index: u32,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let key = e.vm.number(index as f64);
    match e.vm.has_val(obj, key) {
        Ok(b) => {
            unsafe { *result = b };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_element(
    env: napi_env,
    object: napi_value,
    index: u32,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.get_index(obj, index) {
        Ok(v) => {
            unsafe { *result = e.wrap_val(v) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_element(
    env: napi_env,
    object: napi_value,
    index: u32,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let key = e.vm.number(index as f64);
    match e.vm.delete_val(obj, key) {
        Ok(b) => {
            if !result.is_null() {
                unsafe { *result = b };
            }
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_properties(
    env: napi_env,
    object: napi_value,
    property_count: usize,
    properties: *const napi_property_descriptor,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && (property_count == 0 || !properties.is_null()));
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    if property_count == 0 {
        return napi_ok;
    }
    let slice = unsafe { std::slice::from_raw_parts(properties, property_count) };
    for desc in slice {
        if let Err(err) = define_one_property(e, obj, desc) {
            return e.set_js_exception(err);
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_freeze(env: napi_env, object: napi_value) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.set_integrity(obj, false) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_seal(env: napi_env, object: napi_value) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null());
    let obj = unsafe { val_from_handle(object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    match e.vm.set_integrity(obj, true) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_type_tag_object(
    env: napi_env,
    value: napi_value,
    type_tag: *const napi_type_tag,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !type_tag.is_null());
    let obj = unsafe { val_from_handle(value) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    if e.vm.get_private_slot(obj, SLOT_TAG_LO).is_some() {
        return e.set_error(napi_invalid_arg, "Object is already type-tagged");
    }
    let tag = unsafe { *type_tag };
    if let Err(err) = e.vm.set_private_slot(obj, SLOT_TAG_LO, tag.lower) {
        return e.set_js_exception(err);
    }
    if let Err(err) = e.vm.set_private_slot(obj, SLOT_TAG_HI, tag.upper) {
        return e.set_js_exception(err);
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_check_object_type_tag(
    env: napi_env,
    value: napi_value,
    type_tag: *const napi_type_tag,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !type_tag.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(value) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let tag = unsafe { *type_tag };
    let matched = match (
        e.vm.get_private_slot(obj, SLOT_TAG_LO),
        e.vm.get_private_slot(obj, SLOT_TAG_HI),
    ) {
        (Some(lo), Some(hi)) => lo == tag.lower && hi == tag.upper,
        _ => false,
    };
    unsafe { *result = matched };
    napi_ok
}

// ---- Arrays, Equality, Calls, Classes ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_array(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    unsafe { *result = val_from_handle(value).is_array() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_array_length(
    env: napi_env,
    value: napi_value,
    result: *mut u32,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    if !v.is_array() {
        return e.set_error(napi_array_expected, "Array expected");
    }
    let len = e.vm.array_len(v).unwrap_or(0) as u32;
    unsafe { *result = len };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_strict_equals(
    env: napi_env,
    lhs: napi_value,
    rhs: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !lhs.is_null() && !rhs.is_null() && !result.is_null());
    let eq = e
        .vm
        .strict_equals(unsafe { val_from_handle(lhs) }, unsafe { val_from_handle(rhs) });
    unsafe { *result = eq };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_function(
    env: napi_env,
    recv: napi_value,
    func: napi_value,
    argc: usize,
    argv: *const napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !recv.is_null() && !func.is_null() && (argc == 0 || !argv.is_null()));
    let fn_val = unsafe { val_from_handle(func) };
    if !fn_val.is_function() {
        return e.set_error(napi_function_expected, "Function expected");
    }
    let this_val = unsafe { val_from_handle(recv) };
    let args: Vec<JsValue> = if argc == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }
            .iter()
            .map(|&h| {
                if h.is_null() {
                    e.vm.undefined()
                } else {
                    unsafe { val_from_handle(h) }
                }
            })
            .collect()
    };
    match e.vm.call(fn_val, this_val, &args) {
        Ok(ret) => {
            if !result.is_null() {
                unsafe { *result = e.wrap_val(ret) };
            }
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_new_instance(
    env: napi_env,
    constructor: napi_value,
    argc: usize,
    argv: *const napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(
        e,
        !constructor.is_null() && !result.is_null() && (argc == 0 || !argv.is_null())
    );
    let ctor_val = unsafe { val_from_handle(constructor) };
    if !ctor_val.is_function() {
        return e.set_error(napi_function_expected, "Constructor function expected");
    }
    let args: Vec<JsValue> = if argc == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(argv, argc) }
            .iter()
            .map(|&h| {
                if h.is_null() {
                    e.vm.undefined()
                } else {
                    unsafe { val_from_handle(h) }
                }
            })
            .collect()
    };
    match e.vm.construct(ctor_val, &args) {
        Ok(inst) => {
            unsafe { *result = e.wrap_val(inst) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_instanceof(
    env: napi_env,
    object: napi_value,
    constructor: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !object.is_null() && !constructor.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(object) };
    let ctor = unsafe { val_from_handle(constructor) };
    if !ctor.is_function() {
        return e.set_error(napi_function_expected, "Constructor expected");
    }
    if !obj.is_object_like() {
        unsafe { *result = false };
        return napi_ok;
    }
    let checker = match e
        .vm
        .eval_script("(o, c) => o instanceof c", "<napi_instanceof>")
    {
        Ok(f) => f,
        Err(err) => return e.set_js_exception(err),
    };
    match e.vm.call(checker, e.vm.undefined(), &[obj, ctor]) {
        Ok(v) => {
            unsafe { *result = v.to_bool() };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_cb_info(
    env: napi_env,
    cbinfo: napi_callback_info,
    argc: *mut usize,
    argv: *mut napi_value,
    this_arg: *mut napi_value,
    data: *mut *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !cbinfo.is_null());
    let frame = unsafe { &*cbinfo.cast::<CallbackInfoFrame>() };

    if !argv.is_null() && !argc.is_null() {
        let cap = unsafe { *argc };
        for i in 0..cap {
            let v = if i < frame.args.len() {
                e.wrap_val(frame.args[i])
            } else {
                e.val_undefined.cast()
            };
            unsafe { *argv.add(i) = v };
        }
    }
    if !argc.is_null() {
        unsafe { *argc = frame.args.len() };
    }
    if !this_arg.is_null() {
        unsafe { *this_arg = e.wrap_val(frame.this_val) };
    }
    if !data.is_null() {
        unsafe { *data = frame.data };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_new_target(
    env: napi_env,
    cbinfo: napi_callback_info,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !cbinfo.is_null() && !result.is_null());
    let frame = unsafe { &*cbinfo.cast::<CallbackInfoFrame>() };
    if frame.new_target.is_undefined() {
        unsafe { *result = ptr::null_mut() };
    } else {
        unsafe { *result = e.wrap_val(frame.new_target) };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_class(
    env: napi_env,
    utf8name: *const c_char,
    length: usize,
    constructor: Option<napi_callback>,
    data: *mut c_void,
    property_count: usize,
    properties: *const napi_property_descriptor,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(
        e,
        !result.is_null()
            && !utf8name.is_null()
            && constructor.is_some()
            && (property_count == 0 || !properties.is_null())
    );
    let name = match unsafe { read_utf8_input(utf8name, length) } {
        Ok(s) => s,
        Err(c) => return e.set_error(c, "Invalid class name"),
    };
    let env_raw = e as *mut NapiEnv;
    let ctor = match make_napi_constructor(&e.vm, env_raw, &name, constructor.unwrap(), data) {
        Ok(c) => c,
        Err(err) => return e.set_js_exception(err),
    };
    let proto = e.vm.get(ctor, "prototype").unwrap_or_else(|_| e.vm.create_object());

    if property_count > 0 {
        let slice = unsafe { std::slice::from_raw_parts(properties, property_count) };
        for desc in slice {
            let target = if (desc.attributes & napi_static) != 0 {
                ctor
            } else {
                proto
            };
            if let Err(err) = define_one_property(e, target, desc) {
                return e.set_js_exception(err);
            }
        }
    }

    unsafe { *result = e.wrap_val(ctor) };
    napi_ok
}

// ---- Scopes & References ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_handle_scope(
    env: napi_env,
    result: *mut napi_handle_scope,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let id = e.push_scope(false);
    unsafe { *result = id as napi_handle_scope };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_handle_scope(
    env: napi_env,
    scope: napi_handle_scope,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let id = scope as usize;
    if !e.pop_scope(id) {
        return e.set_error(napi_handle_scope_mismatch, "Handle scope mismatch");
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_escapable_handle_scope(
    env: napi_env,
    result: *mut napi_escapable_handle_scope,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let id = e.push_scope(true);
    unsafe { *result = id as napi_escapable_handle_scope };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_escapable_handle_scope(
    env: napi_env,
    scope: napi_escapable_handle_scope,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let id = scope as usize;
    if !e.pop_scope(id) {
        return e.set_error(napi_handle_scope_mismatch, "Escapable handle scope mismatch");
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_escape_handle(
    env: napi_env,
    scope: napi_escapable_handle_scope,
    escapee: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !escapee.is_null() && !result.is_null());
    let val = unsafe { val_from_handle(escapee) };
    match e.escape_to_parent(scope as usize, val) {
        Ok(h) => {
            unsafe { *result = h };
            napi_ok
        }
        Err(code) => e.set_error(code, "Escape handle failed"),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_reference(
    env: napi_env,
    value: napi_value,
    initial_refcount: u32,
    result: *mut napi_ref,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let val = unsafe { val_from_handle(value) };
    let state = if initial_refcount > 0 {
        RefState::Strong(val.root())
    } else {
        RefState::Weak(e.vm.create_weak(val))
    };
    let boxed = Box::into_raw(Box::new(NapiRef {
        ref_count: initial_refcount,
        state,
    }));
    unsafe { *result = boxed.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_reference(env: napi_env, ref_: napi_ref) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !ref_.is_null());
    unsafe {
        drop(Box::from_raw(ref_.cast::<NapiRef>()));
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_ref(
    env: napi_env,
    ref_: napi_ref,
    result: *mut u32,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !ref_.is_null());
    let r = unsafe { &mut *ref_.cast::<NapiRef>() };
    r.ref_count = r.ref_count.saturating_add(1);
    if r.ref_count == 1 {
        if let RefState::Weak(weak) = &r.state {
            if let Some(val) = weak.get() {
                r.state = RefState::Strong(val.root());
            } else {
                r.state = RefState::Dead;
            }
        }
    }
    if !result.is_null() {
        unsafe { *result = r.ref_count };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_unref(
    env: napi_env,
    ref_: napi_ref,
    result: *mut u32,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !ref_.is_null());
    let r = unsafe { &mut *ref_.cast::<NapiRef>() };
    if r.ref_count == 0 {
        return e.set_error(napi_generic_failure, "Reference count is already zero");
    }
    r.ref_count -= 1;
    if r.ref_count == 0 {
        if let RefState::Strong(root) = &r.state {
            let weak = e.vm.create_weak(root.value());
            r.state = RefState::Weak(weak);
        }
    }
    if !result.is_null() {
        unsafe { *result = r.ref_count };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_reference_value(
    env: napi_env,
    ref_: napi_ref,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !ref_.is_null() && !result.is_null());
    let r = unsafe { &*ref_.cast::<NapiRef>() };
    let val_opt = match &r.state {
        RefState::Strong(root) => Some(root.value()),
        RefState::Weak(weak) => weak.get(),
        RefState::Dead => None,
    };
    unsafe {
        *result = match val_opt {
            Some(v) => e.wrap_val(v),
            None => ptr::null_mut(),
        };
    }
    napi_ok
}

// ---- External, Wrap, Finalizers ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external(
    env: napi_env,
    data: *mut c_void,
    finalize_cb: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let env_raw = e as *mut NapiEnv;
    let slot_id = e.next_uid();
    let (ext_val, guard) = match e.vm.create_external(slot_id) {
        Ok(pair) => pair,
        Err(err) => return e.set_js_exception(err),
    };
    e.finalizers.insert(
        slot_id,
        FinalizerRecord {
            env: env_raw,
            native_data: data,
            cb: finalize_cb,
            hint: finalize_hint,
            _guard: guard,
        },
    );
    unsafe { *result = e.wrap_val(ext_val) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_external(
    env: napi_env,
    value: napi_value,
    result: *mut *mut c_void,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let Some(slot_id) = e.vm.external_slot(v) else {
        return e.set_error(napi_invalid_arg, "Expected external value");
    };
    let Some(rec) = e.finalizers.get(&slot_id) else {
        return e.set_error(napi_invalid_arg, "External data no longer present");
    };
    unsafe { *result = rec.native_data };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_wrap(
    env: napi_env,
    js_object: napi_value,
    native_object: *mut c_void,
    finalize_cb: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_ref,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !js_object.is_null());
    let obj = unsafe { val_from_handle(js_object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    if e.vm.get_private_slot(obj, SLOT_WRAP).is_some() {
        return e.set_error(napi_invalid_arg, "Object is already wrapped");
    }
    let wrap_id = e.next_uid();
    if let Err(err) = e.vm.set_private_slot(obj, SLOT_WRAP, wrap_id) {
        return e.set_js_exception(err);
    }
    let guard = match e.vm.attach_finalizer(obj, wrap_id) {
        Ok(g) => g,
        Err(err) => {
            e.vm.clear_private_slot(obj, SLOT_WRAP);
            return e.set_js_exception(err);
        }
    };
    let env_raw = e as *mut NapiEnv;
    e.wraps.insert(
        wrap_id,
        WrapRecord {
            env: env_raw,
            native_data: native_object,
            cb: finalize_cb,
            hint: finalize_hint,
            guard,
            finalizer_id: wrap_id,
        },
    );
    if !result.is_null() {
        let weak_ref = Box::into_raw(Box::new(NapiRef {
            ref_count: 0,
            state: RefState::Weak(e.vm.create_weak(obj)),
        }));
        unsafe { *result = weak_ref.cast() };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unwrap(
    env: napi_env,
    js_object: napi_value,
    result: *mut *mut c_void,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !js_object.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(js_object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let Some(wrap_id) = e.vm.get_private_slot(obj, SLOT_WRAP) else {
        return e.set_error(napi_invalid_arg, "Object is not wrapped");
    };
    let Some(rec) = e.wraps.get(&wrap_id) else {
        return e.set_error(napi_invalid_arg, "Wrap record missing");
    };
    unsafe { *result = rec.native_data };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_wrap(
    env: napi_env,
    js_object: napi_value,
    result: *mut *mut c_void,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !js_object.is_null() && !result.is_null());
    let obj = unsafe { val_from_handle(js_object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let Some(wrap_id) = e.vm.get_private_slot(obj, SLOT_WRAP) else {
        return e.set_error(napi_invalid_arg, "Object is not wrapped");
    };
    e.vm.clear_private_slot(obj, SLOT_WRAP);
    let Some(rec) = e.wraps.remove(&wrap_id) else {
        return e.set_error(napi_invalid_arg, "Wrap record missing");
    };
    if let Some(ref guard) = rec.guard {
        guard.disarm();
    }
    let _ = rec.finalizer_id;
    unsafe { *result = rec.native_data };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_finalizer(
    env: napi_env,
    js_object: napi_value,
    finalize_data: *mut c_void,
    finalize_cb: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_ref,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !js_object.is_null() && finalize_cb.is_some());
    let obj = unsafe { val_from_handle(js_object) };
    if !obj.is_object_like() {
        return e.set_error(napi_object_expected, "Object expected");
    }
    let fin_id = e.next_uid();
    let guard = match e.vm.attach_finalizer(obj, fin_id) {
        Ok(g) => g,
        Err(err) => return e.set_js_exception(err),
    };
    let env_raw = e as *mut NapiEnv;
    e.finalizers.insert(
        fin_id,
        FinalizerRecord {
            env: env_raw,
            native_data: finalize_data,
            cb: finalize_cb,
            hint: finalize_hint,
            _guard: guard,
        },
    );
    if !result.is_null() {
        let weak_ref = Box::into_raw(Box::new(NapiRef {
            ref_count: 0,
            state: RefState::Weak(e.vm.create_weak(obj)),
        }));
        unsafe { *result = weak_ref.cast() };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_post_finalizer(
    env: node_api_basic_env,
    finalize_cb: Option<napi_finalize>,
    finalize_data: *mut c_void,
    finalize_hint: *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let Some(cb) = finalize_cb else {
        return napi_ok;
    };
    let env_raw = e as *mut NapiEnv;
    let fin_id = e.next_uid();
    e.finalizers.insert(
        fin_id,
        FinalizerRecord {
            env: env_raw,
            native_data: finalize_data,
            cb: Some(cb),
            hint: finalize_hint,
            _guard: None,
        },
    );
    if let Some(host) = runtime_host(&e.vm) {
        let vm_key = e.vm.dispatch_id();
        host.post_task(Box::new(move |_| {
            NAPI_SHARED.with(|m| {
                if let Some(&sp) = m.borrow().get(&vm_key) {
                    unsafe { (*sp).run_finalizer_id(fin_id) };
                }
            });
        }));
    }
    napi_ok
}

// ---- Exceptions ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw(env: napi_env, error: napi_value) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !error.is_null());
    let val = unsafe { val_from_handle(error) };
    e.pending_exception = Some(val.root());
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_error(
    env: napi_env,
    code: *const c_char,
    msg: *const c_char,
) -> napi_status {
    unsafe { throw_error_impl(env, ErrorKind::Error, code, msg) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_type_error(
    env: napi_env,
    code: *const c_char,
    msg: *const c_char,
) -> napi_status {
    unsafe { throw_error_impl(env, ErrorKind::TypeError, code, msg) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_range_error(
    env: napi_env,
    code: *const c_char,
    msg: *const c_char,
) -> napi_status {
    unsafe { throw_error_impl(env, ErrorKind::RangeError, code, msg) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_throw_syntax_error(
    env: napi_env,
    code: *const c_char,
    msg: *const c_char,
) -> napi_status {
    unsafe { throw_error_impl(env, ErrorKind::SyntaxError, code, msg) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_error(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let is_err = if v.kind() == ValueKind::Error {
        true
    } else if v.is_object_like() {
        e.vm.eval_script("(v) => v instanceof Error", "<napi_is_error>")
            .and_then(|f| e.vm.call(f, e.vm.undefined(), &[v]))
            .ok()
            .is_some_and(|r| r.to_bool())
    } else {
        false
    };
    unsafe { *result = is_err };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_exception_pending(
    env: napi_env,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    unsafe { *result = e.pending_exception.is_some() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_and_clear_last_exception(
    env: napi_env,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let v = e
        .pending_exception
        .take()
        .map(|r| r.value())
        .unwrap_or_else(|| e.vm.undefined());
    unsafe { *result = e.wrap_val(v) };
    napi_ok
}

// ---- ArrayBuffer, Buffer, TypedArray, DataView ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_arraybuffer(
    env: napi_env,
    byte_length: usize,
    data: *mut *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    match e.vm.create_array_buffer_uninit(byte_length) {
        Ok((ab, ptr)) => {
            if !data.is_null() {
                unsafe { *data = ptr.cast() };
            }
            unsafe { *result = e.wrap_val(ab) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_arraybuffer(
    env: napi_env,
    external_data: *mut c_void,
    byte_length: usize,
    finalize_cb: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let (ab, ptr) = match e.vm.create_array_buffer_uninit(byte_length) {
        Ok(p) => p,
        Err(err) => return e.set_js_exception(err),
    };
    if byte_length > 0 && !external_data.is_null() && !ptr.is_null() {
        unsafe { ptr::copy_nonoverlapping(external_data.cast::<u8>(), ptr, byte_length) };
    }
    if finalize_cb.is_some() {
        let env_raw = e as *mut NapiEnv;
        let fin_id = e.next_uid();
        if let Ok(guard) = e.vm.attach_finalizer(ab, fin_id) {
            e.finalizers.insert(
                fin_id,
                FinalizerRecord {
                    env: env_raw,
                    native_data: external_data,
                    cb: finalize_cb,
                    hint: finalize_hint,
                    _guard: guard,
                },
            );
        }
    }
    unsafe { *result = e.wrap_val(ab) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_arraybuffer(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    let info = e.vm.buffer_info(unsafe { val_from_handle(value) });
    unsafe { *result = info.kind == BufferKind::ArrayBuffer };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_arraybuffer_info(
    env: napi_env,
    arraybuffer: napi_value,
    data: *mut *mut c_void,
    byte_length: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !arraybuffer.is_null());
    let info = e.vm.buffer_info(unsafe { val_from_handle(arraybuffer) });
    if info.kind != BufferKind::ArrayBuffer {
        return e.set_error(napi_arraybuffer_expected, "ArrayBuffer expected");
    }
    if !data.is_null() {
        unsafe { *data = info.data.cast() };
    }
    if !byte_length.is_null() {
        unsafe { *byte_length = info.byte_len };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_detach_arraybuffer(
    env: napi_env,
    arraybuffer: napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !arraybuffer.is_null());
    let v = unsafe { val_from_handle(arraybuffer) };
    let info = e.vm.buffer_info(v);
    if info.kind != BufferKind::ArrayBuffer {
        return e.set_error(napi_arraybuffer_expected, "ArrayBuffer expected");
    }
    match e.vm.detach_array_buffer(v) {
        Ok(()) => napi_ok,
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_detached_arraybuffer(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    unsafe { *result = e.vm.is_detached_arraybuffer(v) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_sharedarraybuffer(
    env: napi_env,
    byte_length: usize,
    data: *mut *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    unsafe { napi_create_arraybuffer(env, byte_length, data, result) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_sharedarraybuffer(
    env: napi_env,
    external_data: *mut c_void,
    byte_length: usize,
    finalize_cb: Option<node_api_noenv_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    unsafe {
        napi_create_external_arraybuffer(
            env,
            external_data,
            byte_length,
            finalize_cb,
            finalize_hint,
            result,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_is_sharedarraybuffer(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    unsafe { *result = false };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer(
    env: napi_env,
    length: usize,
    data: *mut *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let (ab, ptr) = match e.vm.create_array_buffer_uninit(length) {
        Ok(p) => p,
        Err(err) => return e.set_js_exception(err),
    };
    match wrap_as_buffer(&e.vm, ab, 0, length) {
        Ok(buf) => {
            if !data.is_null() {
                unsafe { *data = ptr.cast() };
            }
            unsafe { *result = e.wrap_val(buf) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_buffer(
    env: napi_env,
    length: usize,
    data: *mut c_void,
    finalize_cb: Option<node_api_basic_finalize>,
    finalize_hint: *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let (ab, ptr) = match e.vm.create_array_buffer_uninit(length) {
        Ok(p) => p,
        Err(err) => return e.set_js_exception(err),
    };
    if length > 0 && !data.is_null() && !ptr.is_null() {
        unsafe { ptr::copy_nonoverlapping(data.cast::<u8>(), ptr, length) };
    }
    let buf = match wrap_as_buffer(&e.vm, ab, 0, length) {
        Ok(b) => b,
        Err(err) => return e.set_js_exception(err),
    };
    if finalize_cb.is_some() {
        let env_raw = e as *mut NapiEnv;
        let fin_id = e.next_uid();
        if let Ok(guard) = e.vm.attach_finalizer(buf, fin_id) {
            e.finalizers.insert(
                fin_id,
                FinalizerRecord {
                    env: env_raw,
                    native_data: data,
                    cb: finalize_cb,
                    hint: finalize_hint,
                    _guard: guard,
                },
            );
        }
    }
    unsafe { *result = e.wrap_val(buf) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer_copy(
    env: napi_env,
    length: usize,
    data: *const c_void,
    result_data: *mut *mut c_void,
    result: *mut napi_value,
) -> napi_status {
    let mut dst_ptr: *mut c_void = ptr::null_mut();
    let status = unsafe { napi_create_buffer(env, length, &mut dst_ptr, result) };
    if status != napi_ok {
        return status;
    }
    if length > 0 && !data.is_null() && !dst_ptr.is_null() {
        unsafe { ptr::copy_nonoverlapping(data.cast::<u8>(), dst_ptr.cast::<u8>(), length) };
    }
    if !result_data.is_null() {
        unsafe { *result_data = dst_ptr };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_buffer_from_arraybuffer(
    env: napi_env,
    arraybuffer: napi_value,
    byte_offset: usize,
    byte_length: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !arraybuffer.is_null() && !result.is_null());
    let ab = unsafe { val_from_handle(arraybuffer) };
    let info = e.vm.buffer_info(ab);
    if info.kind != BufferKind::ArrayBuffer {
        return e.set_error(napi_arraybuffer_expected, "ArrayBuffer expected");
    }
    match wrap_as_buffer(&e.vm, ab, byte_offset, byte_length) {
        Ok(buf) => {
            unsafe { *result = e.wrap_val(buf) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_buffer(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let info = e.vm.buffer_info(v);
    let is_buf = info.kind == BufferKind::TypedArray && info.typedarray_type == 1;
    unsafe { *result = is_buf };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_buffer_info(
    env: napi_env,
    value: napi_value,
    data: *mut *mut c_void,
    length: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null());
    let v = unsafe { val_from_handle(value) };
    let info = e.vm.buffer_info(v);
    if info.kind != BufferKind::TypedArray && info.kind != BufferKind::DataView {
        return e.set_error(napi_invalid_arg, "Buffer/TypedArray expected");
    }
    if !data.is_null() {
        unsafe { *data = info.data.cast() };
    }
    if !length.is_null() {
        unsafe { *length = info.byte_len };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_typedarray(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    let info = e.vm.buffer_info(unsafe { val_from_handle(value) });
    unsafe { *result = info.kind == BufferKind::TypedArray };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_typedarray(
    env: napi_env,
    type_: napi_typedarray_type,
    length: usize,
    arraybuffer: napi_value,
    byte_offset: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !arraybuffer.is_null() && !result.is_null());
    let ab = unsafe { val_from_handle(arraybuffer) };
    match e.vm.create_typed_array(type_, length, ab, byte_offset) {
        Ok(ta) => {
            unsafe { *result = e.wrap_val(ta) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_typedarray_info(
    env: napi_env,
    typedarray: napi_value,
    type_: *mut napi_typedarray_type,
    length: *mut usize,
    data: *mut *mut c_void,
    arraybuffer: *mut napi_value,
    byte_offset: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !typedarray.is_null());
    let info = e.vm.buffer_info(unsafe { val_from_handle(typedarray) });
    if info.kind != BufferKind::TypedArray {
        return e.set_error(napi_invalid_arg, "TypedArray expected");
    }
    if !type_.is_null() {
        unsafe { *type_ = info.typedarray_type };
    }
    if !length.is_null() {
        let elem = typedarray_elem_size(info.typedarray_type).unwrap_or(1);
        unsafe { *length = info.byte_len / elem };
    }
    if !data.is_null() {
        unsafe { *data = info.data.cast() };
    }
    if !arraybuffer.is_null() {
        unsafe { *arraybuffer = e.wrap_val(info.array_buffer) };
    }
    if !byte_offset.is_null() {
        unsafe { *byte_offset = info.byte_offset };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_dataview(
    env: napi_env,
    byte_length: usize,
    arraybuffer: napi_value,
    byte_offset: usize,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !arraybuffer.is_null() && !result.is_null());
    let ab = unsafe { val_from_handle(arraybuffer) };
    match e.vm.create_dataview(byte_length, ab, byte_offset) {
        Ok(dv) => {
            unsafe { *result = e.wrap_val(dv) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_dataview(
    env: napi_env,
    value: napi_value,
    result: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !result.is_null());
    unsafe { *result = e.vm.is_dataview(val_from_handle(value)) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_dataview_info(
    env: napi_env,
    dataview: napi_value,
    byte_length: *mut usize,
    data: *mut *mut c_void,
    arraybuffer: *mut napi_value,
    byte_offset: *mut usize,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !dataview.is_null());
    let info = e.vm.buffer_info(unsafe { val_from_handle(dataview) });
    if info.kind != BufferKind::DataView {
        return e.set_error(napi_invalid_arg, "DataView expected");
    }
    if !byte_length.is_null() {
        unsafe { *byte_length = info.byte_len };
    }
    if !data.is_null() {
        unsafe { *data = info.data.cast() };
    }
    if !arraybuffer.is_null() {
        unsafe { *arraybuffer = e.wrap_val(info.array_buffer) };
    }
    if !byte_offset.is_null() {
        unsafe { *byte_offset = info.byte_offset };
    }
    napi_ok
}

// ---- Promises & Script ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_promise(
    env: napi_env,
    value: napi_value,
    is_promise: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !is_promise.is_null());
    let v = unsafe { val_from_handle(value) };
    unsafe { *is_promise = v.kind() == ValueKind::Promise };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_promise(
    env: napi_env,
    deferred: *mut napi_deferred,
    promise: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !deferred.is_null() && !promise.is_null());
    let cap = match e.vm.create_promise() {
        Ok(c) => c,
        Err(err) => return e.set_js_exception(err),
    };
    let p_val = cap.promise();
    let box_ptr = Box::into_raw(Box::new(cap));
    e.deferred_boxes.insert(box_ptr as usize);
    unsafe {
        *deferred = box_ptr.cast();
        *promise = e.wrap_val(p_val);
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_resolve_deferred(
    env: napi_env,
    deferred: napi_deferred,
    resolution: napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !deferred.is_null() && !resolution.is_null());
    let key = deferred as usize;
    e.deferred_boxes.remove(&key);
    let cap = unsafe { Box::from_raw(deferred.cast::<eno_js::JsPromiseCap>()) };
    let val = unsafe { val_from_handle(resolution) };
    match cap.resolve(&e.vm, val) {
        Ok(()) => {
            e.vm.drain_microtasks();
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reject_deferred(
    env: napi_env,
    deferred: napi_deferred,
    rejection: napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !deferred.is_null() && !rejection.is_null());
    let key = deferred as usize;
    e.deferred_boxes.remove(&key);
    let cap = unsafe { Box::from_raw(deferred.cast::<eno_js::JsPromiseCap>()) };
    let err_val = unsafe { val_from_handle(rejection) };
    match cap.reject(&e.vm, err_val) {
        Ok(()) => {
            e.vm.drain_microtasks();
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_run_script(
    env: napi_env,
    script: napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !script.is_null() && !result.is_null());
    let sv = unsafe { val_from_handle(script) };
    let Some(code) = sv.as_string() else {
        return e.set_error(napi_string_expected, "Script string expected");
    };
    match e.vm.eval_script(&code, "<napi_run_script>") {
        Ok(v) => {
            unsafe { *result = e.wrap_val(v) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

// ---- Dates & BigInt ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_date(
    env: napi_env,
    time: f64,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    match e.vm.create_date(time) {
        Ok(d) => {
            unsafe { *result = e.wrap_val(d) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_date(
    env: napi_env,
    value: napi_value,
    is_date: *mut bool,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !value.is_null() && !is_date.is_null());
    unsafe { *is_date = e.vm.is_date(val_from_handle(value)) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_date_value(
    env: napi_env,
    value: napi_value,
    result: *mut f64,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let Some(ms) = e.vm.date_value(unsafe { val_from_handle(value) }) else {
        return e.set_error(napi_date_expected, "Date expected");
    };
    unsafe { *result = ms };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_int64(
    env: napi_env,
    value: i64,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let bi = e.vm.bigint_i64(value);
    unsafe { *result = e.wrap_val(bi) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_uint64(
    env: napi_env,
    value: u64,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null());
    let bi = e.vm.bigint_u64(value);
    unsafe { *result = e.wrap_val(bi) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_words(
    env: napi_env,
    sign_bit: c_int,
    word_count: usize,
    words: *const u64,
    result: *mut napi_value,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !result.is_null() && (word_count == 0 || !words.is_null()));
    let slice = if word_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(words, word_count) }
    };
    match e.vm.bigint_from_words(sign_bit != 0, slice) {
        Ok(bi) => {
            unsafe { *result = e.wrap_val(bi) };
            napi_ok
        }
        Err(err) => e.set_js_exception(err),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_int64(
    env: napi_env,
    value: napi_value,
    result: *mut i64,
    lossless: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let mut word = [0u64; 1];
    let Some((is_neg, count)) = e.vm.bigint_to_words(v, Some(&mut word)) else {
        return e.set_error(napi_bigint_expected, "BigInt expected");
    };
    let mag = word[0];
    let (val_i64, is_lossless) = if count == 0 {
        (0i64, true)
    } else if count > 1 {
        let trunc = if is_neg { -(mag as i64) } else { mag as i64 };
        (trunc, false)
    } else if !is_neg {
        (mag as i64, mag <= i64::MAX as u64)
    } else {
        let min_mag = 1u64 << 63;
        if mag == min_mag {
            (i64::MIN, true)
        } else {
            (-(mag as i64), mag < min_mag)
        }
    };
    unsafe {
        *result = val_i64;
        if !lossless.is_null() {
            *lossless = is_lossless;
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_uint64(
    env: napi_env,
    value: napi_value,
    result: *mut u64,
    lossless: *mut bool,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !result.is_null());
    let v = unsafe { val_from_handle(value) };
    let mut word = [0u64; 1];
    let Some((is_neg, count)) = e.vm.bigint_to_words(v, Some(&mut word)) else {
        return e.set_error(napi_bigint_expected, "BigInt expected");
    };
    let mag = word[0];
    let val_u64 = if is_neg { mag.wrapping_neg() } else { mag };
    unsafe {
        *result = val_u64;
        if !lossless.is_null() {
            *lossless = !is_neg && count <= 1;
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_words(
    env: napi_env,
    value: napi_value,
    sign_bit: *mut c_int,
    word_count: *mut usize,
    words: *mut u64,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !value.is_null() && !word_count.is_null());
    let v = unsafe { val_from_handle(value) };
    let cap = unsafe { *word_count };
    let out_slice = if words.is_null() {
        None
    } else {
        Some(unsafe { std::slice::from_raw_parts_mut(words, cap) })
    };
    let Some((is_neg, needed)) = e.vm.bigint_to_words(v, out_slice) else {
        return e.set_error(napi_bigint_expected, "BigInt expected");
    };
    unsafe {
        if !sign_bit.is_null() {
            *sign_bit = i32::from(is_neg);
        }
        *word_count = if words.is_null() {
            needed
        } else {
            cap.min(needed)
        };
    }
    napi_ok
}

// ---- Instance Data, Memory, Cleanup Hooks ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_instance_data(
    env: napi_env,
    data: *mut c_void,
    finalize_cb: Option<napi_finalize>,
    finalize_hint: *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    e.instance_data = Some((data, finalize_cb, finalize_hint));
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_instance_data(
    env: napi_env,
    data: *mut *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !data.is_null());
    unsafe { *data = e.instance_data.map(|x| x.0).unwrap_or(ptr::null_mut()) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_adjust_external_memory(
    env: node_api_basic_env,
    change_in_bytes: i64,
    adjusted_value: *mut i64,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !adjusted_value.is_null());
    e.external_memory = e.external_memory.saturating_add(change_in_bytes).max(0);
    unsafe { *adjusted_value = e.external_memory };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_env_cleanup_hook(
    env: node_api_basic_env,
    fun: Option<napi_cleanup_hook>,
    arg: *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, fun.is_some());
    let f_ptr = fun.map(|f| f as usize);
    if !e
        .cleanup_hooks
        .iter()
        .any(|(existing, a)| existing.map(|f| f as usize) == f_ptr && *a == arg)
    {
        e.cleanup_hooks.push((fun, arg));
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_env_cleanup_hook(
    env: node_api_basic_env,
    fun: Option<napi_cleanup_hook>,
    arg: *mut c_void,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let f_ptr = fun.map(|f| f as usize);
    e.cleanup_hooks
        .retain(|(existing, a)| !(existing.map(|f| f as usize) == f_ptr && *a == arg));
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_async_cleanup_hook(
    env: node_api_basic_env,
    hook: Option<napi_async_cleanup_hook>,
    arg: *mut c_void,
    remove_handle: *mut napi_async_cleanup_hook_handle,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let Some(hook_fn) = hook else {
        return e.set_error(napi_invalid_arg, "Hook callback required");
    };
    let mut entry = Box::new(AsyncCleanupHookEntry {
        env: e as *mut NapiEnv,
        hook: hook_fn,
        arg,
        handle_id: None,
        removed: false,
    });
    let key = (&mut *entry as *mut AsyncCleanupHookEntry) as usize;
    e.async_cleanup_hooks.insert(key, entry);
    if !remove_handle.is_null() {
        unsafe { *remove_handle = key as *mut napi_async_cleanup_hook_handle__ };
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_async_cleanup_hook(
    remove_handle: napi_async_cleanup_hook_handle,
) -> napi_status {
    if remove_handle.is_null() {
        return napi_invalid_arg;
    }
    let entry = unsafe { &mut *remove_handle.cast::<AsyncCleanupHookEntry>() };
    entry.removed = true;
    let env_ptr = entry.env;
    if !env_ptr.is_null() {
        let e = unsafe { &mut *env_ptr };
        if let Some(hid) = entry.handle_id.take() {
            if let Some(host) = runtime_host(&e.vm) {
                host.release_handle(hid);
            }
        }
        e.async_cleanup_hooks.remove(&(remove_handle as usize));
    }
    napi_ok
}

// ---- Async Contexts & MakeCallback ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_init(
    env: napi_env,
    async_resource: napi_value,
    async_resource_name: napi_value,
    result: *mut napi_async_context,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !async_resource_name.is_null() && !result.is_null());
    let res_obj = if async_resource.is_null() {
        e.vm.create_object()
    } else {
        unsafe { val_from_handle(async_resource) }
    };
    let name_val = unsafe { val_from_handle(async_resource_name) };
    let aid = e.next_uid();
    let ctx = Box::into_raw(Box::new(NapiAsyncContext {
        _resource: res_obj.root(),
        _resource_name: name_val.root(),
        async_id: aid,
    }));
    unsafe { *result = ctx.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_destroy(
    env: napi_env,
    async_context: napi_async_context,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !async_context.is_null());
    unsafe { drop(Box::from_raw(async_context.cast::<NapiAsyncContext>())) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_callback_scope(
    env: napi_env,
    _resource_object: napi_value,
    context: napi_async_context,
    result: *mut napi_callback_scope,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !result.is_null());
    let prev = e.vm.async_context_id();
    if !context.is_null() {
        let ctx = unsafe { &*context.cast::<NapiAsyncContext>() };
        e.vm.set_async_context_id(ctx.async_id);
    }
    let scope = Box::into_raw(Box::new(NapiCallbackScope {
        prev_async_id: prev,
    }));
    unsafe { *result = scope.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_callback_scope(
    env: napi_env,
    scope: napi_callback_scope,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !scope.is_null());
    let sc = unsafe { Box::from_raw(scope.cast::<NapiCallbackScope>()) };
    e.vm.set_async_context_id(sc.prev_async_id);
    e.vm.drain_microtasks();
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_make_callback(
    env: napi_env,
    async_context: napi_async_context,
    recv: napi_value,
    func: napi_value,
    argc: usize,
    argv: *const napi_value,
    result: *mut napi_value,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    let prev_ctx = e.vm.async_context_id();
    if !async_context.is_null() {
        let ctx = unsafe { &*async_context.cast::<NapiAsyncContext>() };
        e.vm.set_async_context_id(ctx.async_id);
    }
    let st = unsafe { napi_call_function(env, recv, func, argc, argv, result) };
    e.vm.set_async_context_id(prev_ctx);
    e.vm.drain_microtasks();
    st
}

// ---- Async Work ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_async_work(
    env: napi_env,
    async_resource: napi_value,
    async_resource_name: napi_value,
    execute: Option<napi_async_execute_callback>,
    complete: Option<napi_async_complete_callback>,
    data: *mut c_void,
    result: *mut napi_async_work,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(
        e,
        !async_resource_name.is_null() && !result.is_null() && execute.is_some()
    );
    let res_root = if async_resource.is_null() {
        None
    } else {
        Some(unsafe { val_from_handle(async_resource) }.root())
    };
    let name_root = unsafe { val_from_handle(async_resource_name) }.root();
    let work = Box::into_raw(Box::new(NapiAsyncWork {
        execute,
        complete,
        data,
        _resource: res_root,
        _resource_name: name_root,
        state: Arc::new(AtomicU8::new(WORK_IDLE)),
    }));
    unsafe { *result = work.cast() };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_async_work(
    env: napi_env,
    work: napi_async_work,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !work.is_null());
    unsafe { drop(Box::from_raw(work.cast::<NapiAsyncWork>())) };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_queue_async_work(
    env: node_api_basic_env,
    work: napi_async_work,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(e, !work.is_null());
    let w = unsafe { &*work.cast::<NapiAsyncWork>() };
    if w.state
        .compare_exchange(WORK_IDLE, WORK_QUEUED, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return e.set_error(napi_generic_failure, "AsyncWork already queued or running");
    }

    let Some(host) = runtime_host(&e.vm) else {
        return e.set_error(napi_generic_failure, "RuntimeHost unavailable");
    };
    let handle_id = host.alloc_handle(true);
    let vm_key = e.vm.dispatch_id();
    let env_addr = e as *mut NapiEnv as usize;
    let data_addr = w.data as usize;
    let exec_opt = w.execute;
    let complete_opt = w.complete;
    let state = Arc::clone(&w.state);
    let state_worker = Arc::clone(&w.state);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();

    tokio::task::spawn_blocking(move || {
        if state_worker
            .compare_exchange(WORK_QUEUED, WORK_RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Some(exec_cb) = exec_opt {
                unsafe { exec_cb(env_addr as napi_env, data_addr as *mut c_void) };
            }
            state_worker.store(WORK_COMPLETED, Ordering::Release);
        }
        let _ = tx.send(());
    });

    let vm_ref = e.vm.clone();
    let host_c = host.clone();
    host.spawn_local(Box::pin(async move {
        let _ = rx.await;
        host_c.release_handle(handle_id);

        let is_alive = NAPI_SHARED.with(|m| {
            m.borrow()
                .get(&vm_key)
                .is_some_and(|&sp| unsafe { (*sp).alive })
        });
        if !is_alive {
            return;
        }

        let prev_state = state.load(Ordering::Acquire);
        let status = if prev_state == WORK_CANCELLED {
            napi_cancelled
        } else {
            state.store(WORK_IDLE, Ordering::Release);
            napi_ok
        };

        if let Some(complete_cb) = complete_opt {
            let e_ref = unsafe { &mut *(env_addr as *mut NapiEnv) };
            let scope_id = e_ref.push_scope(false);
            unsafe { complete_cb(env_addr as napi_env, status, data_addr as *mut c_void) };
            let exc = e_ref.pending_exception.take();
            e_ref.pop_scope(scope_id);
            vm_ref.drain_microtasks();
            if let Some(err) = exc {
                let msg = vm_ref.format_error(err.value());
                eprintln!("Unhandled error in async_work complete: {msg}");
            }
        }
    }));

    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_cancel_async_work(
    env: node_api_basic_env,
    work: napi_async_work,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !work.is_null());
    let w = unsafe { &*work.cast::<NapiAsyncWork>() };
    if w.state
        .compare_exchange(
            WORK_QUEUED,
            WORK_CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    {
        napi_ok
    } else {
        e.set_error(napi_generic_failure, "Cannot cancel async work in current state")
    }
}

// ---- Threadsafe Functions (TSFN) ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_threadsafe_function(
    env: napi_env,
    func: napi_value,
    _async_resource: napi_value,
    async_resource_name: napi_value,
    max_queue_size: usize,
    initial_thread_count: usize,
    thread_finalize_data: *mut c_void,
    thread_finalize_cb: Option<node_api_basic_finalize>,
    context: *mut c_void,
    call_js_cb: Option<napi_threadsafe_function_call_js>,
    result: *mut napi_threadsafe_function,
) -> napi_status {
    let e = try_env!(env);
    check_arg!(
        e,
        !result.is_null()
            && !async_resource_name.is_null()
            && initial_thread_count > 0
            && (!func.is_null() || call_js_cb.is_some())
    );
    let func_root = if !func.is_null() {
        let fv = unsafe { val_from_handle(func) };
        if !fv.is_function() {
            return e.set_error(napi_function_expected, "Function expected");
        }
        Some(fv.root())
    } else {
        None
    };

    let Some(host) = runtime_host(&e.vm) else {
        return e.set_error(napi_generic_failure, "RuntimeHost unavailable");
    };

    let handle_id = host.alloc_handle(true);
    let (tx, mut rx) = mpsc::unbounded_channel::<TsfnSignal>();
    let tsfn = Arc::new(NapiTsfn {
        inner: Mutex::new(TsfnState {
            thread_count: initial_thread_count,
            closing: false,
            queue: VecDeque::new(),
            max_queue_size,
            refd: true,
            finalized: false,
        }),
        cv: Condvar::new(),
        tx,
        context,
        handle_id,
        active_ptr: std::sync::atomic::AtomicBool::new(true),
    });

    let raw_key = Arc::as_ptr(&tsfn) as usize;
    e.active_tsfns.insert(raw_key, Arc::clone(&tsfn));
    unsafe { *result = raw_key as napi_threadsafe_function };

    let vm_ref = e.vm.clone();
    let vm_key = e.vm.dispatch_id();
    let host_c = host.clone();
    let tsfn_task = Arc::clone(&tsfn);
    let env_addr = e as *mut NapiEnv as usize;
    let fin_data_addr = thread_finalize_data as usize;
    let ctx_addr = context as usize;

    host.spawn_local(Box::pin(async move {
        loop {
            let mut items = Vec::new();
            let should_finish = {
                let mut st = tsfn_task.inner.lock().unwrap();
                while let Some(v) = st.queue.pop_front() {
                    items.push(v);
                }
                if !items.is_empty() {
                    tsfn_task.cv.notify_all();
                }
                st.closing && st.thread_count == 0 && st.queue.is_empty()
            };

            if !items.is_empty() {
                let alive = NAPI_SHARED.with(|m| {
                    m.borrow()
                        .get(&vm_key)
                        .is_some_and(|&sp| unsafe { (*sp).alive })
                });
                if !alive {
                    break;
                }
                for item_addr in items {
                    let e_ref = unsafe { &mut *(env_addr as *mut NapiEnv) };
                    let scope_id = e_ref.push_scope(false);
                    let js_cb_handle = match &func_root {
                        Some(fr) => e_ref.wrap_val(fr.value()),
                        None => ptr::null_mut(),
                    };
                    if let Some(cb) = call_js_cb {
                        unsafe {
                            cb(
                                (env_addr as *mut NapiEnv).cast(),
                                js_cb_handle,
                                ctx_addr as *mut c_void,
                                item_addr as *mut c_void,
                            );
                        }
                    } else if let Some(fr) = &func_root {
                        let _ = vm_ref.call(fr.value(), vm_ref.undefined(), &[]);
                    }
                    let exc = e_ref.pending_exception.take();
                    e_ref.pop_scope(scope_id);
                    vm_ref.drain_microtasks();
                    if let Some(err) = exc {
                        let msg = vm_ref.format_error(err.value());
                        eprintln!("Unhandled exception in threadsafe function: {msg}");
                    }
                }
                continue;
            }

            if should_finish {
                break;
            }

            if rx.recv().await.is_none() {
                break;
            }
        }

        host_c.release_handle(handle_id);
        drop(func_root);

        let alive = NAPI_SHARED.with(|m| {
            m.borrow()
                .get(&vm_key)
                .is_some_and(|&sp| unsafe { (*sp).alive })
        });
        if alive {
            let e_ref = unsafe { &mut *(env_addr as *mut NapiEnv) };
            {
                let mut st = tsfn_task.inner.lock().unwrap();
                st.finalized = true;
            }
            if let Some(fin_cb) = thread_finalize_cb {
                unsafe {
                    fin_cb(
                        (env_addr as *mut NapiEnv).cast(),
                        fin_data_addr as *mut c_void,
                        ctx_addr as *mut c_void,
                    );
                }
            }
            tsfn_task.active_ptr.store(false, Ordering::Release);
            e_ref.active_tsfns.remove(&raw_key);
        }
    }));

    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_threadsafe_function_context(
    func: napi_threadsafe_function,
    result: *mut *mut c_void,
) -> napi_status {
    if func.is_null() || result.is_null() {
        return napi_invalid_arg;
    }
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    unsafe { *result = tsfn.context };
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_threadsafe_function(
    func: napi_threadsafe_function,
    data: *mut c_void,
    is_blocking: napi_threadsafe_function_call_mode,
) -> napi_status {
    if func.is_null() {
        return napi_invalid_arg;
    }
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    if !tsfn.active_ptr.load(Ordering::Acquire) {
        return napi_closing;
    }
    let mut guard = tsfn.inner.lock().unwrap();
    loop {
        if guard.closing {
            return napi_closing;
        }
        if guard.max_queue_size == 0 || guard.queue.len() < guard.max_queue_size {
            break;
        }
        if is_blocking == 0 {
            return napi_queue_full;
        }
        guard = tsfn.cv.wait(guard).unwrap();
    }
    guard.queue.push_back(data as usize);
    drop(guard);
    let _ = tsfn.tx.send(TsfnSignal::Wake);
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_acquire_threadsafe_function(
    func: napi_threadsafe_function,
) -> napi_status {
    if func.is_null() {
        return napi_invalid_arg;
    }
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    if !tsfn.active_ptr.load(Ordering::Acquire) {
        return napi_closing;
    }
    let mut guard = tsfn.inner.lock().unwrap();
    if guard.closing {
        return napi_closing;
    }
    guard.thread_count += 1;
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_release_threadsafe_function(
    func: napi_threadsafe_function,
    mode: napi_threadsafe_function_release_mode,
) -> napi_status {
    if func.is_null() {
        return napi_invalid_arg;
    }
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    if !tsfn.active_ptr.load(Ordering::Acquire) {
        return napi_ok;
    }
    let mut guard = tsfn.inner.lock().unwrap();
    if mode == 1 {
        // napi_tsfn_abort
        guard.closing = true;
    }
    if guard.thread_count == 0 {
        return napi_invalid_arg;
    }
    guard.thread_count -= 1;
    if guard.thread_count == 0 {
        guard.closing = true;
    }
    let notify = guard.closing;
    drop(guard);
    if notify {
        tsfn.cv.notify_all();
        let _ = tsfn.tx.send(TsfnSignal::Wake);
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unref_threadsafe_function(
    env: node_api_basic_env,
    func: napi_threadsafe_function,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !func.is_null());
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    let mut guard = tsfn.inner.lock().unwrap();
    if guard.refd {
        guard.refd = false;
        if let Some(host) = runtime_host(&e.vm) {
            host.set_handle_ref(tsfn.handle_id, false);
        }
    }
    napi_ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_ref_threadsafe_function(
    env: node_api_basic_env,
    func: napi_threadsafe_function,
) -> napi_status {
    let e = match unsafe { env_mut(env) } {
        Ok(e) => e,
        Err(c) => return c,
    };
    check_arg!(e, !func.is_null());
    let tsfn = unsafe { &*func.cast::<NapiTsfn>() };
    let mut guard = tsfn.inner.lock().unwrap();
    if !guard.refd && !guard.finalized {
        guard.refd = true;
        if let Some(host) = runtime_host(&e.vm) {
            host.set_handle_ref(tsfn.handle_id, true);
        }
    }
    napi_ok
}

// ---- Linker Retention Table (Prevents --gc-sections from stripping rlib symbols) ----

#[repr(transparent)]
struct SyncFnPtr(*const c_void);
unsafe impl Sync for SyncFnPtr {}

#[used]
static NAPI_EXPORT_TABLE: &[SyncFnPtr] = &[
    SyncFnPtr(napi_module_register as *const c_void),
    SyncFnPtr(napi_get_last_error_info as *const c_void),
    SyncFnPtr(napi_get_version as *const c_void),
    SyncFnPtr(napi_get_node_version as *const c_void),
    SyncFnPtr(node_api_get_module_file_name as *const c_void),
    SyncFnPtr(napi_get_uv_event_loop as *const c_void),
    SyncFnPtr(napi_fatal_error as *const c_void),
    SyncFnPtr(napi_fatal_exception as *const c_void),
    SyncFnPtr(napi_get_undefined as *const c_void),
    SyncFnPtr(napi_get_null as *const c_void),
    SyncFnPtr(napi_get_global as *const c_void),
    SyncFnPtr(napi_get_boolean as *const c_void),
    SyncFnPtr(napi_create_object as *const c_void),
    SyncFnPtr(napi_create_array as *const c_void),
    SyncFnPtr(napi_create_array_with_length as *const c_void),
    SyncFnPtr(napi_create_double as *const c_void),
    SyncFnPtr(napi_create_int32 as *const c_void),
    SyncFnPtr(napi_create_uint32 as *const c_void),
    SyncFnPtr(napi_create_int64 as *const c_void),
    SyncFnPtr(napi_create_string_utf8 as *const c_void),
    SyncFnPtr(napi_create_string_latin1 as *const c_void),
    SyncFnPtr(napi_create_string_utf16 as *const c_void),
    SyncFnPtr(node_api_create_external_string_latin1 as *const c_void),
    SyncFnPtr(node_api_create_external_string_utf16 as *const c_void),
    SyncFnPtr(node_api_create_property_key_latin1 as *const c_void),
    SyncFnPtr(node_api_create_property_key_utf8 as *const c_void),
    SyncFnPtr(node_api_create_property_key_utf16 as *const c_void),
    SyncFnPtr(napi_create_symbol as *const c_void),
    SyncFnPtr(node_api_symbol_for as *const c_void),
    SyncFnPtr(napi_create_function as *const c_void),
    SyncFnPtr(napi_create_error as *const c_void),
    SyncFnPtr(napi_create_type_error as *const c_void),
    SyncFnPtr(napi_create_range_error as *const c_void),
    SyncFnPtr(node_api_create_syntax_error as *const c_void),
    SyncFnPtr(napi_typeof as *const c_void),
    SyncFnPtr(napi_get_value_double as *const c_void),
    SyncFnPtr(napi_get_value_int32 as *const c_void),
    SyncFnPtr(napi_get_value_uint32 as *const c_void),
    SyncFnPtr(napi_get_value_int64 as *const c_void),
    SyncFnPtr(napi_get_value_bool as *const c_void),
    SyncFnPtr(napi_get_value_string_utf8 as *const c_void),
    SyncFnPtr(napi_get_value_string_latin1 as *const c_void),
    SyncFnPtr(napi_get_value_string_utf16 as *const c_void),
    SyncFnPtr(napi_coerce_to_bool as *const c_void),
    SyncFnPtr(napi_coerce_to_number as *const c_void),
    SyncFnPtr(napi_coerce_to_object as *const c_void),
    SyncFnPtr(napi_coerce_to_string as *const c_void),
    SyncFnPtr(napi_get_prototype as *const c_void),
    SyncFnPtr(napi_get_property_names as *const c_void),
    SyncFnPtr(napi_get_all_property_names as *const c_void),
    SyncFnPtr(napi_set_property as *const c_void),
    SyncFnPtr(napi_has_property as *const c_void),
    SyncFnPtr(napi_get_property as *const c_void),
    SyncFnPtr(napi_delete_property as *const c_void),
    SyncFnPtr(napi_has_own_property as *const c_void),
    SyncFnPtr(napi_set_named_property as *const c_void),
    SyncFnPtr(napi_has_named_property as *const c_void),
    SyncFnPtr(napi_get_named_property as *const c_void),
    SyncFnPtr(napi_set_element as *const c_void),
    SyncFnPtr(napi_has_element as *const c_void),
    SyncFnPtr(napi_get_element as *const c_void),
    SyncFnPtr(napi_delete_element as *const c_void),
    SyncFnPtr(napi_define_properties as *const c_void),
    SyncFnPtr(napi_object_freeze as *const c_void),
    SyncFnPtr(napi_object_seal as *const c_void),
    SyncFnPtr(napi_type_tag_object as *const c_void),
    SyncFnPtr(napi_check_object_type_tag as *const c_void),
    SyncFnPtr(napi_is_array as *const c_void),
    SyncFnPtr(napi_get_array_length as *const c_void),
    SyncFnPtr(napi_strict_equals as *const c_void),
    SyncFnPtr(napi_call_function as *const c_void),
    SyncFnPtr(napi_new_instance as *const c_void),
    SyncFnPtr(napi_instanceof as *const c_void),
    SyncFnPtr(napi_get_cb_info as *const c_void),
    SyncFnPtr(napi_get_new_target as *const c_void),
    SyncFnPtr(napi_define_class as *const c_void),
    SyncFnPtr(napi_open_handle_scope as *const c_void),
    SyncFnPtr(napi_close_handle_scope as *const c_void),
    SyncFnPtr(napi_open_escapable_handle_scope as *const c_void),
    SyncFnPtr(napi_close_escapable_handle_scope as *const c_void),
    SyncFnPtr(napi_escape_handle as *const c_void),
    SyncFnPtr(napi_create_reference as *const c_void),
    SyncFnPtr(napi_delete_reference as *const c_void),
    SyncFnPtr(napi_reference_ref as *const c_void),
    SyncFnPtr(napi_reference_unref as *const c_void),
    SyncFnPtr(napi_get_reference_value as *const c_void),
    SyncFnPtr(napi_create_external as *const c_void),
    SyncFnPtr(napi_get_value_external as *const c_void),
    SyncFnPtr(napi_wrap as *const c_void),
    SyncFnPtr(napi_unwrap as *const c_void),
    SyncFnPtr(napi_remove_wrap as *const c_void),
    SyncFnPtr(napi_add_finalizer as *const c_void),
    SyncFnPtr(node_api_post_finalizer as *const c_void),
    SyncFnPtr(napi_throw as *const c_void),
    SyncFnPtr(napi_throw_error as *const c_void),
    SyncFnPtr(napi_throw_type_error as *const c_void),
    SyncFnPtr(napi_throw_range_error as *const c_void),
    SyncFnPtr(node_api_throw_syntax_error as *const c_void),
    SyncFnPtr(napi_is_error as *const c_void),
    SyncFnPtr(napi_is_exception_pending as *const c_void),
    SyncFnPtr(napi_get_and_clear_last_exception as *const c_void),
    SyncFnPtr(napi_create_arraybuffer as *const c_void),
    SyncFnPtr(napi_create_external_arraybuffer as *const c_void),
    SyncFnPtr(napi_is_arraybuffer as *const c_void),
    SyncFnPtr(napi_get_arraybuffer_info as *const c_void),
    SyncFnPtr(napi_detach_arraybuffer as *const c_void),
    SyncFnPtr(napi_is_detached_arraybuffer as *const c_void),
    SyncFnPtr(node_api_create_sharedarraybuffer as *const c_void),
    SyncFnPtr(node_api_create_external_sharedarraybuffer as *const c_void),
    SyncFnPtr(node_api_is_sharedarraybuffer as *const c_void),
    SyncFnPtr(napi_create_buffer as *const c_void),
    SyncFnPtr(napi_create_external_buffer as *const c_void),
    SyncFnPtr(napi_create_buffer_copy as *const c_void),
    SyncFnPtr(node_api_create_buffer_from_arraybuffer as *const c_void),
    SyncFnPtr(napi_is_buffer as *const c_void),
    SyncFnPtr(napi_get_buffer_info as *const c_void),
    SyncFnPtr(napi_is_typedarray as *const c_void),
    SyncFnPtr(napi_create_typedarray as *const c_void),
    SyncFnPtr(napi_get_typedarray_info as *const c_void),
    SyncFnPtr(napi_create_dataview as *const c_void),
    SyncFnPtr(napi_is_dataview as *const c_void),
    SyncFnPtr(napi_get_dataview_info as *const c_void),
    SyncFnPtr(napi_is_promise as *const c_void),
    SyncFnPtr(napi_create_promise as *const c_void),
    SyncFnPtr(napi_resolve_deferred as *const c_void),
    SyncFnPtr(napi_reject_deferred as *const c_void),
    SyncFnPtr(napi_run_script as *const c_void),
    SyncFnPtr(napi_create_date as *const c_void),
    SyncFnPtr(napi_is_date as *const c_void),
    SyncFnPtr(napi_get_date_value as *const c_void),
    SyncFnPtr(napi_create_bigint_int64 as *const c_void),
    SyncFnPtr(napi_create_bigint_uint64 as *const c_void),
    SyncFnPtr(napi_create_bigint_words as *const c_void),
    SyncFnPtr(napi_get_value_bigint_int64 as *const c_void),
    SyncFnPtr(napi_get_value_bigint_uint64 as *const c_void),
    SyncFnPtr(napi_get_value_bigint_words as *const c_void),
    SyncFnPtr(napi_set_instance_data as *const c_void),
    SyncFnPtr(napi_get_instance_data as *const c_void),
    SyncFnPtr(napi_adjust_external_memory as *const c_void),
    SyncFnPtr(napi_add_env_cleanup_hook as *const c_void),
    SyncFnPtr(napi_remove_env_cleanup_hook as *const c_void),
    SyncFnPtr(napi_add_async_cleanup_hook as *const c_void),
    SyncFnPtr(napi_remove_async_cleanup_hook as *const c_void),
    SyncFnPtr(napi_async_init as *const c_void),
    SyncFnPtr(napi_async_destroy as *const c_void),
    SyncFnPtr(napi_open_callback_scope as *const c_void),
    SyncFnPtr(napi_close_callback_scope as *const c_void),
    SyncFnPtr(napi_make_callback as *const c_void),
    SyncFnPtr(napi_create_async_work as *const c_void),
    SyncFnPtr(napi_delete_async_work as *const c_void),
    SyncFnPtr(napi_queue_async_work as *const c_void),
    SyncFnPtr(napi_cancel_async_work as *const c_void),
    SyncFnPtr(napi_create_threadsafe_function as *const c_void),
    SyncFnPtr(napi_get_threadsafe_function_context as *const c_void),
    SyncFnPtr(napi_call_threadsafe_function as *const c_void),
    SyncFnPtr(napi_acquire_threadsafe_function as *const c_void),
    SyncFnPtr(napi_release_threadsafe_function as *const c_void),
    SyncFnPtr(napi_unref_threadsafe_function as *const c_void),
    SyncFnPtr(napi_ref_threadsafe_function as *const c_void),
];

pub fn ensure_napi_symbols_linked() {
    std::hint::black_box(NAPI_EXPORT_TABLE.as_ptr());
}
