use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use libloading::Library;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::rc::Rc;
use std::sync::OnceLock;

const FFI_DEFAULT_ABI: u32 = if cfg!(target_arch = "aarch64") {
    1
} else {
    2
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum FfiTypeTag {
    Void = 0,
    Bool = 1,
    I8 = 2,
    U8 = 3,
    I16 = 4,
    U16 = 5,
    I32 = 6,
    U32 = 7,
    I64 = 8,
    U64 = 9,
    F32 = 10,
    F64 = 11,
    Ptr = 12,
    CString = 13,
    Function = 14,
    ISize = 15,
    USize = 16,
}

impl FfiTypeTag {
    fn from_js(vm: &JsVm, val: JsValue) -> Result<Self, JsValue> {
        if let Some(n) = val.as_f64() {
            return match n as i32 {
                0 => Ok(Self::Void),
                1 => Ok(Self::Bool),
                2 => Ok(Self::I8),
                3 => Ok(Self::U8),
                4 => Ok(Self::I16),
                5 => Ok(Self::U16),
                6 => Ok(Self::I32),
                7 => Ok(Self::U32),
                8 => Ok(Self::I64),
                9 => Ok(Self::U64),
                10 => Ok(Self::F32),
                11 => Ok(Self::F64),
                12 => Ok(Self::Ptr),
                13 => Ok(Self::CString),
                14 => Ok(Self::Function),
                15 => Ok(Self::ISize),
                16 => Ok(Self::USize),
                _ => Err(vm.create_error(ErrorKind::TypeError, &format!("Unknown FFIType code {n}"), None)),
            };
        }
        let s = vm.to_utf8(val)?;
        match s.as_str() {
            "void" => Ok(Self::Void),
            "bool" => Ok(Self::Bool),
            "i8" | "char" | "int8_t" => Ok(Self::I8),
            "u8" | "uint8_t" => Ok(Self::U8),
            "i16" | "int16_t" => Ok(Self::I16),
            "u16" | "uint16_t" => Ok(Self::U16),
            "i32" | "int" | "int32_t" => Ok(Self::I32),
            "u32" | "uint32_t" => Ok(Self::U32),
            "i64" | "int64_t" => Ok(Self::I64),
            "u64" | "uint64_t" => Ok(Self::U64),
            "f32" | "float" => Ok(Self::F32),
            "f64" | "double" => Ok(Self::F64),
            "ptr" | "pointer" => Ok(Self::Ptr),
            "cstring" => Ok(Self::CString),
            "function" => Ok(Self::Function),
            "isize" | "ssize_t" => Ok(Self::ISize),
            "usize" | "size_t" => Ok(Self::USize),
            _ => Err(vm.create_error(ErrorKind::TypeError, &format!("Unknown FFI type '{s}'"), None)),
        }
    }
}

#[repr(C)]
struct FfiCif {
    abi: u32,
    nargs: u32,
    arg_types: *mut *mut c_void,
    rtype: *mut c_void,
    bytes: u32,
    flags: u32,
    _pad: [u64; 4],
}

impl Default for FfiCif {
    fn default() -> Self {
        Self {
            abi: 0,
            nargs: 0,
            arg_types: std::ptr::null_mut(),
            rtype: std::ptr::null_mut(),
            bytes: 0,
            flags: 0,
            _pad: [0; 4],
        }
    }
}

type FnPrepCif = unsafe extern "C" fn(*mut FfiCif, u32, u32, *mut c_void, *mut *mut c_void) -> u32;
type FnPrepCifVar =
    unsafe extern "C" fn(*mut FfiCif, u32, u32, u32, *mut c_void, *mut *mut c_void) -> u32;
type FnCall = unsafe extern "C" fn(*mut FfiCif, *const c_void, *mut c_void, *mut *mut c_void);
type FnClosureAlloc = unsafe extern "C" fn(usize, *mut *mut c_void) -> *mut c_void;
type FnClosureFree = unsafe extern "C" fn(*mut c_void);
type ClosureTrampoline = unsafe extern "C" fn(*mut FfiCif, *mut c_void, *mut *mut c_void, *mut c_void);
type FnPrepClosureLoc =
    unsafe extern "C" fn(*mut c_void, *mut FfiCif, ClosureTrampoline, *mut c_void, *mut c_void) -> u32;

struct LibFfi {
    _lib: Library,
    prep_cif: FnPrepCif,
    prep_cif_var: FnPrepCifVar,
    call: FnCall,
    closure_alloc: FnClosureAlloc,
    closure_free: FnClosureFree,
    prep_closure_loc: FnPrepClosureLoc,
    t_void: *mut c_void,
    t_uint8: *mut c_void,
    t_sint8: *mut c_void,
    t_uint16: *mut c_void,
    t_sint16: *mut c_void,
    t_uint32: *mut c_void,
    t_sint32: *mut c_void,
    t_uint64: *mut c_void,
    t_sint64: *mut c_void,
    t_float: *mut c_void,
    t_double: *mut c_void,
    t_pointer: *mut c_void,
}

unsafe impl Send for LibFfi {}
unsafe impl Sync for LibFfi {}

static LIBFFI: OnceLock<Result<LibFfi, String>> = OnceLock::new();

fn load_libffi() -> Result<&'static LibFfi, String> {
    let res = LIBFFI.get_or_init(|| unsafe {
        let mut loaded = None;
        for name in [
            "libffi.so.8",
            "/usr/lib/aarch64-linux-gnu/libffi.so.8",
            "/usr/lib/x86_64-linux-gnu/libffi.so.8",
            "libffi.so.7",
            "libffi.so",
            "libffi.dylib",
        ] {
            if let Ok(lib) = Library::new(name) {
                loaded = Some(lib);
                break;
            }
        }
        let Some(lib) = loaded else {
            return Err("libffi shared library (libffi.so.8) not found".to_string());
        };

        let sym_fn = |name: &[u8]| -> Result<*const c_void, String> {
            let s = lib
                .get::<unsafe extern "C" fn()>(name)
                .map_err(|e| format!("libffi missing {}: {e}", String::from_utf8_lossy(name)))?;
            Ok(s.into_raw().as_raw_ptr() as *const c_void)
        };
        let sym_data = |name: &[u8]| -> Result<*mut c_void, String> {
            let s = lib
                .get::<*const c_void>(name)
                .map_err(|e| format!("libffi missing data {}: {e}", String::from_utf8_lossy(name)))?;
            Ok(s.into_raw().as_raw_ptr())
        };

        let prep_cif: FnPrepCif = std::mem::transmute(sym_fn(b"ffi_prep_cif\0")?);
        let prep_cif_var: FnPrepCifVar = std::mem::transmute(sym_fn(b"ffi_prep_cif_var\0")?);
        let call: FnCall = std::mem::transmute(sym_fn(b"ffi_call\0")?);
        let closure_alloc: FnClosureAlloc = std::mem::transmute(sym_fn(b"ffi_closure_alloc\0")?);
        let closure_free: FnClosureFree = std::mem::transmute(sym_fn(b"ffi_closure_free\0")?);
        let prep_closure_loc: FnPrepClosureLoc =
            std::mem::transmute(sym_fn(b"ffi_prep_closure_loc\0")?);

        Ok(LibFfi {
            t_void: sym_data(b"ffi_type_void\0")?,
            t_uint8: sym_data(b"ffi_type_uint8\0")?,
            t_sint8: sym_data(b"ffi_type_sint8\0")?,
            t_uint16: sym_data(b"ffi_type_uint16\0")?,
            t_sint16: sym_data(b"ffi_type_sint16\0")?,
            t_uint32: sym_data(b"ffi_type_uint32\0")?,
            t_sint32: sym_data(b"ffi_type_sint32\0")?,
            t_uint64: sym_data(b"ffi_type_uint64\0")?,
            t_sint64: sym_data(b"ffi_type_sint64\0")?,
            t_float: sym_data(b"ffi_type_float\0")?,
            t_double: sym_data(b"ffi_type_double\0")?,
            t_pointer: sym_data(b"ffi_type_pointer\0")?,
            _lib: lib,
            prep_cif,
            prep_cif_var,
            call,
            closure_alloc,
            closure_free,
            prep_closure_loc,
        })
    });
    res.as_ref().map_err(|e| e.clone())
}

impl LibFfi {
    fn ffi_type_ptr(&self, tag: FfiTypeTag) -> *mut c_void {
        match tag {
            FfiTypeTag::Void => self.t_void,
            FfiTypeTag::Bool | FfiTypeTag::U8 => self.t_uint8,
            FfiTypeTag::I8 => self.t_sint8,
            FfiTypeTag::U16 => self.t_uint16,
            FfiTypeTag::I16 => self.t_sint16,
            FfiTypeTag::U32 => self.t_uint32,
            FfiTypeTag::I32 => self.t_sint32,
            FfiTypeTag::U64 => self.t_uint64,
            FfiTypeTag::I64 => self.t_sint64,
            FfiTypeTag::ISize => {
                if std::mem::size_of::<isize>() == 8 {
                    self.t_sint64
                } else {
                    self.t_sint32
                }
            }
            FfiTypeTag::USize => {
                if std::mem::size_of::<usize>() == 8 {
                    self.t_uint64
                } else {
                    self.t_uint32
                }
            }
            FfiTypeTag::F32 => self.t_float,
            FfiTypeTag::F64 => self.t_double,
            FfiTypeTag::Ptr | FfiTypeTag::CString | FfiTypeTag::Function => self.t_pointer,
        }
    }
}

struct BoundCallSpec {
    fn_ptr: *const c_void,
    arg_tags: Vec<FfiTypeTag>,
    ret_tag: FfiTypeTag,
    variadic: bool,
    lib_keepalive: Option<Rc<RefCell<Option<Library>>>>,
}

enum CallSlot {
    I8(i8),
    U8(u8),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F32(f32),
    F64(f64),
    Ptr(*mut c_void),
}

impl CallSlot {
    fn as_ptr(&mut self) -> *mut c_void {
        match self {
            Self::I8(v) => v as *mut i8 as *mut c_void,
            Self::U8(v) => v as *mut u8 as *mut c_void,
            Self::I16(v) => v as *mut i16 as *mut c_void,
            Self::U16(v) => v as *mut u16 as *mut c_void,
            Self::I32(v) => v as *mut i32 as *mut c_void,
            Self::U32(v) => v as *mut u32 as *mut c_void,
            Self::I64(v) => v as *mut i64 as *mut c_void,
            Self::U64(v) => v as *mut u64 as *mut c_void,
            Self::F32(v) => v as *mut f32 as *mut c_void,
            Self::F64(v) => v as *mut f64 as *mut c_void,
            Self::Ptr(v) => v as *mut *mut c_void as *mut c_void,
        }
    }
}

fn invoke_bound(
    vm: &JsVm,
    spec: &BoundCallSpec,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    if let Some(ref lib_cell) = spec.lib_keepalive {
        if lib_cell.borrow().is_none() {
            return vm.throw_error("Cannot invoke FFI symbol after library was closed");
        }
    }
    let libffi = load_libffi().map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;

    let n_fixed = spec.arg_tags.len();
    if !spec.variadic && args.len() < n_fixed {
        return vm.throw_type_error(&format!(
            "FFI call expected at least {n_fixed} argument(s), got {}",
            args.len()
        ));
    }

    let total_args = if spec.variadic {
        args.len().max(n_fixed)
    } else {
        n_fixed
    };

    let mut effective_tags = Vec::with_capacity(total_args);
    effective_tags.extend_from_slice(&spec.arg_tags);
    if total_args > n_fixed {
        for &v in &args[n_fixed..total_args] {
            effective_tags.push(infer_variadic_tag(v));
        }
    }

    let mut cstrings: Vec<CString> = Vec::new();
    let mut temp_bufs: Vec<(usize, JsRoot, Vec<u8>)> = Vec::new();
    let mut slots: Vec<CallSlot> = Vec::with_capacity(total_args);

    for (idx, &tag) in effective_tags.iter().enumerate() {
        let val = args.get(idx).copied().unwrap_or_else(JsValue::undefined);
        match tag {
            FfiTypeTag::Void => slots.push(CallSlot::U64(0)),
            FfiTypeTag::Bool => slots.push(CallSlot::U8(u8::from(val.to_bool()))),
            FfiTypeTag::I8 => slots.push(CallSlot::I8(js_to_i64(vm, val) as i8)),
            FfiTypeTag::U8 => slots.push(CallSlot::U8(js_to_u64(vm, val) as u8)),
            FfiTypeTag::I16 => slots.push(CallSlot::I16(js_to_i64(vm, val) as i16)),
            FfiTypeTag::U16 => slots.push(CallSlot::U16(js_to_u64(vm, val) as u16)),
            FfiTypeTag::I32 => slots.push(CallSlot::I32(js_to_i64(vm, val) as i32)),
            FfiTypeTag::U32 => slots.push(CallSlot::U32(js_to_u64(vm, val) as u32)),
            FfiTypeTag::I64 => slots.push(CallSlot::I64(js_to_i64(vm, val))),
            FfiTypeTag::U64 => slots.push(CallSlot::U64(js_to_u64(vm, val))),
            FfiTypeTag::ISize => slots.push(CallSlot::I64(js_to_i64(vm, val))),
            FfiTypeTag::USize => slots.push(CallSlot::U64(js_to_u64(vm, val))),
            FfiTypeTag::F32 => {
                slots.push(CallSlot::F32(val.as_f64().unwrap_or(0.0) as f32));
            }
            FfiTypeTag::F64 => {
                slots.push(CallSlot::F64(val.as_f64().unwrap_or(0.0)));
            }
            FfiTypeTag::CString => {
                if val.is_nullish() {
                    slots.push(CallSlot::Ptr(std::ptr::null_mut()));
                } else if val.is_number() || val.kind() == ValueKind::BigInt {
                    slots.push(CallSlot::Ptr(js_to_usize(vm, val) as *mut c_void));
                } else {
                    let s = vm.to_utf8(val)?;
                    let cstr = CString::new(s)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e.to_string(), None))?;
                    let p = cstr.as_ptr() as *mut c_void;
                    cstrings.push(cstr);
                    slots.push(CallSlot::Ptr(p));
                }
            }
            FfiTypeTag::Ptr | FfiTypeTag::Function => {
                if val.is_nullish() {
                    slots.push(CallSlot::Ptr(std::ptr::null_mut()));
                } else if matches!(val.kind(), ValueKind::TypedArray | ValueKind::ArrayBuffer) {
                    let mut buf = vm.extract_bytes(val).unwrap_or_default();
                    let p = if buf.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        buf.as_mut_ptr() as *mut c_void
                    };
                    temp_bufs.push((idx, val.root(), buf));
                    slots.push(CallSlot::Ptr(p));
                } else if val.is_object_like() && vm.get(val, "ptr").is_ok_and(|p| p.is_number() || p.kind() == ValueKind::BigInt) {
                    let p_val = vm.get(val, "ptr")?;
                    slots.push(CallSlot::Ptr(js_to_usize(vm, p_val) as *mut c_void));
                } else if val.is_string() {
                    let s = vm.to_utf8(val)?;
                    let cstr = CString::new(s)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e.to_string(), None))?;
                    let p = cstr.as_ptr() as *mut c_void;
                    cstrings.push(cstr);
                    slots.push(CallSlot::Ptr(p));
                } else {
                    slots.push(CallSlot::Ptr(js_to_usize(vm, val) as *mut c_void));
                }
            }
        }
    }

    let mut ffi_arg_types: Vec<*mut c_void> = effective_tags
        .iter()
        .map(|&t| libffi.ffi_type_ptr(t))
        .collect();
    let mut arg_ptrs: Vec<*mut c_void> = slots.iter_mut().map(CallSlot::as_ptr).collect();

    let mut cif = FfiCif::default();
    let status = unsafe {
        if spec.variadic {
            (libffi.prep_cif_var)(
                &mut cif,
                FFI_DEFAULT_ABI,
                n_fixed as u32,
                total_args as u32,
                libffi.ffi_type_ptr(spec.ret_tag),
                if total_args == 0 {
                    std::ptr::null_mut()
                } else {
                    ffi_arg_types.as_mut_ptr()
                },
            )
        } else {
            (libffi.prep_cif)(
                &mut cif,
                FFI_DEFAULT_ABI,
                total_args as u32,
                libffi.ffi_type_ptr(spec.ret_tag),
                if total_args == 0 {
                    std::ptr::null_mut()
                } else {
                    ffi_arg_types.as_mut_ptr()
                },
            )
        }
    };
    if status != 0 {
        return vm.throw_error(&format!("ffi_prep_cif failed with status {status}"));
    }

    // 8-byte aligned return buffer matches libffi `ffi_arg` convention on 64-bit targets.
    let mut ret_slot: [u64; 2] = [0; 2];
    unsafe {
        (libffi.call)(
            &mut cif,
            spec.fn_ptr,
            ret_slot.as_mut_ptr() as *mut c_void,
            if arg_ptrs.is_empty() {
                std::ptr::null_mut()
            } else {
                arg_ptrs.as_mut_ptr()
            },
        );
    }

    // Keep buffers/strings alive until after ffi_call; sync modified buffers back into JS views.
    drop(cstrings);
    for (_, root, buf) in temp_bufs {
        if !buf.is_empty() {
            let _ = vm.write_bytes(root.value(), 0, &buf);
        }
    }

    let ret_ptr = ret_slot.as_ptr() as *const c_void;
    unsafe { read_ret_val(vm, spec.ret_tag, ret_ptr) }
}

unsafe fn read_ret_val(vm: &JsVm, tag: FfiTypeTag, ret_ptr: *const c_void) -> Result<JsValue, JsValue> {
    match tag {
        FfiTypeTag::Void => Ok(vm.undefined()),
        FfiTypeTag::Bool => Ok(vm.bool(unsafe { *(ret_ptr as *const u64) } != 0)),
        FfiTypeTag::I8 => Ok(vm.int32(unsafe { *(ret_ptr as *const i64) } as i8 as i32)),
        FfiTypeTag::U8 => Ok(vm.int32(unsafe { *(ret_ptr as *const u64) } as u8 as i32)),
        FfiTypeTag::I16 => Ok(vm.int32(unsafe { *(ret_ptr as *const i64) } as i16 as i32)),
        FfiTypeTag::U16 => Ok(vm.int32(unsafe { *(ret_ptr as *const u64) } as u16 as i32)),
        FfiTypeTag::I32 => Ok(vm.int32(unsafe { *(ret_ptr as *const i64) } as i32)),
        FfiTypeTag::U32 => Ok(vm.number((unsafe { *(ret_ptr as *const u64) } as u32) as f64)),
        FfiTypeTag::I64 | FfiTypeTag::ISize => Ok(vm.bigint_i64(unsafe { *(ret_ptr as *const i64) })),
        FfiTypeTag::U64 | FfiTypeTag::USize => Ok(vm.bigint_u64(unsafe { *(ret_ptr as *const u64) })),
        FfiTypeTag::F32 => Ok(vm.number(unsafe { *(ret_ptr as *const f32) } as f64)),
        FfiTypeTag::F64 => Ok(vm.number(unsafe { *(ret_ptr as *const f64) })),
        FfiTypeTag::Ptr | FfiTypeTag::Function => {
            let p = unsafe { *(ret_ptr as *const usize) };
            Ok(vm.number(p as f64))
        }
        FfiTypeTag::CString => {
            let p = unsafe { *(ret_ptr as *const *const libc::c_char) };
            if p.is_null() {
                Ok(vm.null())
            } else {
                let s = unsafe { CStr::from_ptr(p) }.to_string_lossy();
                Ok(vm.string(&s))
            }
        }
    }
}

fn infer_variadic_tag(val: JsValue) -> FfiTypeTag {
    match val.kind() {
        ValueKind::Undefined | ValueKind::Null => FfiTypeTag::Ptr,
        ValueKind::Boolean | ValueKind::Int32 => FfiTypeTag::I32,
        ValueKind::Double => FfiTypeTag::F64,
        ValueKind::BigInt => FfiTypeTag::I64,
        ValueKind::String => FfiTypeTag::CString,
        _ => FfiTypeTag::Ptr,
    }
}

fn js_to_i64(vm: &JsVm, val: JsValue) -> i64 {
    if let Some(i) = val.as_i32() {
        return i as i64;
    }
    if let Some(n) = val.as_f64() {
        return n as i64;
    }
    if val.is_bool() {
        return i64::from(val.to_bool());
    }
    if val.kind() == ValueKind::BigInt {
        if let Ok(s) = vm.to_utf8(val) {
            return s.trim_end_matches('n').parse::<i64>().unwrap_or(0);
        }
    }
    0
}

fn js_to_u64(vm: &JsVm, val: JsValue) -> u64 {
    if let Some(i) = val.as_i32() {
        return i as u64;
    }
    if let Some(n) = val.as_f64() {
        return n as u64;
    }
    if val.is_bool() {
        return u64::from(val.to_bool());
    }
    if val.kind() == ValueKind::BigInt {
        if let Ok(s) = vm.to_utf8(val) {
            return s.trim_end_matches('n').parse::<u64>().unwrap_or(0);
        }
    }
    0
}

fn js_to_usize(vm: &JsVm, val: JsValue) -> usize {
    if val.is_nullish() {
        return 0;
    }
    if let Some(n) = val.as_f64() {
        if n.is_finite() && n >= 0.0 {
            return n as usize;
        }
    }
    if val.kind() == ValueKind::BigInt {
        if let Ok(s) = vm.to_utf8(val) {
            return s.trim_end_matches('n').parse::<usize>().unwrap_or(0);
        }
    }
    0
}

struct ClosureState {
    vm: JsVm,
    cb_root: JsRoot,
    arg_tags: Vec<FfiTypeTag>,
    ret_tag: FfiTypeTag,
}

struct OwnedClosure {
    closure_mem: *mut c_void,
    _cif: Box<FfiCif>,
    _arg_types: Vec<*mut c_void>,
    state_ptr: *mut ClosureState,
}

impl Drop for OwnedClosure {
    fn drop(&mut self) {
        if !self.closure_mem.is_null() {
            if let Ok(libffi) = load_libffi() {
                unsafe { (libffi.closure_free)(self.closure_mem) };
            }
            self.closure_mem = std::ptr::null_mut();
        }
        if !self.state_ptr.is_null() {
            unsafe { drop(Box::from_raw(self.state_ptr)) };
            self.state_ptr = std::ptr::null_mut();
        }
    }
}

unsafe extern "C" fn closure_trampoline(
    _cif: *mut FfiCif,
    ret: *mut c_void,
    args: *mut *mut c_void,
    user_data: *mut c_void,
) {
    if user_data.is_null() {
        return;
    }
    let state = unsafe { &*(user_data as *const ClosureState) };
    let vm = &state.vm;
    let mut js_args = Vec::with_capacity(state.arg_tags.len());

    for (i, &tag) in state.arg_tags.iter().enumerate() {
        let p = unsafe { *args.add(i) };
        let v = match tag {
            FfiTypeTag::Void => vm.undefined(),
            FfiTypeTag::Bool => vm.bool(unsafe { *(p as *const u8) } != 0),
            FfiTypeTag::I8 => vm.int32(unsafe { *(p as *const i8) } as i32),
            FfiTypeTag::U8 => vm.int32(unsafe { *(p as *const u8) } as i32),
            FfiTypeTag::I16 => vm.int32(unsafe { *(p as *const i16) } as i32),
            FfiTypeTag::U16 => vm.int32(unsafe { *(p as *const u16) } as i32),
            FfiTypeTag::I32 => vm.int32(unsafe { *(p as *const i32) }),
            FfiTypeTag::U32 => vm.number(unsafe { *(p as *const u32) } as f64),
            FfiTypeTag::I64 | FfiTypeTag::ISize => vm.bigint_i64(unsafe { *(p as *const i64) }),
            FfiTypeTag::U64 | FfiTypeTag::USize => vm.bigint_u64(unsafe { *(p as *const u64) }),
            FfiTypeTag::F32 => vm.number(unsafe { *(p as *const f32) } as f64),
            FfiTypeTag::F64 => vm.number(unsafe { *(p as *const f64) }),
            FfiTypeTag::Ptr | FfiTypeTag::Function => {
                vm.number(unsafe { *(p as *const usize) } as f64)
            }
            FfiTypeTag::CString => {
                let cptr = unsafe { *(p as *const *const libc::c_char) };
                if cptr.is_null() {
                    vm.null()
                } else {
                    vm.string(&unsafe { CStr::from_ptr(cptr) }.to_string_lossy())
                }
            }
        };
        js_args.push(v);
    }

    let out = vm.call(state.cb_root.value(), vm.undefined(), &js_args).unwrap_or_else(|_| vm.undefined());
    if ret.is_null() {
        return;
    }
    unsafe {
        match state.ret_tag {
            FfiTypeTag::Void => {}
            FfiTypeTag::Bool => *(ret as *mut u64) = u64::from(out.to_bool()),
            FfiTypeTag::I8 | FfiTypeTag::I16 | FfiTypeTag::I32 => {
                *(ret as *mut i64) = js_to_i64(vm, out);
            }
            FfiTypeTag::U8 | FfiTypeTag::U16 | FfiTypeTag::U32 => {
                *(ret as *mut u64) = js_to_u64(vm, out);
            }
            FfiTypeTag::I64 | FfiTypeTag::ISize => *(ret as *mut i64) = js_to_i64(vm, out),
            FfiTypeTag::U64 | FfiTypeTag::USize => *(ret as *mut u64) = js_to_u64(vm, out),
            FfiTypeTag::F32 => *(ret as *mut f32) = out.as_f64().unwrap_or(0.0) as f32,
            FfiTypeTag::F64 => *(ret as *mut f64) = out.as_f64().unwrap_or(0.0),
            FfiTypeTag::Ptr | FfiTypeTag::CString | FfiTypeTag::Function => {
                *(ret as *mut usize) = js_to_usize(vm, out);
            }
        }
    }
}

fn parse_sig(vm: &JsVm, sig_val: JsValue) -> Result<(Vec<FfiTypeTag>, FfiTypeTag, bool), JsValue> {
    if !sig_val.is_object_like() {
        return Err(vm.create_error(ErrorKind::TypeError, "FFI symbol definition must be an object", None));
    }
    let mut arg_tags = Vec::new();
    if let Ok(args_arr) = vm.get(sig_val, "args") {
        if args_arr.kind() == ValueKind::Array {
            let len = vm.array_len(args_arr).unwrap_or(0);
            for i in 0..len {
                let item = vm.get_index(args_arr, i as u32)?;
                arg_tags.push(FfiTypeTag::from_js(vm, item)?);
            }
        }
    }
    let ret_tag = match vm.get(sig_val, "returns") {
        Ok(v) if !v.is_undefined() => FfiTypeTag::from_js(vm, v)?,
        _ => FfiTypeTag::Void,
    };
    let variadic = vm
        .get(sig_val, "variadic")
        .ok()
        .is_some_and(|v| v.to_bool());
    Ok((arg_tags, ret_tag, variadic))
}

fn open_dynamic_library(vm: &JsVm, path_opt: Option<&str>) -> Result<Library, JsValue> {
    match path_opt {
        None | Some("") => {
            #[cfg(unix)]
            {
                let lib: Library = libloading::os::unix::Library::this().into();
                Ok(lib)
            }
            #[cfg(windows)]
            {
                let lib: Library = libloading::os::windows::Library::this()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &format!("ffi.dlopen failed: {e}"), None))?
                    .into();
                Ok(lib)
            }
        }
        Some(path) => {
            if let Ok(lib) = unsafe { Library::new(path) } {
                return Ok(lib);
            }
            if path == "libc" || path == "libc.so" {
                for cand in ["libc.so.6", "/lib/aarch64-linux-gnu/libc.so.6", "/lib/x86_64-linux-gnu/libc.so.6"] {
                    if let Ok(lib) = unsafe { Library::new(cand) } {
                        return Ok(lib);
                    }
                }
            }
            if path == "libm" || path == "libm.so" {
                for cand in ["libm.so.6", "/lib/aarch64-linux-gnu/libm.so.6", "/lib/x86_64-linux-gnu/libm.so.6"] {
                    if let Ok(lib) = unsafe { Library::new(cand) } {
                        return Ok(lib);
                    }
                }
            }
            if let Err(e) = unsafe { Library::new(path) } {
                return Err(vm.create_error(ErrorKind::Error, &format!("dlopen('{path}') failed: {e}"), None));
            }
            unreachable!()
        }
    }
}

pub fn register_eno_ffi(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let suffix = if cfg!(target_os = "macos") {
        "dylib"
    } else if cfg!(windows) {
        "dll"
    } else {
        "so.6"
    };
    vm.set_str(obj, "suffix", suffix)?;

    let ffi_type = vm.create_object();
    for (name, val) in [
        ("void", "void"),
        ("bool", "bool"),
        ("char", "i8"),
        ("i8", "i8"),
        ("u8", "u8"),
        ("i16", "i16"),
        ("u16", "u16"),
        ("i32", "i32"),
        ("int", "i32"),
        ("u32", "u32"),
        ("i64", "i64"),
        ("int64_t", "i64"),
        ("u64", "u64"),
        ("uint64_t", "u64"),
        ("f32", "f32"),
        ("float", "f32"),
        ("f64", "f64"),
        ("double", "f64"),
        ("ptr", "ptr"),
        ("pointer", "ptr"),
        ("cstring", "cstring"),
        ("function", "function"),
        ("isize", "isize"),
        ("usize", "usize"),
    ] {
        vm.set_str(ffi_type, name, val)?;
    }
    vm.set(obj, "FFIType", ffi_type)?;

    let active_closures: Rc<RefCell<HashMap<usize, Rc<RefCell<Option<OwnedClosure>>>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let ac_destroy = active_closures.clone();
    vm.on_destroy(Box::new(move || {
        let mut map = ac_destroy.borrow_mut();
        for (_, cell) in map.drain() {
            cell.borrow_mut().take();
        }
    }));

    // dlopen(path, symbols)
    vm.set_method(obj, "dlopen", 2, |vm, _, args| {
        let path_opt = match args.first().copied() {
            None => None,
            Some(v) if v.is_nullish() => None,
            Some(v) => Some(vm.to_utf8(v)?),
        };
        let symbols_def = args.get(1).copied().ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "dlopen requires symbols map", None)
        })?;
        if !symbols_def.is_object_like() {
            return vm.throw_type_error("dlopen symbols argument must be an object");
        }

        let lib = open_dynamic_library(vm, path_opt.as_deref())?;
        let sym_names = vm.keys(symbols_def)?;
        let lib_cell = Rc::new(RefCell::new(Some(lib)));
        let bound_symbols = vm.create_object();

        for name in sym_names {
            let def = vm.get(symbols_def, &name)?;
            let (arg_tags, ret_tag, variadic) = parse_sig(vm, def)?;
            let c_name = CString::new(name.as_str())
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e.to_string(), None))?;
            let fn_ptr = {
                let borrow = lib_cell.borrow();
                let lib_ref = borrow.as_ref().unwrap();
                let sym = unsafe { lib_ref.get::<unsafe extern "C" fn()>(c_name.as_bytes_with_nul()) }
                    .map_err(|e| {
                        vm.create_error(
                            ErrorKind::Error,
                            &format!("Failed to lookup symbol '{name}': {e}"),
                            None,
                        )
                    })?;
                unsafe { sym.into_raw() }.as_raw_ptr() as *const c_void
            };

            let spec = Rc::new(BoundCallSpec {
                fn_ptr,
                arg_tags,
                ret_tag,
                variadic,
                lib_keepalive: Some(lib_cell.clone()),
            });
            let fn_val = vm.create_function(&name, spec.arg_tags.len() as i32, move |vm, _, call_args| {
                invoke_bound(vm, &spec, call_args)
            })?;
            vm.set(fn_val, "ptr", vm.number(fn_ptr as usize as f64))?;
            vm.set(bound_symbols, &name, fn_val)?;
        }

        let ret_obj = vm.create_object();
        vm.set(ret_obj, "symbols", bound_symbols)?;
        let close_lib = lib_cell;
        vm.set_method(ret_obj, "close", 0, move |vm, _, _| {
            close_lib.borrow_mut().take();
            Ok(vm.undefined())
        })?;
        Ok(ret_obj)
    })?;

    // linkSymbols(symbolsWithPtr)
    vm.set_method(obj, "linkSymbols", 1, |vm, _, args| {
        let defs = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !defs.is_object_like() {
            return vm.throw_type_error("linkSymbols requires definitions object");
        }
        let out = vm.create_object();
        for name in vm.keys(defs)? {
            let def = vm.get(defs, &name)?;
            let ptr_val = vm.get(def, "ptr")?;
            let fn_ptr = js_to_usize(vm, ptr_val) as *const c_void;
            if fn_ptr.is_null() {
                return vm.throw_type_error(&format!("linkSymbols('{name}'): null ptr"));
            }
            let (arg_tags, ret_tag, variadic) = parse_sig(vm, def)?;
            let spec = Rc::new(BoundCallSpec {
                fn_ptr,
                arg_tags,
                ret_tag,
                variadic,
                lib_keepalive: None,
            });
            let f = vm.create_function(&name, spec.arg_tags.len() as i32, move |vm, _, call_args| {
                invoke_bound(vm, &spec, call_args)
            })?;
            vm.set(out, &name, f)?;
        }
        Ok(out)
    })?;

    // JSCallback(fn, { args, returns })
    let ac_cb = active_closures;
    let js_cb_ctor = vm.create_constructor("JSCallback", 2, move |vm, this, args| {
        let cb_fn = args.first().copied().unwrap_or_else(JsValue::undefined);
        if !cb_fn.is_function() {
            return vm.throw_type_error("JSCallback requires a function");
        }
        let sig = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let (arg_tags, ret_tag, _) = parse_sig(vm, sig)?;
        let libffi = load_libffi().map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;

        let mut ffi_arg_types: Vec<*mut c_void> =
            arg_tags.iter().map(|&t| libffi.ffi_type_ptr(t)).collect();
        let mut cif = Box::new(FfiCif::default());
        let status = unsafe {
            (libffi.prep_cif)(
                &mut *cif,
                FFI_DEFAULT_ABI,
                arg_tags.len() as u32,
                libffi.ffi_type_ptr(ret_tag),
                if ffi_arg_types.is_empty() {
                    std::ptr::null_mut()
                } else {
                    ffi_arg_types.as_mut_ptr()
                },
            )
        };
        if status != 0 {
            return vm.throw_error(&format!("ffi_prep_cif for JSCallback failed: {status}"));
        }

        let mut code_ptr: *mut c_void = std::ptr::null_mut();
        let closure_mem = unsafe { (libffi.closure_alloc)(128, &mut code_ptr) };
        if closure_mem.is_null() || code_ptr.is_null() {
            return vm.throw_error("ffi_closure_alloc failed");
        }

        let state_ptr = Box::into_raw(Box::new(ClosureState {
            vm: vm.clone(),
            cb_root: cb_fn.root(),
            arg_tags,
            ret_tag,
        }));
        let prep_status = unsafe {
            (libffi.prep_closure_loc)(
                closure_mem,
                &mut *cif,
                closure_trampoline,
                state_ptr as *mut c_void,
                code_ptr,
            )
        };
        if prep_status != 0 {
            unsafe {
                (libffi.closure_free)(closure_mem);
                drop(Box::from_raw(state_ptr));
            }
            return vm.throw_error(&format!("ffi_prep_closure_loc failed: {prep_status}"));
        }

        let key = code_ptr as usize;
        let owned = Rc::new(RefCell::new(Some(OwnedClosure {
            closure_mem,
            _cif: cif,
            _arg_types: ffi_arg_types,
            state_ptr,
        })));
        ac_cb.borrow_mut().insert(key, owned.clone());

        let target = if this.is_object_like() { this } else { vm.create_object() };
        vm.set(target, "ptr", vm.number(key as f64))?;
        vm.set(target, "address", vm.bigint_u64(key as u64))?;

        let map_close = ac_cb.clone();
        let owned_close = owned;
        vm.set_method(target, "close", 0, move |vm, _, _| {
            owned_close.borrow_mut().take();
            map_close.borrow_mut().remove(&key);
            Ok(vm.undefined())
        })?;

        Ok(target)
    })?;
    vm.set(obj, "JSCallback", js_cb_ctor)?;

    // CString(ptrOrString, byteOffset?, byteLength?)
    let cstr_ctor = vm.create_constructor("CString", 1, |vm, this, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let offset = args.get(1).map_or(0, |&v| js_to_usize(vm, v));
        let explicit_len = args
            .get(2)
            .filter(|v| !v.is_undefined())
            .map(|&v| js_to_usize(vm, v));
        let target = if this.is_object_like() { this } else { vm.create_object() };

        if first.is_string() {
            let s = vm.to_utf8(first)?;
            let bytes = s.as_bytes();
            let raw = unsafe { libc::malloc(bytes.len() + 1) as *mut u8 };
            if raw.is_null() {
                return vm.throw_error("Out of memory allocating CString");
            }
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), raw, bytes.len());
                *raw.add(bytes.len()) = 0;
            }
            let addr = raw as usize;
            vm.set(target, "ptr", vm.number(addr as f64))?;
            vm.set(target, "byteLength", vm.number(bytes.len() as f64))?;
            let owned_ptr = Rc::new(RefCell::new(Some(raw)));
            let op_free = owned_ptr.clone();
            vm.set_method(target, "free", 0, move |vm, _, _| {
                if let Some(p) = op_free.borrow_mut().take() {
                    unsafe { libc::free(p as *mut c_void) };
                }
                Ok(vm.undefined())
            })?;
            let s_val = vm.string(&s);
            let s_root = s_val.root();
            vm.set_method(target, "toString", 0, move |_, _, _| Ok(s_root.value()))?;
            return Ok(target);
        }

        let addr = js_to_usize(vm, first).wrapping_add(offset);
        if addr == 0 {
            vm.set(target, "ptr", vm.number(0.0))?;
            vm.set(target, "byteLength", vm.number(0.0))?;
            let emp = vm.string("").root();
            vm.set_method(target, "toString", 0, move |_, _, _| Ok(emp.value()))?;
            return Ok(target);
        }
        let s = unsafe {
            if let Some(n) = explicit_len {
                let slice = std::slice::from_raw_parts(addr as *const u8, n);
                String::from_utf8_lossy(slice).into_owned()
            } else {
                CStr::from_ptr(addr as *const libc::c_char)
                    .to_string_lossy()
                    .into_owned()
            }
        };
        vm.set(target, "ptr", vm.number(addr as f64))?;
        vm.set(target, "byteLength", vm.number(s.len() as f64))?;
        let sr = vm.string(&s).root();
        vm.set_method(target, "toString", 0, move |_, _, _| Ok(sr.value()))?;
        Ok(target)
    })?;
    vm.set(obj, "CString", cstr_ctor)?;

    // ptr(TypedArray | ArrayBuffer | addr, byteOffset?)
    vm.set_method(obj, "ptr", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let offset = args.get(1).map_or(0, |&v| js_to_usize(vm, v));
        if matches!(val.kind(), ValueKind::TypedArray | ValueKind::ArrayBuffer) {
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            let slice = bytes.get(offset..).unwrap_or(&[]);
            let p = unsafe { libc::calloc(1, slice.len().max(1)) as *mut u8 };
            if p.is_null() {
                return vm.throw_error("Out of memory in ffi.ptr()");
            }
            if !slice.is_empty() {
                unsafe { std::ptr::copy_nonoverlapping(slice.as_ptr(), p, slice.len()) };
            }
            return Ok(vm.number((p as usize) as f64));
        }
        Ok(vm.number((js_to_usize(vm, val).wrapping_add(offset)) as f64))
    })?;

    vm.set_method(obj, "alloc", 1, |vm, _, args| {
        let size = args.first().map_or(1, |&v| js_to_usize(vm, v)).max(1);
        let p = unsafe { libc::calloc(1, size) };
        if p.is_null() {
            return vm.throw_error("ffi.alloc out of memory");
        }
        Ok(vm.number((p as usize) as f64))
    })?;

    vm.set_method(obj, "free", 1, |vm, _, args| {
        let addr = args.first().map_or(0, |&v| js_to_usize(vm, v));
        if addr != 0 {
            unsafe { libc::free(addr as *mut c_void) };
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "toArrayBuffer", 2, |vm, _, args| {
        let addr = args.first().map_or(0, |&v| js_to_usize(vm, v));
        let len = args.get(1).map_or(0, |&v| js_to_usize(vm, v));
        if addr == 0 || len == 0 {
            return vm.create_array_buffer(&[]);
        }
        let slice = unsafe { std::slice::from_raw_parts(addr as *const u8, len) };
        vm.create_array_buffer(slice)
    })?;

    vm.set_method(obj, "toBuffer", 2, |vm, _, args| {
        let addr = args.first().map_or(0, |&v| js_to_usize(vm, v));
        let len = args.get(1).map_or(0, |&v| js_to_usize(vm, v));
        let slice = if addr == 0 || len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(addr as *const u8, len) }
        };
        let arr = vm.create_uint8_array(slice)?;
        let g = vm.global();
        if let Ok(buf_ctor) = vm.get(g, "Buffer") {
            if let Ok(from_fn) = vm.get(buf_ctor, "from") {
                return vm.call(from_fn, buf_ctor, &[arr]);
            }
        }
        Ok(arr)
    })?;

    // read.{u8,i8,u16,i16,u32,i32,u64,i64,f32,f64,ptr,cstring}
    let read_obj = vm.create_object();
    install_read_methods(vm, read_obj)?;
    vm.set(obj, "read", read_obj)?;

    // write.{u8,i8,u16,i16,u32,i32,u64,i64,f32,f64,ptr,cstring,bytes}
    let write_obj = vm.create_object();
    install_write_methods(vm, write_obj)?;
    vm.set(obj, "write", write_obj)?;

    Ok(obj)
}

fn addr_with_offset(vm: &JsVm, args: &[JsValue]) -> Result<usize, JsValue> {
    let base = args.first().map_or(0, |&v| js_to_usize(vm, v));
    let off = args.get(1).map_or(0, |&v| js_to_usize(vm, v));
    let addr = base.wrapping_add(off);
    if addr == 0 {
        return Err(vm.create_error(ErrorKind::TypeError, "Cannot dereference NULL pointer", None));
    }
    Ok(addr)
}

fn install_read_methods(vm: &JsVm, obj: JsValue) -> Result<(), JsValue> {
    vm.set_method(obj, "u8", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.int32(unsafe { std::ptr::read_unaligned(p as *const u8) } as i32))
    })?;
    vm.set_method(obj, "i8", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.int32(unsafe { std::ptr::read_unaligned(p as *const i8) } as i32))
    })?;
    vm.set_method(obj, "u16", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.int32(unsafe { std::ptr::read_unaligned(p as *const u16) } as i32))
    })?;
    vm.set_method(obj, "i16", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.int32(unsafe { std::ptr::read_unaligned(p as *const i16) } as i32))
    })?;
    vm.set_method(obj, "u32", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.number(unsafe { std::ptr::read_unaligned(p as *const u32) } as f64))
    })?;
    vm.set_method(obj, "i32", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.int32(unsafe { std::ptr::read_unaligned(p as *const i32) }))
    })?;
    vm.set_method(obj, "u64", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.bigint_u64(unsafe { std::ptr::read_unaligned(p as *const u64) }))
    })?;
    vm.set_method(obj, "i64", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.bigint_i64(unsafe { std::ptr::read_unaligned(p as *const i64) }))
    })?;
    vm.set_method(obj, "f32", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.number(unsafe { std::ptr::read_unaligned(p as *const f32) } as f64))
    })?;
    vm.set_method(obj, "f64", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.number(unsafe { std::ptr::read_unaligned(p as *const f64) }))
    })?;
    vm.set_method(obj, "ptr", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        Ok(vm.number(unsafe { std::ptr::read_unaligned(p as *const usize) } as f64))
    })?;
    vm.set_method(obj, "cstring", 1, |vm, _, a| {
        let p = addr_with_offset(vm, a)?;
        let cstr = unsafe { CStr::from_ptr(p as *const libc::c_char) };
        Ok(vm.string(&cstr.to_string_lossy()))
    })?;
    Ok(())
}

fn install_write_methods(vm: &JsVm, obj: JsValue) -> Result<(), JsValue> {
    vm.set_method(obj, "u8", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_u64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as u8;
        unsafe { std::ptr::write_unaligned(p as *mut u8, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "i8", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_i64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as i8;
        unsafe { std::ptr::write_unaligned(p as *mut i8, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "u16", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_u64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as u16;
        unsafe { std::ptr::write_unaligned(p as *mut u16, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "i16", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_i64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as i16;
        unsafe { std::ptr::write_unaligned(p as *mut i16, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "u32", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_u64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as u32;
        unsafe { std::ptr::write_unaligned(p as *mut u32, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "i32", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_i64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined)) as i32;
        unsafe { std::ptr::write_unaligned(p as *mut i32, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "u64", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_u64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined));
        unsafe { std::ptr::write_unaligned(p as *mut u64, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "i64", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_i64(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined));
        unsafe { std::ptr::write_unaligned(p as *mut i64, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "f32", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        unsafe { std::ptr::write_unaligned(p as *mut f32, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "f64", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
        unsafe { std::ptr::write_unaligned(p as *mut f64, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "ptr", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let val = js_to_usize(vm, a.get(1).copied().unwrap_or_else(JsValue::undefined));
        unsafe { std::ptr::write_unaligned(p as *mut usize, val) };
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "bytes", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let src = a.get(1).copied().unwrap_or_else(JsValue::undefined);
        if let Some(bytes) = vm.extract_bytes(src) {
            if !bytes.is_empty() {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len()) };
            }
        }
        Ok(vm.undefined())
    })?;
    vm.set_method(obj, "cstring", 2, |vm, _, a| {
        let p = write_addr(vm, a)?;
        let s = vm.to_utf8(a.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let bytes = s.as_bytes();
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            *(p as *mut u8).add(bytes.len()) = 0;
        }
        Ok(vm.undefined())
    })?;
    Ok(())
}

fn write_addr(vm: &JsVm, args: &[JsValue]) -> Result<usize, JsValue> {
    let base = args.first().map_or(0, |&v| js_to_usize(vm, v));
    let off = args.get(2).map_or(0, |&v| js_to_usize(vm, v));
    let addr = base.wrapping_add(off);
    if addr == 0 {
        return Err(vm.create_error(ErrorKind::TypeError, "Cannot write to NULL pointer", None));
    }
    Ok(addr)
}
