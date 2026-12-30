use crate::error::{EnoJsError, ErrorKind};
use crate::ffi::{
    self, EnoGoalCheckFn, EnoHostCallbacks, EnoJsValue, EnoModuleHandle, EnoResult, EnoVm,
};
use crate::value::{
    take_ffi_bytes, take_ffi_string, BufferInfo, BufferKind, JsFinalizer, JsModule, JsPromiseCap,
    JsRoot, JsValue, JsWeak, PromiseState, PropDescSpec,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

pub type HostFn = Box<dyn FnMut(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue>>;
pub type SharedHostFn = dyn Fn(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue>;

#[derive(Clone)]
enum HostCallback {
    Exclusive(Rc<RefCell<HostFn>>),
    Shared(Rc<SharedHostFn>),
}
pub type ModuleResolverFn =
    Box<dyn Fn(&JsVm, &str, &str, Option<&str>) -> Result<JsModule, JsValue>>;
pub type SpinEventLoopFn = Box<dyn Fn(&JsVm, &dyn Fn() -> bool)>;
pub type ImportMetaFn = Box<dyn Fn(&JsVm, JsValue, &str) -> Result<(), JsValue>>;
pub type FinalizeFn = Box<dyn Fn(u64)>;

struct HostDispatchState {
    vm_raw: RefCell<Option<NonNull<EnoVm>>>,
    next_fn_id: RefCell<u64>,
    callbacks: RefCell<HashMap<u64, HostCallback>>,
    resolver: RefCell<Option<Rc<ModuleResolverFn>>>,
    spinner: RefCell<Option<Rc<SpinEventLoopFn>>>,
    import_meta_hook: RefCell<Option<Rc<ImportMetaFn>>>,
    finalize_hooks: RefCell<Vec<Rc<FinalizeFn>>>,
    destroy_hooks: RefCell<Vec<Box<dyn FnOnce()>>>,
}

pub struct JsVmCore {
    raw: NonNull<EnoVm>,
    dispatch: *mut HostDispatchState,
}

impl Drop for JsVmCore {
    fn drop(&mut self) {
        let key = self.dispatch as usize;
        ACTIVE_VMS.with(|map| {
            map.borrow_mut().remove(&key);
        });
        unsafe {
            // Run destroy hooks and drop all closures/caches while LibGC Heap is still alive
            // so every JsRoot frees cleanly before Heap::~Heap() verifies m_roots.is_empty().
            let dispatch = &*self.dispatch;
            loop {
                ffi::eno_js_drain_finalizers(self.raw.as_ptr());
                let hooks = std::mem::take(&mut *dispatch.destroy_hooks.borrow_mut());
                let callbacks = std::mem::take(&mut *dispatch.callbacks.borrow_mut());
                let resolver = dispatch.resolver.borrow_mut().take();
                let spinner = dispatch.spinner.borrow_mut().take();
                let import_meta_hook = dispatch.import_meta_hook.borrow_mut().take();
                let finalize_hooks = std::mem::take(&mut *dispatch.finalize_hooks.borrow_mut());
                let had_any = !hooks.is_empty()
                    || !callbacks.is_empty()
                    || resolver.is_some()
                    || spinner.is_some()
                    || import_meta_hook.is_some()
                    || !finalize_hooks.is_empty();
                for h in hooks {
                    h();
                }
                drop(callbacks);
                drop(resolver);
                drop(spinner);
                drop(import_meta_hook);
                drop(finalize_hooks);
                if !had_any {
                    break;
                }
            }
            ffi::eno_js_vm_destroy(self.raw.as_ptr());
            drop(Box::from_raw(self.dispatch));
        }
    }
}

/// Safe handle to the single-threaded LibJS VM and Realm (`!Send + !Sync`).
#[derive(Clone)]
pub struct JsVm {
    core: Rc<JsVmCore>,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsVm {
    pub fn new() -> Result<Self, EnoJsError> {
        let dispatch_box = Box::new(HostDispatchState {
            vm_raw: RefCell::new(None),
            next_fn_id: RefCell::new(1),
            callbacks: RefCell::new(HashMap::new()),
            resolver: RefCell::new(None),
            spinner: RefCell::new(None),
            import_meta_hook: RefCell::new(None),
            finalize_hooks: RefCell::new(Vec::new()),
            destroy_hooks: RefCell::new(Vec::new()),
        });
        let dispatch_ptr = Box::into_raw(dispatch_box);

        let callbacks = EnoHostCallbacks {
            host_ctx: dispatch_ptr.cast::<c_void>(),
            call_fn: Some(trampoline_call_fn),
            drop_fn: Some(trampoline_drop_fn),
            resolve_module_fn: Some(trampoline_resolve_module),
            spin_event_loop_fn: Some(trampoline_spin_event_loop),
            populate_import_meta_fn: Some(trampoline_populate_import_meta),
            finalize_fn: Some(trampoline_finalize),
        };

        let raw = unsafe { ffi::eno_js_vm_create(callbacks) };
        let Some(raw) = NonNull::new(raw) else {
            unsafe { drop(Box::from_raw(dispatch_ptr)) };
            return Err(EnoJsError::VmInitFailed);
        };

        unsafe {
            *(*dispatch_ptr).vm_raw.borrow_mut() = Some(raw);
        }

        let core = Rc::new(JsVmCore {
            raw,
            dispatch: dispatch_ptr,
        });
        ACTIVE_VMS.with(|map| {
            map.borrow_mut()
                .insert(dispatch_ptr as usize, Rc::downgrade(&core));
        });
        Ok(Self {
            core,
            _not_send_sync: PhantomData,
        })
    }

    pub(crate) fn raw_ptr(&self) -> *mut EnoVm {
        self.core.raw.as_ptr()
    }

    fn dispatch(&self) -> &HostDispatchState {
        unsafe { &*self.core.dispatch }
    }

    pub fn dispatch_id(&self) -> usize {
        self.core.dispatch as usize
    }

    pub fn on_destroy(&self, hook: Box<dyn FnOnce()>) {
        self.dispatch().destroy_hooks.borrow_mut().push(hook);
    }

    pub fn set_module_resolver<F>(&self, resolver: F)
    where
        F: Fn(&JsVm, &str, &str, Option<&str>) -> Result<JsModule, JsValue> + 'static,
    {
        *self.dispatch().resolver.borrow_mut() = Some(Rc::new(Box::new(resolver)));
    }

    pub fn set_spin_event_loop<F>(&self, spinner: F)
    where
        F: Fn(&JsVm, &dyn Fn() -> bool) + 'static,
    {
        *self.dispatch().spinner.borrow_mut() = Some(Rc::new(Box::new(spinner)));
    }

    pub fn set_import_meta_hook<F>(&self, hook: F)
    where
        F: Fn(&JsVm, JsValue, &str) -> Result<(), JsValue> + 'static,
    {
        *self.dispatch().import_meta_hook.borrow_mut() = Some(Rc::new(Box::new(hook)));
    }

    pub fn set_finalize_hook<F>(&self, hook: F)
    where
        F: Fn(u64) + 'static,
    {
        let mut hooks = self.dispatch().finalize_hooks.borrow_mut();
        hooks.clear();
        hooks.push(Rc::new(Box::new(hook)));
    }

    pub fn add_finalize_hook<F>(&self, hook: F)
    where
        F: Fn(u64) + 'static,
    {
        self.dispatch()
            .finalize_hooks
            .borrow_mut()
            .push(Rc::new(Box::new(hook)));
    }

    pub fn drain_finalizers(&self) {
        unsafe { ffi::eno_js_drain_finalizers(self.raw_ptr()) };
    }

    pub fn global(&self) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_global_object(self.raw_ptr()) })
    }

    pub fn collect_garbage(&self) {
        unsafe { ffi::eno_js_collect_garbage(self.raw_ptr()) };
    }

    // ---- Value creation ----

    pub fn undefined(&self) -> JsValue {
        JsValue::undefined()
    }

    pub fn null(&self) -> JsValue {
        JsValue::null()
    }

    pub fn bool(&self, v: bool) -> JsValue {
        JsValue::bool(v)
    }

    pub fn int32(&self, v: i32) -> JsValue {
        JsValue::int32(v)
    }

    pub fn number(&self, v: f64) -> JsValue {
        JsValue::number(v)
    }

    pub fn string(&self, s: &str) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_string(self.raw_ptr(), s.as_ptr(), s.len()) })
    }

    pub fn bigint_i64(&self, v: i64) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_bigint_from_i64(self.raw_ptr(), v) })
    }

    pub fn bigint_u64(&self, v: u64) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_bigint_from_u64(self.raw_ptr(), v) })
    }

    pub fn create_object(&self) -> JsValue {
        let res = unsafe { ffi::eno_js_object_create(self.raw_ptr()) };
        debug_assert!(res.ok);
        JsValue::from_raw(res.value)
    }

    pub fn create_object_with_proto(&self, proto: JsValue) -> JsValue {
        let res = unsafe { ffi::eno_js_object_create_with_proto(self.raw_ptr(), proto.raw()) };
        debug_assert!(res.ok);
        JsValue::from_raw(res.value)
    }

    pub fn create_array(&self, items: &[JsValue]) -> JsValue {
        let raw_items: Vec<EnoJsValue> = items.iter().map(|v| v.raw()).collect();
        let res = unsafe {
            ffi::eno_js_array_create(self.raw_ptr(), raw_items.as_ptr(), raw_items.len())
        };
        debug_assert!(res.ok);
        JsValue::from_raw(res.value)
    }

    pub fn create_uint8_array(&self, bytes: &[u8]) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_uint8_array_from_bytes(self.raw_ptr(), bytes.as_ptr(), bytes.len())
        })
    }

    pub fn create_array_buffer(&self, bytes: &[u8]) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_array_buffer_from_bytes(self.raw_ptr(), bytes.as_ptr(), bytes.len())
        })
    }

    pub fn create_function<F>(&self, name: &str, arity: i32, f: F) -> Result<JsValue, JsValue>
    where
        F: FnMut(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue> + 'static,
    {
        self.register_callback(
            name,
            arity,
            false,
            HostCallback::Exclusive(Rc::new(RefCell::new(Box::new(f)))),
        )
    }

    pub fn create_shared_function<F>(
        &self,
        name: &str,
        arity: i32,
        f: F,
    ) -> Result<JsValue, JsValue>
    where
        F: Fn(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue> + 'static,
    {
        self.register_callback(name, arity, false, HostCallback::Shared(Rc::new(f)))
    }

    pub fn create_constructor<F>(&self, name: &str, arity: i32, f: F) -> Result<JsValue, JsValue>
    where
        F: FnMut(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue> + 'static,
    {
        self.register_callback(
            name,
            arity,
            true,
            HostCallback::Exclusive(Rc::new(RefCell::new(Box::new(f)))),
        )
    }

    fn register_callback(
        &self,
        name: &str,
        arity: i32,
        is_constructor: bool,
        cb: HostCallback,
    ) -> Result<JsValue, JsValue> {
        let fn_id = {
            let mut next = self.dispatch().next_fn_id.borrow_mut();
            let id = *next;
            *next += 1;
            id
        };
        self.dispatch().callbacks.borrow_mut().insert(fn_id, cb);

        wrap_res(unsafe {
            ffi::eno_js_function_create(
                self.raw_ptr(),
                name.as_ptr(),
                name.len(),
                arity,
                fn_id,
                is_constructor,
            )
        })
    }

    // ---- Errors & Throwing helpers ----

    pub fn create_error(&self, kind: ErrorKind, msg: &str, code: Option<&str>) -> JsValue {
        let (code_ptr, code_len) = code.map_or((std::ptr::null(), 0), |c| (c.as_ptr(), c.len()));
        JsValue::from_raw(unsafe {
            ffi::eno_js_error_create(
                self.raw_ptr(),
                kind as u8,
                msg.as_ptr(),
                msg.len(),
                code_ptr,
                code_len,
            )
        })
    }

    pub fn throw_error<T>(&self, msg: &str) -> Result<T, JsValue> {
        Err(self.create_error(ErrorKind::Error, msg, None))
    }

    pub fn throw_type_error<T>(&self, msg: &str) -> Result<T, JsValue> {
        Err(self.create_error(ErrorKind::TypeError, msg, None))
    }

    pub fn throw_range_error<T>(&self, msg: &str) -> Result<T, JsValue> {
        Err(self.create_error(ErrorKind::RangeError, msg, None))
    }

    pub fn throw_code_error<T>(&self, code: &str, msg: &str) -> Result<T, JsValue> {
        Err(self.create_error(ErrorKind::Error, msg, Some(code)))
    }

    pub fn format_error(&self, err: JsValue) -> String {
        let mut out = ffi::EnoString {
            ptr: std::ptr::null_mut(),
            len: 0,
        };
        unsafe { ffi::eno_js_error_format(self.raw_ptr(), err.raw(), &mut out) };
        take_ffi_string(out)
    }

    // ---- Conversions & Inspection ----

    pub fn to_number(&self, val: JsValue) -> Result<f64, JsValue> {
        let mut out = 0.0;
        let res = unsafe { ffi::eno_js_to_number(self.raw_ptr(), val.raw(), &mut out) };
        if res.ok {
            Ok(out)
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn with_utf8<R, F>(&self, val: JsValue, f: F) -> Result<R, JsValue>
    where
        F: FnOnce(&str) -> R,
    {
        struct Ctx<R, F> {
            f: Option<F>,
            out: Option<R>,
        }
        extern "C" fn visit<R, F>(ctx: *mut c_void, ptr: *const u8, len: usize)
        where
            F: FnOnce(&str) -> R,
        {
            let ctx = unsafe { &mut *ctx.cast::<Ctx<R, F>>() };
            let bytes = if ptr.is_null() || len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(ptr, len) }
            };
            let s = unsafe { std::str::from_utf8_unchecked(bytes) };
            if let Some(func) = ctx.f.take() {
                ctx.out = Some(func(s));
            }
        }
        let mut ctx = Ctx {
            f: Some(f),
            out: None,
        };
        let res = unsafe {
            ffi::eno_js_to_utf8_cb(
                self.raw_ptr(),
                val.raw(),
                (&raw mut ctx).cast::<c_void>(),
                visit::<R, F>,
            )
        };
        if res.ok {
            Ok(ctx.out.expect("utf8 visitor did not run"))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn to_utf8(&self, val: JsValue) -> Result<String, JsValue> {
        self.with_utf8(val, str::to_owned)
    }

    pub fn extract_bytes(&self, val: JsValue) -> Option<Vec<u8>> {
        let mut out = ffi::EnoBytes {
            ptr: std::ptr::null_mut(),
            len: 0,
        };
        if unsafe { ffi::eno_js_extract_bytes(val.raw(), &mut out) } {
            Some(take_ffi_bytes(out))
        } else {
            None
        }
    }

    pub fn write_bytes(&self, val: JsValue, offset: usize, src: &[u8]) -> bool {
        unsafe { ffi::eno_js_write_bytes(val.raw(), offset, src.as_ptr(), src.len()) }
    }

    // ---- Object & Property operations ----

    pub fn array_len(&self, arr: JsValue) -> Option<usize> {
        let mut ok = false;
        let len = unsafe { ffi::eno_js_array_length(self.raw_ptr(), arr.raw(), &mut ok) };
        if ok {
            Some(len)
        } else {
            None
        }
    }

    pub fn get(&self, obj: JsValue, key: &str) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_object_get(self.raw_ptr(), obj.raw(), key.as_ptr(), key.len())
        })
    }

    pub fn get_index(&self, obj: JsValue, idx: u32) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_object_get_index(self.raw_ptr(), obj.raw(), idx) })
    }

    pub fn set(&self, obj: JsValue, key: &str, val: JsValue) -> Result<(), JsValue> {
        let res = unsafe {
            ffi::eno_js_object_set(
                self.raw_ptr(),
                obj.raw(),
                key.as_ptr(),
                key.len(),
                val.raw(),
            )
        };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn set_direct(&self, obj: JsValue, key: &str, val: JsValue) -> Result<(), JsValue> {
        let res = unsafe {
            ffi::eno_js_object_set_direct(
                self.raw_ptr(),
                obj.raw(),
                key.as_ptr(),
                key.len(),
                val.raw(),
            )
        };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn set_direct_str(&self, obj: JsValue, key: &str, val: &str) -> Result<(), JsValue> {
        self.set_direct(obj, key, self.string(val))
    }

    pub fn set_index(&self, obj: JsValue, idx: u32, val: JsValue) -> Result<(), JsValue> {
        let res =
            unsafe { ffi::eno_js_object_set_index(self.raw_ptr(), obj.raw(), idx, val.raw()) };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn define_readonly(
        &self,
        obj: JsValue,
        key: &str,
        val: JsValue,
        enumerable: bool,
    ) -> Result<(), JsValue> {
        let res = unsafe {
            ffi::eno_js_object_define_readonly(
                self.raw_ptr(),
                obj.raw(),
                key.as_ptr(),
                key.len(),
                val.raw(),
                enumerable,
            )
        };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn set_method<F>(
        &self,
        obj: JsValue,
        name: &str,
        arity: i32,
        f: F,
    ) -> Result<JsValue, JsValue>
    where
        F: FnMut(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue> + 'static,
    {
        let fn_val = self.create_function(name, arity, f)?;
        self.set(obj, name, fn_val)?;
        Ok(fn_val)
    }

    pub fn set_shared_method<F>(
        &self,
        obj: JsValue,
        name: &str,
        arity: i32,
        f: F,
    ) -> Result<JsValue, JsValue>
    where
        F: Fn(&JsVm, JsValue, &[JsValue]) -> Result<JsValue, JsValue> + 'static,
    {
        let fn_val = self.create_shared_function(name, arity, f)?;
        self.set(obj, name, fn_val)?;
        Ok(fn_val)
    }

    pub fn set_str(&self, obj: JsValue, key: &str, val: &str) -> Result<(), JsValue> {
        self.set(obj, key, self.string(val))
    }

    pub fn has_own(&self, obj: JsValue, key: &str) -> Result<bool, JsValue> {
        let mut out = false;
        let res = unsafe {
            ffi::eno_js_object_has_own(self.raw_ptr(), obj.raw(), key.as_ptr(), key.len(), &mut out)
        };
        if res.ok {
            Ok(out)
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn keys(&self, obj: JsValue) -> Result<Vec<String>, JsValue> {
        let arr = wrap_res(unsafe { ffi::eno_js_object_keys(self.raw_ptr(), obj.raw()) })?;
        let len = self.array_len(arr).unwrap_or(0);
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            let item = self.get_index(arr, i as u32)?;
            out.push(self.to_utf8(item)?);
        }
        Ok(out)
    }

    pub fn for_each_own_prop<F>(&self, obj: JsValue, f: F) -> Result<(), JsValue>
    where
        F: FnMut(&str, JsValue) -> Result<(), JsValue>,
    {
        struct Ctx<F> {
            f: F,
            err: Option<JsValue>,
        }
        extern "C" fn visit<F>(
            ctx: *mut c_void,
            key_ptr: *const u8,
            key_len: usize,
            val: ffi::EnoJsValue,
        ) -> bool
        where
            F: FnMut(&str, JsValue) -> Result<(), JsValue>,
        {
            let ctx = unsafe { &mut *ctx.cast::<Ctx<F>>() };
            let bytes = if key_ptr.is_null() || key_len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(key_ptr, key_len) }
            };
            let key = unsafe { std::str::from_utf8_unchecked(bytes) };
            match (ctx.f)(key, JsValue::from_raw(val)) {
                Ok(()) => true,
                Err(err) => {
                    ctx.err = Some(err);
                    false
                }
            }
        }
        let mut ctx = Ctx { f, err: None };
        let res = unsafe {
            ffi::eno_js_object_for_each_own_prop(
                self.raw_ptr(),
                obj.raw(),
                (&raw mut ctx).cast::<c_void>(),
                visit::<F>,
            )
        };
        if !res.ok {
            return Err(JsValue::from_raw(res.value));
        }
        if let Some(err) = ctx.err {
            return Err(err);
        }
        Ok(())
    }

    pub fn own_keys(&self, obj: JsValue) -> Result<Vec<JsValue>, JsValue> {
        let arr = wrap_res(unsafe { ffi::eno_js_object_own_keys(self.raw_ptr(), obj.raw()) })?;
        let len = self.array_len(arr).unwrap_or(0);
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            out.push(self.get_index(arr, i as u32)?);
        }
        Ok(out)
    }

    pub fn set_prototype(&self, obj: JsValue, proto: JsValue) -> Result<bool, JsValue> {
        let res =
            unsafe { ffi::eno_js_object_set_prototype(self.raw_ptr(), obj.raw(), proto.raw()) };
        if res.ok {
            Ok(JsValue::from_raw(res.value).to_bool())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn get_prototype(&self, obj: JsValue) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_object_get_prototype(self.raw_ptr(), obj.raw()) })
    }

    pub fn instance_of(&self, val: JsValue, ctor: JsValue) -> Result<bool, JsValue> {
        let mut out = false;
        let res =
            unsafe { ffi::eno_js_instance_of(self.raw_ptr(), val.raw(), ctor.raw(), &mut out) };
        if res.ok {
            Ok(out)
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn call(
        &self,
        fn_val: JsValue,
        this_val: JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsValue> {
        let raw_args: Vec<EnoJsValue> = args.iter().map(|v| v.raw()).collect();
        wrap_res(unsafe {
            ffi::eno_js_call(
                self.raw_ptr(),
                fn_val.raw(),
                this_val.raw(),
                raw_args.as_ptr(),
                raw_args.len(),
            )
        })
    }

    pub fn construct(&self, ctor: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let raw_args: Vec<EnoJsValue> = args.iter().map(|v| v.raw()).collect();
        wrap_res(unsafe {
            ffi::eno_js_construct(
                self.raw_ptr(),
                ctor.raw(),
                raw_args.as_ptr(),
                raw_args.len(),
            )
        })
    }

    // ---- JSON & Promises ----

    pub fn json_parse(&self, json: &str) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_json_parse(self.raw_ptr(), json.as_ptr(), json.len()) })
    }

    pub fn json_stringify(
        &self,
        val: JsValue,
        replacer: JsValue,
        space: JsValue,
    ) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_json_stringify(self.raw_ptr(), val.raw(), replacer.raw(), space.raw())
        })
    }

    pub fn create_promise(&self) -> Result<JsPromiseCap, JsValue> {
        let mut cap = std::ptr::null_mut();
        let mut promise = 0;
        let res = unsafe { ffi::eno_js_promise_create(self.raw_ptr(), &mut cap, &mut promise) };
        if res.ok {
            Ok(JsPromiseCap::from_raw(cap, JsValue::from_raw(promise)))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn promise_state(&self, promise: JsValue) -> Option<PromiseState> {
        let mut result_raw = 0;
        let state = unsafe { ffi::eno_js_promise_state(promise.raw(), &mut result_raw) };
        match state {
            0 => Some(PromiseState::Pending),
            1 => Some(PromiseState::Fulfilled(JsValue::from_raw(result_raw))),
            2 => Some(PromiseState::Rejected(JsValue::from_raw(result_raw))),
            _ => None,
        }
    }

    pub fn mark_promise_handled(&self, promise: JsValue) {
        unsafe { ffi::eno_js_promise_mark_handled(promise.raw()) };
    }

    // ---- Scripts, Modules, Microtasks ----

    pub fn eval_script(&self, code: &str, filename: &str) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_eval_script(
                self.raw_ptr(),
                code.as_ptr(),
                code.len(),
                filename.as_ptr(),
                filename.len(),
            )
        })
    }

    pub fn check_script(&self, code: &str, filename: &str) -> Result<(), JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_check_script(
                self.raw_ptr(),
                code.as_ptr(),
                code.len(),
                filename.as_ptr(),
                filename.len(),
            )
        })
        .map(|_| ())
    }

    pub fn check_module(&self, code: &str, filename: &str) -> Result<(), JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_check_module(
                self.raw_ptr(),
                code.as_ptr(),
                code.len(),
                filename.as_ptr(),
                filename.len(),
            )
        })
        .map(|_| ())
    }

    pub fn parse_source_module(&self, code: &str, filename: &str) -> Result<JsModule, JsValue> {
        let mut handle = std::ptr::null_mut();
        let res = unsafe {
            ffi::eno_js_parse_source_module(
                self.raw_ptr(),
                code.as_ptr(),
                code.len(),
                filename.as_ptr(),
                filename.len(),
                &mut handle,
            )
        };
        if res.ok {
            Ok(JsModule::from_raw(handle))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn parse_json_module(&self, code: &str, filename: &str) -> Result<JsModule, JsValue> {
        let mut handle = std::ptr::null_mut();
        let res = unsafe {
            ffi::eno_js_parse_json_module(
                self.raw_ptr(),
                code.as_ptr(),
                code.len(),
                filename.as_ptr(),
                filename.len(),
                &mut handle,
            )
        };
        if res.ok {
            Ok(JsModule::from_raw(handle))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn parse_builtin_esm_module(
        &self,
        specifier: &str,
        exports_obj: JsValue,
        stub_code: &str,
    ) -> Result<JsModule, JsValue> {
        let mut handle = std::ptr::null_mut();
        let res = unsafe {
            ffi::eno_js_parse_builtin_esm_module(
                self.raw_ptr(),
                specifier.as_ptr(),
                specifier.len(),
                exports_obj.raw(),
                stub_code.as_ptr(),
                stub_code.len(),
                &mut handle,
            )
        };
        if res.ok {
            Ok(JsModule::from_raw(handle))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn get_cached_module(&self, key: &str) -> Option<JsModule> {
        let mut handle = std::ptr::null_mut();
        let found = unsafe {
            ffi::eno_js_get_cached_module(self.raw_ptr(), key.as_ptr(), key.len(), &mut handle)
        };
        if found && !handle.is_null() {
            Some(JsModule::from_raw(handle))
        } else {
            None
        }
    }

    pub fn drain_microtasks(&self) {
        unsafe { ffi::eno_js_drain_microtasks(self.raw_ptr()) };
    }

    pub fn has_pending_microtasks(&self) -> bool {
        unsafe { ffi::eno_js_has_pending_microtasks(self.raw_ptr()) }
    }

    pub fn async_context_id(&self) -> u64 {
        unsafe { ffi::eno_js_get_async_context_id(self.raw_ptr()) }
    }

    pub fn set_async_context_id(&self, id: u64) {
        unsafe { ffi::eno_js_set_async_context_id(self.raw_ptr(), id) };
    }

    pub fn take_unhandled_rejections(&self) -> Vec<JsRoot> {
        let mut ptr = std::ptr::null_mut();
        let count = unsafe { ffi::eno_js_take_unhandled_rejections(self.raw_ptr(), &mut ptr) };
        if ptr.is_null() || count == 0 {
            return Vec::new();
        }
        let handles = unsafe { std::slice::from_raw_parts(ptr, count) };
        let roots: Vec<JsRoot> = handles
            .iter()
            .filter_map(|&p| NonNull::new(p).map(JsRoot::from_raw_handle))
            .collect();
        // Free outer array only (individual JsRoot handles are now owned by returned Vec)
        unsafe {
            libc_free_array(ptr.cast::<c_void>());
        }
        roots
    }

    // ---- Node-API (N-API) primitives ----

    pub fn create_weak(&self, val: JsValue) -> JsWeak {
        JsWeak::new(val)
    }

    pub fn create_external(&self, slot_id: u64) -> Result<(JsValue, Option<JsFinalizer>), JsValue> {
        let mut fin_ptr = std::ptr::null_mut();
        let res = unsafe { ffi::eno_js_external_create(self.raw_ptr(), slot_id, &mut fin_ptr) };
        let val = wrap_res(res)?;
        let fin = (!fin_ptr.is_null()).then(|| JsFinalizer::from_raw(fin_ptr));
        Ok((val, fin))
    }

    pub fn external_slot(&self, val: JsValue) -> Option<u64> {
        let mut slot = 0;
        let ok = unsafe { ffi::eno_js_external_get_slot(self.raw_ptr(), val.raw(), &mut slot) };
        ok.then_some(slot)
    }

    pub fn set_private_slot(&self, obj: JsValue, slot_kind: u8, val: u64) -> Result<(), JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_object_set_private_slot(self.raw_ptr(), obj.raw(), slot_kind, val)
        })?;
        Ok(())
    }

    pub fn get_private_slot(&self, obj: JsValue, slot_kind: u8) -> Option<u64> {
        let mut val = 0;
        let ok = unsafe {
            ffi::eno_js_object_get_private_slot(self.raw_ptr(), obj.raw(), slot_kind, &mut val)
        };
        ok.then_some(val)
    }

    pub fn clear_private_slot(&self, obj: JsValue, slot_kind: u8) -> bool {
        unsafe { ffi::eno_js_object_clear_private_slot(self.raw_ptr(), obj.raw(), slot_kind) }
    }

    pub fn attach_finalizer(
        &self,
        obj: JsValue,
        finalizer_id: u64,
    ) -> Result<Option<JsFinalizer>, JsValue> {
        let mut fin_ptr = std::ptr::null_mut();
        wrap_res(unsafe {
            ffi::eno_js_object_attach_finalizer(
                self.raw_ptr(),
                obj.raw(),
                finalizer_id,
                &mut fin_ptr,
            )
        })?;
        Ok((!fin_ptr.is_null()).then(|| JsFinalizer::from_raw(fin_ptr)))
    }

    pub fn buffer_info(&self, val: JsValue) -> BufferInfo {
        let mut data = std::ptr::null_mut();
        let mut byte_len = 0usize;
        let mut ta_kind = -1i32;
        let mut ab_raw = unsafe { ffi::eno_js_undefined() };
        let mut byte_offset = 0usize;
        let code = unsafe {
            ffi::eno_js_buffer_info(
                val.raw(),
                &mut data,
                &mut byte_len,
                &mut ta_kind,
                &mut ab_raw,
                &mut byte_offset,
            )
        };
        let kind = match code {
            1 => BufferKind::ArrayBuffer,
            2 => BufferKind::TypedArray,
            3 => BufferKind::DataView,
            _ => BufferKind::None,
        };
        BufferInfo {
            kind,
            data,
            byte_len,
            typedarray_type: ta_kind,
            array_buffer: JsValue::from_raw(ab_raw),
            byte_offset,
        }
    }

    pub fn create_array_buffer_uninit(
        &self,
        byte_length: usize,
    ) -> Result<(JsValue, *mut u8), JsValue> {
        let mut ptr = std::ptr::null_mut();
        let val = wrap_res(unsafe {
            ffi::eno_js_arraybuffer_create(self.raw_ptr(), byte_length, &mut ptr)
        })?;
        Ok((val, ptr))
    }

    pub fn detach_array_buffer(&self, ab: JsValue) -> Result<(), JsValue> {
        wrap_res(unsafe { ffi::eno_js_arraybuffer_detach(self.raw_ptr(), ab.raw()) })?;
        Ok(())
    }

    pub fn is_detached_arraybuffer(&self, ab: JsValue) -> bool {
        unsafe { ffi::eno_js_arraybuffer_is_detached(ab.raw()) }
    }

    pub fn create_typed_array(
        &self,
        ta_kind: i32,
        length: usize,
        ab: JsValue,
        byte_offset: usize,
    ) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_typedarray_create(self.raw_ptr(), ta_kind, length, ab.raw(), byte_offset)
        })
    }

    pub fn is_dataview(&self, val: JsValue) -> bool {
        unsafe { ffi::eno_js_is_dataview(val.raw()) }
    }

    pub fn create_dataview(
        &self,
        byte_length: usize,
        ab: JsValue,
        byte_offset: usize,
    ) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_dataview_create(self.raw_ptr(), byte_length, ab.raw(), byte_offset)
        })
    }

    pub fn create_date(&self, time_ms: f64) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_date_create(self.raw_ptr(), time_ms) })
    }

    pub fn is_date(&self, val: JsValue) -> bool {
        unsafe { ffi::eno_js_is_date(val.raw()) }
    }

    pub fn date_value(&self, val: JsValue) -> Option<f64> {
        let mut ms = 0.0;
        let ok = unsafe { ffi::eno_js_date_value(val.raw(), &mut ms) };
        ok.then_some(ms)
    }

    pub fn bigint_from_words(&self, is_negative: bool, words: &[u64]) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_bigint_from_words(self.raw_ptr(), is_negative, words.len(), words.as_ptr())
        })
    }

    pub fn bigint_to_words(
        &self,
        val: JsValue,
        out_words: Option<&mut [u64]>,
    ) -> Option<(bool, usize)> {
        let mut is_neg = false;
        let (mut count, ptr) = match out_words {
            Some(buf) => (buf.len(), buf.as_mut_ptr()),
            None => (0, std::ptr::null_mut()),
        };
        let ok = unsafe { ffi::eno_js_bigint_to_words(val.raw(), &mut is_neg, &mut count, ptr) };
        ok.then_some((is_neg, count))
    }

    pub fn strict_equals(&self, lhs: JsValue, rhs: JsValue) -> bool {
        unsafe { ffi::eno_js_strict_equals(lhs.raw(), rhs.raw()) }
    }

    pub fn new_target(&self) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_get_new_target(self.raw_ptr()) })
    }

    pub fn get_val(&self, obj: JsValue, key: JsValue) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_object_get_val(self.raw_ptr(), obj.raw(), key.raw()) })
    }

    pub fn set_val(&self, obj: JsValue, key: JsValue, val: JsValue) -> Result<(), JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_object_set_val(self.raw_ptr(), obj.raw(), key.raw(), val.raw())
        })?;
        Ok(())
    }

    pub fn has_val(&self, obj: JsValue, key: JsValue) -> Result<bool, JsValue> {
        let mut out = false;
        wrap_res(unsafe {
            ffi::eno_js_object_has_val(self.raw_ptr(), obj.raw(), key.raw(), &mut out)
        })?;
        Ok(out)
    }

    pub fn has_own_val(&self, obj: JsValue, key: JsValue) -> Result<bool, JsValue> {
        let mut out = false;
        wrap_res(unsafe {
            ffi::eno_js_object_has_own_val(self.raw_ptr(), obj.raw(), key.raw(), &mut out)
        })?;
        Ok(out)
    }

    pub fn delete_val(&self, obj: JsValue, key: JsValue) -> Result<bool, JsValue> {
        let mut out = false;
        wrap_res(unsafe {
            ffi::eno_js_object_delete_val(self.raw_ptr(), obj.raw(), key.raw(), &mut out)
        })?;
        Ok(out)
    }

    pub fn define_prop_val(
        &self,
        obj: JsValue,
        key: JsValue,
        spec: PropDescSpec,
    ) -> Result<(), JsValue> {
        let undef = unsafe { ffi::eno_js_undefined() };
        wrap_res(unsafe {
            ffi::eno_js_object_define_prop_val(
                self.raw_ptr(),
                obj.raw(),
                key.raw(),
                spec.value.is_some(),
                spec.value.map(|v| v.raw()).unwrap_or(undef),
                spec.getter.is_some(),
                spec.getter.map(|v| v.raw()).unwrap_or(undef),
                spec.setter.is_some(),
                spec.setter.map(|v| v.raw()).unwrap_or(undef),
                spec.writable,
                spec.enumerable,
                spec.configurable,
            )
        })?;
        Ok(())
    }

    pub fn set_integrity(&self, obj: JsValue, sealed: bool) -> Result<(), JsValue> {
        wrap_res(unsafe { ffi::eno_js_object_set_integrity(self.raw_ptr(), obj.raw(), sealed) })?;
        Ok(())
    }

    pub fn get_all_property_names(
        &self,
        obj: JsValue,
        own_only: bool,
        filter: u32,
        numbers_to_strings: bool,
    ) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_object_get_all_property_names(
                self.raw_ptr(),
                obj.raw(),
                own_only,
                filter,
                numbers_to_strings,
            )
        })
    }

    pub fn gc_heap_ptr(&self) -> *mut c_void {
        unsafe { ffi::eno_js_vm_get_gc_heap(self.raw_ptr()) }
    }

    pub fn gc_visitor_visit_val(visitor: *mut c_void, val: JsValue) {
        unsafe { ffi::eno_js_gc_visitor_visit_val(visitor, val.raw()) };
    }

    pub fn wasm_owner_create(&self, wasm_cell: *mut c_void) -> Result<JsValue, JsValue> {
        wrap_res(unsafe { ffi::eno_js_wasm_owner_create(self.raw_ptr(), wasm_cell) })
    }

    pub fn wasm_box_value(&self, val: JsValue) -> u64 {
        unsafe { ffi::eno_js_wasm_box_value(self.raw_ptr(), val.raw()) }
    }

    pub fn wasm_unbox_value(host_ref: u64) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_wasm_unbox_value(host_ref) })
    }

    pub fn create_array_buffer_from_external_storage(
        &self,
        owner: JsValue,
        handle_bits: u64,
        fixed_byte_len: usize,
    ) -> Result<JsValue, JsValue> {
        wrap_res(unsafe {
            ffi::eno_js_arraybuffer_from_external_storage(
                self.raw_ptr(),
                owner.raw(),
                handle_bits,
                fixed_byte_len,
            )
        })
    }
}

unsafe extern "C" {
    #[link_name = "free"]
    fn libc_free_array(ptr: *mut c_void);
}

#[inline]
fn wrap_res(res: EnoResult) -> Result<JsValue, JsValue> {
    if res.ok {
        Ok(JsValue::from_raw(res.value))
    } else {
        Err(JsValue::from_raw(res.value))
    }
}

thread_local! {
    static ACTIVE_VMS: RefCell<HashMap<usize, Weak<JsVmCore>>> = RefCell::new(HashMap::new());
}

/// Kept for API compatibility; `JsVm` automatically tracks thread-local active VMs on creation.
pub struct VmThreadGuard;

impl VmThreadGuard {
    pub fn enter(_vm: &JsVm) -> Self {
        Self
    }
}

fn current_vm_for(host_ctx: *mut c_void) -> Option<JsVm> {
    let key = host_ctx as usize;
    ACTIVE_VMS.with(|map| {
        map.borrow()
            .get(&key)
            .and_then(Weak::upgrade)
            .map(|core| JsVm {
                core,
                _not_send_sync: PhantomData,
            })
    })
}

extern "C" fn trampoline_call_fn(
    host_ctx: *mut c_void,
    fn_id: u64,
    this_val: EnoJsValue,
    args_ptr: *const EnoJsValue,
    arg_count: usize,
) -> EnoResult {
    let Some(vm) = current_vm_for(host_ctx) else {
        return EnoResult {
            ok: true,
            value: unsafe { ffi::eno_js_undefined() },
        };
    };
    let cb_opt = vm.dispatch().callbacks.borrow().get(&fn_id).cloned();
    let Some(cb) = cb_opt else {
        return EnoResult {
            ok: true,
            value: unsafe { ffi::eno_js_undefined() },
        };
    };

    let raw_slice = if arg_count == 0 || args_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(args_ptr, arg_count) }
    };
    let args: Vec<JsValue> = raw_slice.iter().copied().map(JsValue::from_raw).collect();

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &cb {
        HostCallback::Exclusive(cell) => {
            let mut borrowed = cell.borrow_mut();
            borrowed(&vm, JsValue::from_raw(this_val), &args)
        }
        HostCallback::Shared(shared) => shared(&vm, JsValue::from_raw(this_val), &args),
    }));

    match result {
        Ok(Ok(val)) => EnoResult {
            ok: true,
            value: val.raw(),
        },
        Ok(Err(err)) => EnoResult {
            ok: false,
            value: err.raw(),
        },
        Err(_) => {
            let err = vm.create_error(ErrorKind::Error, "Rust host callback panicked", None);
            EnoResult {
                ok: false,
                value: err.raw(),
            }
        }
    }
}

extern "C" fn trampoline_drop_fn(host_ctx: *mut c_void, fn_id: u64) {
    let Some(dispatch) = (unsafe { host_ctx.cast::<HostDispatchState>().as_ref() }) else {
        return;
    };
    if let Ok(mut map) = dispatch.callbacks.try_borrow_mut() {
        map.remove(&fn_id);
    }
}

extern "C" fn trampoline_resolve_module(
    host_ctx: *mut c_void,
    _vm_ptr: *mut EnoVm,
    referrer_ptr: *const u8,
    referrer_len: usize,
    specifier_ptr: *const u8,
    specifier_len: usize,
    attr_type_ptr: *const u8,
    attr_type_len: usize,
    out_module: *mut *mut EnoModuleHandle,
) -> EnoResult {
    let Some(vm) = current_vm_for(host_ctx) else {
        return EnoResult {
            ok: false,
            value: unsafe { ffi::eno_js_undefined() },
        };
    };
    let resolver_opt = vm.dispatch().resolver.borrow().clone();
    let Some(resolver) = resolver_opt else {
        let err = vm.create_error(ErrorKind::Error, "Module resolver not configured", None);
        return EnoResult {
            ok: false,
            value: err.raw(),
        };
    };

    let referrer = slice_to_str(referrer_ptr, referrer_len);
    let specifier = slice_to_str(specifier_ptr, specifier_len);
    let attr_type = if attr_type_len > 0 && !attr_type_ptr.is_null() {
        Some(slice_to_str(attr_type_ptr, attr_type_len))
    } else {
        None
    };

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        resolver(&vm, referrer, specifier, attr_type)
    }));
    match res {
        Ok(Ok(module)) => {
            unsafe {
                *out_module = module.into_raw();
            }
            EnoResult {
                ok: true,
                value: unsafe { ffi::eno_js_undefined() },
            }
        }
        Ok(Err(err)) => EnoResult {
            ok: false,
            value: err.raw(),
        },
        Err(_) => {
            let err = vm.create_error(ErrorKind::Error, "Module resolver panicked", None);
            EnoResult {
                ok: false,
                value: err.raw(),
            }
        }
    }
}

extern "C" fn trampoline_spin_event_loop(
    host_ctx: *mut c_void,
    _vm_ptr: *mut EnoVm,
    goal_met: EnoGoalCheckFn,
    goal_ctx: *mut c_void,
) {
    let Some(vm) = current_vm_for(host_ctx) else {
        return;
    };
    let spinner_opt = vm.dispatch().spinner.borrow().clone();
    if let Some(spinner) = spinner_opt {
        let check = || goal_met(goal_ctx);
        spinner(&vm, &check);
    } else {
        while !goal_met(goal_ctx) {
            vm.drain_microtasks();
        }
    }
}

fn slice_to_str<'a>(ptr: *const u8, len: usize) -> &'a str {
    if ptr.is_null() || len == 0 {
        ""
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        std::str::from_utf8(bytes).unwrap_or("")
    }
}

extern "C" fn trampoline_populate_import_meta(
    host_ctx: *mut c_void,
    _vm_ptr: *mut EnoVm,
    meta_bag: EnoJsValue,
    filename_ptr: *const u8,
    filename_len: usize,
) -> EnoResult {
    let Some(vm) = current_vm_for(host_ctx) else {
        return EnoResult {
            ok: false,
            value: unsafe { ffi::eno_js_undefined() },
        };
    };
    let hook_opt = vm.dispatch().import_meta_hook.borrow().clone();
    let Some(hook) = hook_opt else {
        return EnoResult {
            ok: false,
            value: unsafe { ffi::eno_js_undefined() },
        };
    };
    let fname = slice_to_str(filename_ptr, filename_len);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        hook(&vm, JsValue::from_raw(meta_bag), fname)
    }));
    match res {
        Ok(Ok(())) => EnoResult {
            ok: true,
            value: unsafe { ffi::eno_js_undefined() },
        },
        Ok(Err(err)) => EnoResult {
            ok: false,
            value: err.raw(),
        },
        Err(_) => EnoResult {
            ok: false,
            value: unsafe { ffi::eno_js_undefined() },
        },
    }
}

extern "C" fn trampoline_finalize(host_ctx: *mut c_void, finalizer_id: u64) {
    let hooks = if let Some(vm) = current_vm_for(host_ctx) {
        Some(vm.dispatch().finalize_hooks.borrow().clone())
    } else if let Some(dispatch) = unsafe { host_ctx.cast::<HostDispatchState>().as_ref() } {
        Some(dispatch.finalize_hooks.borrow().clone())
    } else {
        return;
    };
    if let Some(hooks) = hooks {
        for hook in hooks {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                hook(finalizer_id);
            }));
        }
    }
}
