use crate::ffi::{
    self, EnoFinalizerHandle, EnoJsValue, EnoModuleHandle, EnoPromiseCapHandle, EnoRootHandle,
    EnoValueKind, EnoWeakHandle,
};
use crate::vm::JsVm;
use std::marker::PhantomData;
use std::ptr::NonNull;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Undefined,
    Null,
    Boolean,
    Int32,
    Double,
    String,
    Symbol,
    BigInt,
    Array,
    Function,
    Promise,
    Error,
    ArrayBuffer,
    TypedArray,
    Object,
}

impl From<EnoValueKind> for ValueKind {
    fn from(k: EnoValueKind) -> Self {
        match k {
            EnoValueKind::Undefined => Self::Undefined,
            EnoValueKind::Null => Self::Null,
            EnoValueKind::Boolean => Self::Boolean,
            EnoValueKind::Int32 => Self::Int32,
            EnoValueKind::Double => Self::Double,
            EnoValueKind::String => Self::String,
            EnoValueKind::Symbol => Self::Symbol,
            EnoValueKind::BigInt => Self::BigInt,
            EnoValueKind::Array => Self::Array,
            EnoValueKind::Function => Self::Function,
            EnoValueKind::Promise => Self::Promise,
            EnoValueKind::Error => Self::Error,
            EnoValueKind::ArrayBuffer => Self::ArrayBuffer,
            EnoValueKind::TypedArray => Self::TypedArray,
            EnoValueKind::Object => Self::Object,
        }
    }
}

/// A NaN-boxed 64-bit LibJS value tied to the active VM thread (`!Send + !Sync`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct JsValue {
    raw: EnoJsValue,
    _not_send_sync: PhantomData<*const ()>,
}

impl std::fmt::Debug for JsValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JsValue({:#x}, {:?})", self.raw, self.kind())
    }
}

impl PartialEq for JsValue {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

impl Eq for JsValue {}

impl JsValue {
    #[inline]
    pub const fn from_raw(raw: EnoJsValue) -> Self {
        Self {
            raw,
            _not_send_sync: PhantomData,
        }
    }

    #[inline]
    pub const fn raw(self) -> EnoJsValue {
        self.raw
    }

    #[inline]
    pub fn undefined() -> Self {
        Self::from_raw(unsafe { ffi::eno_js_undefined() })
    }

    #[inline]
    pub fn null() -> Self {
        Self::from_raw(unsafe { ffi::eno_js_null() })
    }

    #[inline]
    pub fn bool(v: bool) -> Self {
        Self::from_raw(unsafe { ffi::eno_js_bool(v) })
    }

    #[inline]
    pub fn int32(v: i32) -> Self {
        Self::from_raw(unsafe { ffi::eno_js_int32(v) })
    }

    #[inline]
    pub fn number(v: f64) -> Self {
        Self::from_raw(unsafe { ffi::eno_js_number(v) })
    }

    #[inline]
    pub fn kind(self) -> ValueKind {
        unsafe { ffi::eno_js_value_kind(self.raw) }.into()
    }

    #[inline]
    pub fn raw_bits(self) -> u64 {
        unsafe { ffi::eno_js_value_raw_bits(self.raw) }
    }

    #[inline]
    pub fn is_undefined(self) -> bool {
        self.kind() == ValueKind::Undefined
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.kind() == ValueKind::Null
    }

    #[inline]
    pub fn is_nullish(self) -> bool {
        matches!(self.kind(), ValueKind::Undefined | ValueKind::Null)
    }

    #[inline]
    pub fn is_bool(self) -> bool {
        self.kind() == ValueKind::Boolean
    }

    #[inline]
    pub fn is_number(self) -> bool {
        matches!(self.kind(), ValueKind::Int32 | ValueKind::Double)
    }

    #[inline]
    pub fn is_string(self) -> bool {
        self.kind() == ValueKind::String
    }

    #[inline]
    pub fn is_array(self) -> bool {
        self.kind() == ValueKind::Array
    }

    #[inline]
    pub fn is_function(self) -> bool {
        self.kind() == ValueKind::Function
    }

    #[inline]
    pub fn is_object_like(self) -> bool {
        matches!(
            self.kind(),
            ValueKind::Object
                | ValueKind::Array
                | ValueKind::Function
                | ValueKind::Promise
                | ValueKind::Error
                | ValueKind::ArrayBuffer
                | ValueKind::TypedArray
        )
    }

    #[inline]
    pub fn to_bool(self) -> bool {
        unsafe { ffi::eno_js_to_bool(self.raw) }
    }

    #[inline]
    pub fn as_i32(self) -> Option<i32> {
        if self.kind() == ValueKind::Int32 {
            Some(unsafe { ffi::eno_js_as_int32(self.raw) })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_f64(self) -> Option<f64> {
        if self.is_number() {
            Some(unsafe { ffi::eno_js_as_double(self.raw) })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_string(self) -> Option<String> {
        let mut out = ffi::EnoString {
            ptr: std::ptr::null_mut(),
            len: 0,
        };
        if unsafe { ffi::eno_js_string_to_utf8(self.raw, &mut out) } {
            Some(take_ffi_string(out))
        } else {
            None
        }
    }

    #[inline]
    pub fn describe(self) -> String {
        let mut out = ffi::EnoString {
            ptr: std::ptr::null_mut(),
            len: 0,
        };
        if unsafe { ffi::eno_js_value_describe(self.raw, &mut out) } {
            take_ffi_string(out)
        } else {
            String::new()
        }
    }

    #[inline]
    pub fn root(self) -> JsRoot {
        JsRoot::new(self)
    }
}

pub(crate) fn take_ffi_string(s: ffi::EnoString) -> String {
    if s.ptr.is_null() || s.len == 0 {
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    let owned = String::from_utf8_lossy(slice).into_owned();
    unsafe { ffi::eno_js_string_free(s.ptr, s.len) };
    owned
}

pub(crate) fn take_ffi_bytes(b: ffi::EnoBytes) -> Vec<u8> {
    if b.ptr.is_null() || b.len == 0 {
        return Vec::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(b.ptr, b.len) };
    let owned = slice.to_vec();
    unsafe { ffi::eno_js_bytes_free(b.ptr, b.len) };
    owned
}

/// A heap-rooted JS value kept alive across LibGC collections (`!Send + !Sync`).
pub struct JsRoot {
    ptr: NonNull<EnoRootHandle>,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsRoot {
    pub fn new(val: JsValue) -> Self {
        let ptr = NonNull::new(unsafe { ffi::eno_js_root_create(val.raw()) })
            .expect("eno_js_root_create returned null");
        Self {
            ptr,
            _not_send_sync: PhantomData,
        }
    }

    pub fn from_raw_handle(ptr: NonNull<EnoRootHandle>) -> Self {
        Self {
            ptr,
            _not_send_sync: PhantomData,
        }
    }

    #[inline]
    pub fn value(&self) -> JsValue {
        JsValue::from_raw(unsafe { ffi::eno_js_root_value(self.ptr.as_ptr()) })
    }
}

impl Clone for JsRoot {
    fn clone(&self) -> Self {
        Self::new(self.value())
    }
}

impl Drop for JsRoot {
    fn drop(&mut self) {
        unsafe { ffi::eno_js_root_destroy(self.ptr.as_ptr()) };
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PromiseState {
    Pending,
    Fulfilled(JsValue),
    Rejected(JsValue),
}

/// Rooted handle to a JavaScript Promise's resolve/reject capability.
pub struct JsPromiseCap {
    cap: NonNull<EnoPromiseCapHandle>,
    promise_root: JsRoot,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsPromiseCap {
    pub(crate) fn from_raw(cap: *mut EnoPromiseCapHandle, promise: JsValue) -> Self {
        Self {
            cap: NonNull::new(cap).expect("null promise capability"),
            promise_root: JsRoot::new(promise),
            _not_send_sync: PhantomData,
        }
    }

    pub fn promise(&self) -> JsValue {
        self.promise_root.value()
    }

    pub fn resolve(self, vm: &JsVm, val: JsValue) -> Result<(), JsValue> {
        let res = unsafe { ffi::eno_js_promise_resolve(vm.raw_ptr(), self.cap.as_ptr(), val.raw()) };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn reject(self, vm: &JsVm, err: JsValue) -> Result<(), JsValue> {
        let res = unsafe { ffi::eno_js_promise_reject(vm.raw_ptr(), self.cap.as_ptr(), err.raw()) };
        if res.ok {
            Ok(())
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }
}

impl Drop for JsPromiseCap {
    fn drop(&mut self) {
        unsafe { ffi::eno_js_promise_cap_destroy(self.cap.as_ptr()) };
    }
}

/// Rooted ECMAScript Module handle (`SourceTextModule` or `SyntheticModule`).
pub struct JsModule {
    ptr: NonNull<EnoModuleHandle>,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsModule {
    pub(crate) fn from_raw(ptr: *mut EnoModuleHandle) -> Self {
        Self {
            ptr: NonNull::new(ptr).expect("null module handle"),
            _not_send_sync: PhantomData,
        }
    }

    pub(crate) fn into_raw(self) -> *mut EnoModuleHandle {
        let p = self.ptr.as_ptr();
        std::mem::forget(self);
        p
    }

    pub fn run(&self, vm: &JsVm) -> Result<JsValue, JsValue> {
        let res = unsafe { ffi::eno_js_module_run(vm.raw_ptr(), self.ptr.as_ptr()) };
        if res.ok {
            Ok(JsValue::from_raw(res.value))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn get_export(&self, vm: &JsVm, name: &str) -> Result<JsValue, JsValue> {
        let res = unsafe {
            ffi::eno_js_module_get_export(vm.raw_ptr(), self.ptr.as_ptr(), name.as_ptr(), name.len())
        };
        if res.ok {
            Ok(JsValue::from_raw(res.value))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }

    pub fn namespace(&self, vm: &JsVm, keys: &[&str]) -> Result<JsValue, JsValue> {
        let ptrs: Vec<*const u8> = keys.iter().map(|k| k.as_ptr()).collect();
        let lens: Vec<usize> = keys.iter().map(|k| k.len()).collect();
        let res = unsafe {
            ffi::eno_js_module_namespace(
                vm.raw_ptr(),
                self.ptr.as_ptr(),
                ptrs.as_ptr(),
                lens.as_ptr(),
                keys.len(),
            )
        };
        if res.ok {
            Ok(JsValue::from_raw(res.value))
        } else {
            Err(JsValue::from_raw(res.value))
        }
    }
}

impl Drop for JsModule {
    fn drop(&mut self) {
        unsafe { ffi::eno_js_module_destroy(self.ptr.as_ptr()) };
    }
}

/// Non-owning weak handle to a JS value (`GC::Weak<GC::Cell>` in C++).
pub struct JsWeak {
    ptr: NonNull<EnoWeakHandle>,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsWeak {
    pub fn new(val: JsValue) -> Self {
        let ptr = NonNull::new(unsafe { ffi::eno_js_weak_create(val.raw()) })
            .expect("eno_js_weak_create returned null");
        Self {
            ptr,
            _not_send_sync: PhantomData,
        }
    }

    pub fn get(&self) -> Option<JsValue> {
        let mut raw = 0;
        let alive = unsafe { ffi::eno_js_weak_get(self.ptr.as_ptr(), &mut raw) };
        if alive {
            Some(JsValue::from_raw(raw))
        } else {
            None
        }
    }
}

impl Drop for JsWeak {
    fn drop(&mut self) {
        unsafe { ffi::eno_js_weak_destroy(self.ptr.as_ptr()) };
    }
}

/// Disarmable handle tracking a GC finalizer attached to a JS object/external.
pub struct JsFinalizer {
    ptr: NonNull<EnoFinalizerHandle>,
    _not_send_sync: PhantomData<*const ()>,
}

impl JsFinalizer {
    pub(crate) fn from_raw(ptr: *mut EnoFinalizerHandle) -> Self {
        Self {
            ptr: NonNull::new(ptr).expect("null finalizer handle"),
            _not_send_sync: PhantomData,
        }
    }

    pub fn disarm(&self) {
        unsafe { ffi::eno_js_finalizer_disarm(self.ptr.as_ptr()) };
    }
}

impl Drop for JsFinalizer {
    fn drop(&mut self) {
        unsafe { ffi::eno_js_finalizer_handle_destroy(self.ptr.as_ptr()) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    None,
    ArrayBuffer,
    TypedArray,
    DataView,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferInfo {
    pub kind: BufferKind,
    pub data: *mut u8,
    pub byte_len: usize,
    pub typedarray_type: i32,
    pub array_buffer: JsValue,
    pub byte_offset: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct PropDescSpec {
    pub value: Option<JsValue>,
    pub getter: Option<JsValue>,
    pub setter: Option<JsValue>,
    pub writable: bool,
    pub enumerable: bool,
    pub configurable: bool,
}
