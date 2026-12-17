use eno_js::{BufferKind, ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// ============================================================================
// Origin & Storage Directory Resolution
// ============================================================================

fn get_runtime_env(vm: Option<&JsVm>, key: &str) -> Option<String> {
    if let Some(vm_ref) = vm {
        if let Ok(proc_obj) = vm_ref.get(vm_ref.global(), "process") {
            if let Ok(env_obj) = vm_ref.get(proc_obj, "env") {
                if let Ok(val) = vm_ref.get(env_obj, key) {
                    if !val.is_undefined() && !val.is_null() {
                        if let Ok(s) = vm_ref.to_utf8(val) {
                            if !s.is_empty() {
                                return Some(s);
                            }
                        }
                    }
                }
            }
        }
    }
    std::env::var(key).ok().filter(|s| !s.is_empty())
}

fn dir_is_writable(path: &Path) -> bool {
    if std::fs::create_dir_all(path).is_err() {
        return false;
    }
    let probe = path.join(format!(".eno-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new().create(true).write(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Returns the per-origin root directory for persistent Web/KV storage.
pub(crate) fn resolve_storage_root(vm: Option<&JsVm>) -> PathBuf {
    if let Some(explicit) = get_runtime_env(vm, "ENO_STORAGE_DIR") {
        return PathBuf::from(explicit);
    }

    let origin_seed = get_runtime_env(vm, "ENO_ORIGIN").unwrap_or_else(|| {
        std::env::current_dir()
            .and_then(|p| p.canonicalize())
            .unwrap_or_else(|_| PathBuf::from("/"))
            .to_string_lossy()
            .into_owned()
    });

    let mut hasher = Sha256::new();
    hasher.update(origin_seed.as_bytes());
    let digest = hex::encode(hasher.finalize());
    let origin_rel = Path::new("origins").join(&digest[..16]);

    let candidates: Vec<PathBuf> = [
        get_runtime_env(vm, "ENO_DATA_DIR").map(PathBuf::from),
        get_runtime_env(vm, "XDG_DATA_HOME").map(|s| PathBuf::from(s).join("eno")),
        get_runtime_env(vm, "HOME").map(|s| PathBuf::from(s).join(".local/share/eno")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for base in candidates {
        let full = base.join(&origin_rel);
        if dir_is_writable(&full) {
            return full;
        }
    }
    std::env::temp_dir().join("eno-data").join(origin_rel)
}

pub(crate) fn resolve_storage_subdir(vm: Option<&JsVm>, env_override: &str, subdir: &str) -> PathBuf {
    if let Some(explicit) = get_runtime_env(vm, env_override) {
        return PathBuf::from(explicit);
    }
    resolve_storage_root(vm).join(subdir)
}

pub(crate) fn resolve_storage_file(vm: Option<&JsVm>, env_override: &str, default_name: &str) -> PathBuf {
    if let Some(explicit) = get_runtime_env(vm, env_override) {
        return PathBuf::from(explicit);
    }
    resolve_storage_root(vm).join(default_name)
}

pub(crate) fn dir_size_bytes(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    if path.is_file() {
        return std::fs::metadata(path).map_or(0, |m| m.len());
    }
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = std::fs::symlink_metadata(&p) {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            }
        }
    }
    total
}

pub(crate) fn available_quota_bytes(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        let probe = if path.exists() {
            path.to_path_buf()
        } else {
            path.parent()
                .filter(|p| p.exists())
                .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
        };
        if let Ok(c_path) = std::ffi::CString::new(probe.to_string_lossy().as_bytes()) {
            let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
                let avail = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
                return avail.clamp(64 * 1024 * 1024, 10 * 1024 * 1024 * 1024);
            }
        }
    }
    1024 * 1024 * 1024
}

// ============================================================================
// DOMException Helpers
// ============================================================================

pub(crate) fn make_dom_exception(vm: &JsVm, name: &str, message: &str) -> JsValue {
    if let Ok(ctor) = vm.get(vm.global(), "DOMException") {
        if ctor.is_function() {
            if let Ok(err) = vm.construct(ctor, &[vm.string(message), vm.string(name)]) {
                return err;
            }
        }
    }
    vm.create_error(ErrorKind::Error, message, Some(name))
}

pub(crate) fn throw_dom_exception<T>(vm: &JsVm, name: &str, message: &str) -> Result<T, JsValue> {
    Err(make_dom_exception(vm, name, message))
}

// ============================================================================
// Binary Reader/Writer Primitives
// ============================================================================

fn write_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn write_bytes(buf: &mut Vec<u8>, b: &[u8]) {
    buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
    buf.extend_from_slice(b);
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| "Unexpected end of serialized data".to_string())?;
        self.pos += 1;
        Ok(b)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let slice = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "Unexpected end of serialized u32".to_string())?;
        self.pos += 4;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let slice = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "Unexpected end of serialized i32".to_string())?;
        self.pos += 4;
        Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        let slice = self
            .data
            .get(self.pos..self.pos + 8)
            .ok_or_else(|| "Unexpected end of serialized u64".to_string())?;
        self.pos += 8;
        Ok(u64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]))
    }

    fn read_f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "Serialized length overflow".to_string())?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| "Unexpected end of serialized bytes".to_string())?;
        self.pos = end;
        Ok(slice)
    }

    fn read_str(&mut self) -> Result<String, String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_slice(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|e| format!("Invalid UTF-8 in serialized data: {e}"))
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>, String> {
        let len = self.read_u32()? as usize;
        Ok(self.read_slice(len)?.to_vec())
    }
}

// ============================================================================
// Structured Serialization (used by structuredClone, IndexedDB, and KV)
// ============================================================================

const TAG_UNDEFINED: u8 = 0;
const TAG_NULL: u8 = 1;
const TAG_FALSE: u8 = 2;
const TAG_TRUE: u8 = 3;
const TAG_I32: u8 = 4;
const TAG_F64: u8 = 5;
const TAG_BIGINT: u8 = 6;
const TAG_STRING: u8 = 7;
const TAG_DATE: u8 = 8;
const TAG_REGEXP: u8 = 9;
const TAG_ARRAY_BUFFER: u8 = 10;
const TAG_DATA_VIEW: u8 = 11;
const TAG_TYPED_ARRAY: u8 = 12;
const TAG_BLOB: u8 = 13;
const TAG_FILE: u8 = 14;
const TAG_ERROR: u8 = 15;
const TAG_DOM_EXCEPTION: u8 = 16;
const TAG_ARRAY: u8 = 17;
const TAG_OBJECT: u8 = 18;
const TAG_MAP: u8 = 19;
const TAG_SET: u8 = 20;
const TAG_BACKREF: u8 = 21;

struct CloneCtors {
    regexp: Option<JsValue>,
    map: Option<JsValue>,
    set: Option<JsValue>,
    blob: Option<JsValue>,
    file: Option<JsValue>,
    dom_exception: Option<JsValue>,
    buffer: Option<JsValue>,
    array_from: Option<JsValue>,
    map_entries_fn: Option<JsValue>,
    set_values_fn: Option<JsValue>,
}

impl CloneCtors {
    fn from_vm(vm: &JsVm) -> Self {
        let g = vm.global();
        let get_ctor = |name: &str| vm.get(g, name).ok().filter(|v| v.is_function());
        let map = get_ctor("Map");
        let set = get_ctor("Set");
        let map_entries_fn = map
            .and_then(|c| vm.get(c, "prototype").ok())
            .and_then(|p| vm.get(p, "entries").ok())
            .filter(|v| v.is_function());
        let set_values_fn = set
            .and_then(|c| vm.get(c, "prototype").ok())
            .and_then(|p| vm.get(p, "values").ok())
            .filter(|v| v.is_function());
        let array_from = get_ctor("Array")
            .and_then(|c| vm.get(c, "from").ok())
            .filter(|v| v.is_function());
        Self {
            regexp: get_ctor("RegExp"),
            map,
            set,
            blob: get_ctor("Blob"),
            file: get_ctor("File"),
            dom_exception: get_ctor("DOMException"),
            buffer: get_ctor("Buffer"),
            array_from,
            map_entries_fn,
            set_values_fn,
        }
    }

    fn is_inst(&self, vm: &JsVm, val: JsValue, ctor: Option<JsValue>) -> bool {
        ctor.is_some_and(|c| vm.instance_of(val, c).unwrap_or(false))
    }

    fn collect_iterable(&self, vm: &JsVm, iterable: JsValue) -> Result<JsValue, JsValue> {
        let Some(from_fn) = self.array_from else {
            return Ok(vm.create_array(&[]));
        };
        let arr_ctor = vm.get(vm.global(), "Array")?;
        vm.call(from_fn, arr_ctor, &[iterable])
    }
}

struct SerState {
    buf: Vec<u8>,
    seen: HashMap<u64, u32>,
    next_id: u32,
}

impl SerState {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(64),
            seen: HashMap::new(),
            next_id: 0,
        }
    }

    fn assign_obj(&mut self, val: JsValue) -> Option<u32> {
        let raw = val.raw_bits();
        if let Some(&id) = self.seen.get(&raw) {
            self.buf.push(TAG_BACKREF);
            self.buf.extend_from_slice(&id.to_le_bytes());
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.seen.insert(raw, id);
        Some(id)
    }
}

fn encode_value_rec(
    vm: &JsVm,
    ctors: &CloneCtors,
    st: &mut SerState,
    val: JsValue,
) -> Result<(), JsValue> {
    match val.kind() {
        ValueKind::Undefined => {
            st.buf.push(TAG_UNDEFINED);
            return Ok(());
        }
        ValueKind::Null => {
            st.buf.push(TAG_NULL);
            return Ok(());
        }
        ValueKind::Boolean => {
            st.buf.push(if val.to_bool() { TAG_TRUE } else { TAG_FALSE });
            return Ok(());
        }
        ValueKind::Int32 => {
            st.buf.push(TAG_I32);
            st.buf.extend_from_slice(&val.as_i32().unwrap_or(0).to_le_bytes());
            return Ok(());
        }
        ValueKind::Double => {
            st.buf.push(TAG_F64);
            st.buf.extend_from_slice(&val.as_f64().unwrap_or(0.0).to_bits().to_le_bytes());
            return Ok(());
        }
        ValueKind::BigInt => {
            let (is_neg, word_count) = vm.bigint_to_words(val, None).unwrap_or((false, 0));
            let mut words = vec![0u64; word_count];
            if word_count > 0 {
                let _ = vm.bigint_to_words(val, Some(&mut words));
            }
            st.buf.push(TAG_BIGINT);
            st.buf.push(u8::from(is_neg));
            st.buf.extend_from_slice(&(words.len() as u32).to_le_bytes());
            for w in words {
                st.buf.extend_from_slice(&w.to_le_bytes());
            }
            return Ok(());
        }
        ValueKind::String => {
            let s = vm.to_utf8(val)?;
            st.buf.push(TAG_STRING);
            write_str(&mut st.buf, &s);
            return Ok(());
        }
        ValueKind::Symbol | ValueKind::Function | ValueKind::Promise => {
            return throw_dom_exception(vm, "DataCloneError", "Value could not be cloned");
        }
        ValueKind::ArrayBuffer => {
            if vm.is_detached_arraybuffer(val) {
                return throw_dom_exception(vm, "DataCloneError", "ArrayBuffer is detached");
            }
            if st.assign_obj(val).is_none() {
                return Ok(());
            }
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            st.buf.push(TAG_ARRAY_BUFFER);
            write_bytes(&mut st.buf, &bytes);
            return Ok(());
        }
        ValueKind::TypedArray => {
            let info = vm.buffer_info(val);
            if vm.is_detached_arraybuffer(info.array_buffer) {
                return throw_dom_exception(
                    vm,
                    "DataCloneError",
                    "TypedArray's underlying ArrayBuffer is detached",
                );
            }
            if st.assign_obj(val).is_none() {
                return Ok(());
            }
            let bytes = vm.extract_bytes(val).unwrap_or_default();
            let is_buf = ctors.is_inst(vm, val, ctors.buffer);
            st.buf.push(TAG_TYPED_ARRAY);
            st.buf.push(info.typedarray_type.clamp(0, 127) as u8);
            st.buf.push(u8::from(is_buf));
            write_bytes(&mut st.buf, &bytes);
            return Ok(());
        }
        ValueKind::Error => {
            if st.assign_obj(val).is_none() {
                return Ok(());
            }
            let name = vm.get(val, "name").ok().and_then(|v| v.as_string()).unwrap_or_else(|| "Error".to_string());
            let msg = vm.get(val, "message").ok().and_then(|v| v.as_string()).unwrap_or_default();
            let is_dom = ctors.is_inst(vm, val, ctors.dom_exception);
            st.buf.push(if is_dom { TAG_DOM_EXCEPTION } else { TAG_ERROR });
            write_str(&mut st.buf, &name);
            write_str(&mut st.buf, &msg);
            return Ok(());
        }
        ValueKind::Array => {
            if st.assign_obj(val).is_none() {
                return Ok(());
            }
            let len = vm.array_len(val).unwrap_or(0);
            st.buf.push(TAG_ARRAY);
            st.buf.extend_from_slice(&(len as u32).to_le_bytes());
            for i in 0..len {
                let idx_key = i.to_string();
                let present = vm.has_own(val, &idx_key).unwrap_or(true);
                st.buf.push(u8::from(present));
                if present {
                    let elem = vm.get_index(val, i as u32)?;
                    encode_value_rec(vm, ctors, st, elem)?;
                }
            }
            return Ok(());
        }
        ValueKind::Object => {}
    }

    // Special Object classes
    if vm.is_dataview(val) {
        let info = vm.buffer_info(val);
        if vm.is_detached_arraybuffer(info.array_buffer) {
            return throw_dom_exception(vm, "DataCloneError", "DataView's ArrayBuffer is detached");
        }
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let bytes = vm.extract_bytes(val).unwrap_or_default();
        st.buf.push(TAG_DATA_VIEW);
        write_bytes(&mut st.buf, &bytes);
        return Ok(());
    }

    if vm.is_date(val) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let ms = vm.date_value(val).unwrap_or(f64::NAN);
        st.buf.push(TAG_DATE);
        st.buf.extend_from_slice(&ms.to_bits().to_le_bytes());
        return Ok(());
    }

    if ctors.is_inst(vm, val, ctors.regexp) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let src = vm.get(val, "source").ok().and_then(|v| v.as_string()).unwrap_or_default();
        let flags = vm.get(val, "flags").ok().and_then(|v| v.as_string()).unwrap_or_default();
        st.buf.push(TAG_REGEXP);
        write_str(&mut st.buf, &src);
        write_str(&mut st.buf, &flags);
        return Ok(());
    }

    if ctors.is_inst(vm, val, ctors.file) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let name = vm.get(val, "name").ok().and_then(|v| v.as_string()).unwrap_or_default();
        let mime = vm.get(val, "type").ok().and_then(|v| v.as_string()).unwrap_or_default();
        let last_mod = vm.get(val, "lastModified").ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
        let raw = vm.get(val, "_bytes").ok().and_then(|v| vm.extract_bytes(v)).unwrap_or_default();
        st.buf.push(TAG_FILE);
        write_str(&mut st.buf, &name);
        write_str(&mut st.buf, &mime);
        st.buf.extend_from_slice(&last_mod.to_bits().to_le_bytes());
        write_bytes(&mut st.buf, &raw);
        return Ok(());
    }

    if ctors.is_inst(vm, val, ctors.blob) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let mime = vm.get(val, "type").ok().and_then(|v| v.as_string()).unwrap_or_default();
        let raw = vm.get(val, "_bytes").ok().and_then(|v| vm.extract_bytes(v)).unwrap_or_default();
        st.buf.push(TAG_BLOB);
        write_str(&mut st.buf, &mime);
        write_bytes(&mut st.buf, &raw);
        return Ok(());
    }

    if ctors.is_inst(vm, val, ctors.map) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let iter = match ctors.map_entries_fn {
            Some(fn_val) => vm.call(fn_val, val, &[])?,
            None => return throw_dom_exception(vm, "DataCloneError", "Cannot clone Map"),
        };
        let pairs_arr = ctors.collect_iterable(vm, iter)?;
        let count = vm.array_len(pairs_arr).unwrap_or(0);
        st.buf.push(TAG_MAP);
        st.buf.extend_from_slice(&(count as u32).to_le_bytes());
        for i in 0..count {
            let pair = vm.get_index(pairs_arr, i as u32)?;
            let k = vm.get_index(pair, 0)?;
            let v = vm.get_index(pair, 1)?;
            encode_value_rec(vm, ctors, st, k)?;
            encode_value_rec(vm, ctors, st, v)?;
        }
        return Ok(());
    }

    if ctors.is_inst(vm, val, ctors.set) {
        if st.assign_obj(val).is_none() {
            return Ok(());
        }
        let iter = match ctors.set_values_fn {
            Some(fn_val) => vm.call(fn_val, val, &[])?,
            None => return throw_dom_exception(vm, "DataCloneError", "Cannot clone Set"),
        };
        let vals_arr = ctors.collect_iterable(vm, iter)?;
        let count = vm.array_len(vals_arr).unwrap_or(0);
        st.buf.push(TAG_SET);
        st.buf.extend_from_slice(&(count as u32).to_le_bytes());
        for i in 0..count {
            let item = vm.get_index(vals_arr, i as u32)?;
            encode_value_rec(vm, ctors, st, item)?;
        }
        return Ok(());
    }

    // Plain/generic JS Object
    if st.assign_obj(val).is_none() {
        return Ok(());
    }
    let keys = vm.keys(val)?;
    st.buf.push(TAG_OBJECT);
    st.buf.extend_from_slice(&(keys.len() as u32).to_le_bytes());
    for k in keys {
        write_str(&mut st.buf, &k);
        let prop = vm.get(val, &k)?;
        encode_value_rec(vm, ctors, st, prop)?;
    }
    Ok(())
}

pub(crate) fn encode_js_value(vm: &JsVm, val: JsValue) -> Result<Vec<u8>, JsValue> {
    let ctors = CloneCtors::from_vm(vm);
    let mut st = SerState::new();
    encode_value_rec(vm, &ctors, &mut st, val)?;
    Ok(st.buf)
}

fn typed_array_elem_size(ta_kind: i32) -> usize {
    match ta_kind {
        0 | 1 | 2 => 1,
        3 | 4 => 2,
        5 | 6 | 7 => 4,
        8 | 9 | 10 => 8,
        _ => 1,
    }
}

fn error_kind_from_name(name: &str) -> ErrorKind {
    match name {
        "TypeError" => ErrorKind::TypeError,
        "RangeError" => ErrorKind::RangeError,
        "SyntaxError" => ErrorKind::SyntaxError,
        "ReferenceError" => ErrorKind::ReferenceError,
        _ => ErrorKind::Error,
    }
}

fn decode_value_rec(
    vm: &JsVm,
    ctors: &CloneCtors,
    cur: &mut Cursor<'_>,
    refs: &mut Vec<JsRoot>,
) -> Result<JsValue, JsValue> {
    let tag = cur
        .read_u8()
        .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
    match tag {
        TAG_UNDEFINED => Ok(vm.undefined()),
        TAG_NULL => Ok(vm.null()),
        TAG_FALSE => Ok(vm.bool(false)),
        TAG_TRUE => Ok(vm.bool(true)),
        TAG_I32 => {
            let v = cur
                .read_i32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            Ok(vm.int32(v))
        }
        TAG_F64 => {
            let f = cur
                .read_f64()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            Ok(vm.number(f))
        }
        TAG_BIGINT => {
            let is_neg = cur
                .read_u8()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?
                != 0;
            let count = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            let mut words = Vec::with_capacity(count);
            for _ in 0..count {
                words.push(
                    cur.read_u64()
                        .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?,
                );
            }
            vm.bigint_from_words(is_neg, &words)
        }
        TAG_STRING => {
            let s = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            Ok(vm.string(&s))
        }
        TAG_BACKREF => {
            let id = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            refs.get(id)
                .map(JsRoot::value)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Invalid clone backref", None))
        }
        TAG_DATE => {
            let ms = cur
                .read_f64()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let d = vm.create_date(ms)?;
            refs.push(d.root());
            Ok(d)
        }
        TAG_REGEXP => {
            let src = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let flags = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let r = match ctors.regexp {
                Some(ctor) => vm.construct(ctor, &[vm.string(&src), vm.string(&flags)])?,
                None => vm.create_object(),
            };
            refs.push(r.root());
            Ok(r)
        }
        TAG_ARRAY_BUFFER => {
            let bytes = cur
                .read_bytes()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let ab = vm.create_array_buffer(&bytes)?;
            refs.push(ab.root());
            Ok(ab)
        }
        TAG_DATA_VIEW => {
            let bytes = cur
                .read_bytes()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let ab = vm.create_array_buffer(&bytes)?;
            let dv = vm.create_dataview(bytes.len(), ab, 0)?;
            refs.push(dv.root());
            Ok(dv)
        }
        TAG_TYPED_ARRAY => {
            let ta_kind = i32::from(
                cur.read_u8()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?,
            );
            let is_buf = cur
                .read_u8()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?
                != 0;
            let bytes = cur
                .read_bytes()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let out = if is_buf {
                if let Some(buf_ctor) = ctors.buffer {
                    let from_fn = vm.get(buf_ctor, "from")?;
                    let arr = vm.create_uint8_array(&bytes)?;
                    vm.call(from_fn, buf_ctor, &[arr])?
                } else {
                    vm.create_uint8_array(&bytes)?
                }
            } else {
                let elem_sz = typed_array_elem_size(ta_kind);
                let len = bytes.len() / elem_sz;
                let ab = vm.create_array_buffer(&bytes)?;
                vm.create_typed_array(ta_kind, len, ab, 0)?
            };
            refs.push(out.root());
            Ok(out)
        }
        TAG_BLOB => {
            let mime = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let raw = cur
                .read_bytes()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let out = if let Some(blob_ctor) = ctors.blob {
                let u8a = vm.create_uint8_array(&raw)?;
                let opts = vm.create_object();
                vm.set_str(opts, "type", &mime)?;
                vm.construct(blob_ctor, &[vm.create_array(&[u8a]), opts])?
            } else {
                vm.create_uint8_array(&raw)?
            };
            refs.push(out.root());
            Ok(out)
        }
        TAG_FILE => {
            let name = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let mime = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let last_mod = cur
                .read_f64()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let raw = cur
                .read_bytes()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let out = if let Some(file_ctor) = ctors.file {
                let u8a = vm.create_uint8_array(&raw)?;
                let opts = vm.create_object();
                vm.set_str(opts, "type", &mime)?;
                vm.set(opts, "lastModified", vm.number(last_mod))?;
                vm.construct(file_ctor, &[vm.create_array(&[u8a]), vm.string(&name), opts])?
            } else {
                vm.create_uint8_array(&raw)?
            };
            refs.push(out.root());
            Ok(out)
        }
        TAG_ERROR => {
            let name = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let msg = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let err = vm.create_error(error_kind_from_name(&name), &msg, None);
            let _ = vm.set_str(err, "name", &name);
            refs.push(err.root());
            Ok(err)
        }
        TAG_DOM_EXCEPTION => {
            let name = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let msg = cur
                .read_str()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let err = make_dom_exception(vm, &name, &msg);
            refs.push(err.root());
            Ok(err)
        }
        TAG_ARRAY => {
            let len = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            let arr = vm.create_array(&[]);
            vm.set(arr, "length", vm.number(len as f64))?;
            refs.push(arr.root());
            for i in 0..len {
                let present = cur
                    .read_u8()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?
                    != 0;
                if present {
                    let elem = decode_value_rec(vm, ctors, cur, refs)?;
                    vm.set_index(arr, i as u32, elem)?;
                }
            }
            Ok(arr)
        }
        TAG_OBJECT => {
            let count = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            let obj = vm.create_object();
            refs.push(obj.root());
            for _ in 0..count {
                let k = cur
                    .read_str()
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                let v = decode_value_rec(vm, ctors, cur, refs)?;
                vm.set(obj, &k, v)?;
            }
            Ok(obj)
        }
        TAG_MAP => {
            let count = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            let map = match ctors.map {
                Some(ctor) => vm.construct(ctor, &[])?,
                None => vm.create_object(),
            };
            refs.push(map.root());
            let set_fn = vm.get(map, "set")?;
            for _ in 0..count {
                let k = decode_value_rec(vm, ctors, cur, refs)?;
                let v = decode_value_rec(vm, ctors, cur, refs)?;
                let _ = vm.call(set_fn, map, &[k, v])?;
            }
            Ok(map)
        }
        TAG_SET => {
            let count = cur
                .read_u32()
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))? as usize;
            let set = match ctors.set {
                Some(ctor) => vm.construct(ctor, &[])?,
                None => vm.create_object(),
            };
            refs.push(set.root());
            let add_fn = vm.get(set, "add")?;
            for _ in 0..count {
                let item = decode_value_rec(vm, ctors, cur, refs)?;
                let _ = vm.call(add_fn, set, &[item])?;
            }
            Ok(set)
        }
        other => Err(vm.create_error(
            ErrorKind::Error,
            &format!("Unknown structured serialization tag {other}"),
            None,
        )),
    }
}

pub(crate) fn decode_js_value(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let ctors = CloneCtors::from_vm(vm);
    let mut cur = Cursor::new(bytes);
    let mut refs = Vec::new();
    decode_value_rec(vm, &ctors, &mut cur, &mut refs)
}

pub(crate) fn install_structured_clone(vm: &JsVm) -> Result<(), JsValue> {
    let g = vm.global();
    vm.set_shared_method(g, "structuredClone", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let mut transfer_list: Vec<JsValue> = Vec::new();
        if let Some(&opts) = args.get(1) {
            if !opts.is_undefined() && !opts.is_null() {
                if !opts.is_object_like() {
                    return vm.throw_type_error("structuredClone options must be an object");
                }
                if let Ok(tr) = vm.get(opts, "transfer") {
                    if !tr.is_undefined() && !tr.is_null() {
                        let arr = if tr.is_array() {
                            tr
                        } else {
                            let from_fn = vm.get(vm.get(vm.global(), "Array")?, "from")?;
                            vm.call(from_fn, vm.get(vm.global(), "Array")?, &[tr])?
                        };
                        let len = vm.array_len(arr).unwrap_or(0);
                        let mut seen_bits = HashSet::new();
                        for i in 0..len {
                            let item = vm.get_index(arr, i as u32)?;
                            if item.kind() != ValueKind::ArrayBuffer {
                                return throw_dom_exception(
                                    vm,
                                    "DataCloneError",
                                    "Transfer list entries must be transferable ArrayBuffers",
                                );
                            }
                            if !seen_bits.insert(item.raw_bits()) {
                                return throw_dom_exception(
                                    vm,
                                    "DataCloneError",
                                    "Duplicate ArrayBuffer in transfer list",
                                );
                            }
                            if vm.is_detached_arraybuffer(item) {
                                return throw_dom_exception(
                                    vm,
                                    "DataCloneError",
                                    "Cannot transfer a detached ArrayBuffer",
                                );
                            }
                            transfer_list.push(item);
                        }
                    }
                }
            }
        }

        let encoded = encode_js_value(vm, val)?;
        let cloned = decode_js_value(vm, &encoded)?;
        for ab in transfer_list {
            let _ = vm.detach_array_buffer(ab);
        }
        Ok(cloned)
    })?;
    Ok(())
}

// ============================================================================
// Order-Preserving IndexedDB Key Encoding (Spec-ordered in memcmp / SQLite)
// ============================================================================

pub(crate) const IDB_KEY_NUMBER: u8 = 0x01;
pub(crate) const IDB_KEY_DATE: u8 = 0x02;
pub(crate) const IDB_KEY_STRING: u8 = 0x03;
pub(crate) const IDB_KEY_BINARY: u8 = 0x04;
pub(crate) const IDB_KEY_ARRAY: u8 = 0x05;

fn encode_sortable_f64(out: &mut Vec<u8>, val: f64) {
    let norm = if val == 0.0 { 0.0 } else { val };
    let bits = norm.to_bits();
    let flipped = if (bits >> 63) != 0 {
        !bits
    } else {
        bits ^ (1u64 << 63)
    };
    out.extend_from_slice(&flipped.to_be_bytes());
}

fn decode_sortable_f64(slice: &[u8]) -> Result<f64, String> {
    if slice.len() < 8 {
        return Err("Truncated sortable f64 key".to_string());
    }
    let flipped = u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]);
    let bits = if (flipped >> 63) != 0 {
        flipped ^ (1u64 << 63)
    } else {
        !flipped
    };
    Ok(f64::from_bits(bits))
}

fn write_zero_escaped(out: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        if b == 0 {
            out.push(0x00);
            out.push(0x01);
        } else {
            out.push(b);
        }
    }
    out.push(0x00);
    out.push(0x00);
}

fn read_zero_escaped(bytes: &[u8], pos: &mut usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while *pos < bytes.len() {
        let b = bytes[*pos];
        *pos += 1;
        if b == 0 {
            let next = *bytes
                .get(*pos)
                .ok_or_else(|| "Truncated escaped key".to_string())?;
            *pos += 1;
            if next == 0 {
                return Ok(out);
            }
            if next == 1 {
                out.push(0);
            } else {
                return Err("Invalid zero-escape byte in key".to_string());
            }
        } else {
            out.push(b);
        }
    }
    Err("Unterminated escaped key".to_string())
}

fn encode_idb_key_rec(
    vm: &JsVm,
    val: JsValue,
    out: &mut Vec<u8>,
    seen_arrays: &mut HashSet<u64>,
) -> Result<(), JsValue> {
    if val.is_number() {
        let n = val.as_f64().unwrap_or(f64::NAN);
        if n.is_nan() {
            return throw_dom_exception(vm, "DataError", "NaN is not a valid IndexedDB key");
        }
        out.push(IDB_KEY_NUMBER);
        encode_sortable_f64(out, n);
        return Ok(());
    }
    if val.is_string() {
        let s = vm.to_utf8(val)?;
        out.push(IDB_KEY_STRING);
        let mut utf16_be = Vec::with_capacity(s.len() * 2);
        for u in s.encode_utf16() {
            utf16_be.extend_from_slice(&u.to_be_bytes());
        }
        write_zero_escaped(out, &utf16_be);
        return Ok(());
    }
    if vm.is_date(val) {
        let ms = vm.date_value(val).unwrap_or(f64::NAN);
        if ms.is_nan() {
            return throw_dom_exception(vm, "DataError", "Invalid Date is not a valid IndexedDB key");
        }
        out.push(IDB_KEY_DATE);
        encode_sortable_f64(out, ms);
        return Ok(());
    }
    let info = vm.buffer_info(val);
    if info.kind != BufferKind::None {
        let ab = if info.kind == BufferKind::ArrayBuffer {
            val
        } else {
            info.array_buffer
        };
        if vm.is_detached_arraybuffer(ab) {
            return throw_dom_exception(vm, "DataError", "Detached buffer is not a valid IndexedDB key");
        }
        let raw = vm.extract_bytes(val).unwrap_or_default();
        out.push(IDB_KEY_BINARY);
        write_zero_escaped(out, &raw);
        return Ok(());
    }
    if val.is_array() {
        let bits = val.raw_bits();
        if !seen_arrays.insert(bits) {
            return throw_dom_exception(vm, "DataError", "Cyclic array is not a valid IndexedDB key");
        }
        let len = vm.array_len(val).unwrap_or(0);
        out.push(IDB_KEY_ARRAY);
        for i in 0..len {
            if !vm.has_own(val, &i.to_string()).unwrap_or(false) {
                seen_arrays.remove(&bits);
                return throw_dom_exception(
                    vm,
                    "DataError",
                    "Sparse array is not a valid IndexedDB key",
                );
            }
            let elem = vm.get_index(val, i as u32)?;
            encode_idb_key_rec(vm, elem, out, seen_arrays)?;
        }
        out.push(0x00);
        seen_arrays.remove(&bits);
        return Ok(());
    }
    throw_dom_exception(vm, "DataError", "Value is not a valid IndexedDB key")
}

pub(crate) fn encode_idb_key(vm: &JsVm, val: JsValue) -> Result<Vec<u8>, JsValue> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    encode_idb_key_rec(vm, val, &mut out, &mut seen)?;
    Ok(out)
}

fn decode_idb_key_rec(vm: &JsVm, bytes: &[u8], pos: &mut usize) -> Result<JsValue, JsValue> {
    let tag = *bytes
        .get(*pos)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated IDB key", None))?;
    *pos += 1;
    match tag {
        IDB_KEY_NUMBER => {
            let slice = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated IDB number key", None))?;
            *pos += 8;
            let f = decode_sortable_f64(slice)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            Ok(vm.number(f))
        }
        IDB_KEY_DATE => {
            let slice = bytes
                .get(*pos..*pos + 8)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated IDB date key", None))?;
            *pos += 8;
            let ms = decode_sortable_f64(slice)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            vm.create_date(ms)
        }
        IDB_KEY_STRING => {
            let raw = read_zero_escaped(bytes, pos)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            let mut u16s = Vec::with_capacity(raw.len() / 2);
            for chunk in raw.chunks_exact(2) {
                u16s.push(u16::from_be_bytes([chunk[0], chunk[1]]));
            }
            Ok(vm.string(&String::from_utf16_lossy(&u16s)))
        }
        IDB_KEY_BINARY => {
            let raw = read_zero_escaped(bytes, pos)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            vm.create_array_buffer(&raw)
        }
        IDB_KEY_ARRAY => {
            let mut elems = Vec::new();
            while *pos < bytes.len() && bytes[*pos] != 0x00 {
                elems.push(decode_idb_key_rec(vm, bytes, pos)?);
            }
            if *pos >= bytes.len() || bytes[*pos] != 0x00 {
                return vm.throw_error("Unterminated IDB array key");
            }
            *pos += 1;
            Ok(vm.create_array(&elems))
        }
        other => vm.throw_error(&format!("Invalid IDB key tag {other}")),
    }
}

pub(crate) fn decode_idb_key(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let mut pos = 0usize;
    decode_idb_key_rec(vm, bytes, &mut pos)
}

// ============================================================================
// Order-Preserving Deno KV Tuple Key Encoding
// ============================================================================

const KV_PART_BYTES: u8 = 0x01;
const KV_PART_STRING: u8 = 0x02;
const KV_PART_NUMBER: u8 = 0x03;
const KV_PART_BIGINT: u8 = 0x04;
const KV_PART_BOOL: u8 = 0x05;

fn encode_bigint_order(vm: &JsVm, val: JsValue, out: &mut Vec<u8>) {
    let (is_neg, count) = vm.bigint_to_words(val, None).unwrap_or((false, 0));
    let mut words = vec![0u64; count];
    if count > 0 {
        let _ = vm.bigint_to_words(val, Some(&mut words));
    }
    let mut be_bytes = Vec::with_capacity(words.len() * 8);
    for w in words.iter().rev() {
        be_bytes.extend_from_slice(&w.to_be_bytes());
    }
    let first_nz = be_bytes.iter().position(|&b| b != 0).unwrap_or(be_bytes.len());
    let mag = &be_bytes[first_nz..];
    if mag.is_empty() {
        out.push(0x14);
        return;
    }
    let k = mag.len();
    if is_neg {
        if k <= 12 {
            out.push(0x14 - k as u8);
        } else {
            out.push(0x07);
            out.extend_from_slice(&(!(k as u64)).to_be_bytes());
        }
        for &b in mag {
            out.push(!b);
        }
    } else {
        if k <= 12 {
            out.push(0x14 + k as u8);
        } else {
            out.push(0x21);
            out.extend_from_slice(&(k as u64).to_be_bytes());
        }
        out.extend_from_slice(mag);
    }
}

fn decode_bigint_order(vm: &JsVm, bytes: &[u8], pos: &mut usize) -> Result<JsValue, JsValue> {
    let tag = *bytes
        .get(*pos)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated KV BigInt key", None))?;
    *pos += 1;
    if tag == 0x14 {
        return vm.bigint_from_words(false, &[]);
    }
    let (is_neg, k): (bool, usize) = if tag == 0x07 {
        let s = bytes
            .get(*pos..*pos + 8)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated BigInt len", None))?;
        *pos += 8;
        let inv = u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]);
        (true, (!inv) as usize)
    } else if tag < 0x14 {
        (true, (0x14 - tag) as usize)
    } else if tag == 0x21 {
        let s = bytes
            .get(*pos..*pos + 8)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated BigInt len", None))?;
        *pos += 8;
        (
            false,
            u64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as usize,
        )
    } else {
        (false, (tag - 0x14) as usize)
    };
    let slice = bytes
        .get(*pos..*pos + k)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated KV BigInt magnitude", None))?;
    *pos += k;
    let mut mag: Vec<u8> = if is_neg {
        slice.iter().map(|b| !b).collect()
    } else {
        slice.to_vec()
    };
    while mag.len() % 8 != 0 {
        mag.insert(0, 0);
    }
    let mut words = Vec::with_capacity(mag.len() / 8);
    for chunk in mag.rchunks_exact(8) {
        words.push(u64::from_be_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]));
    }
    vm.bigint_from_words(is_neg, &words)
}

pub(crate) fn encode_kv_key(vm: &JsVm, key_arr: JsValue) -> Result<Vec<u8>, JsValue> {
    if !key_arr.is_array() {
        return vm.throw_type_error("KV key must be an array");
    }
    let len = vm.array_len(key_arr).unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..len {
        let part = vm.get_index(key_arr, i as u32)?;
        if part.is_string() {
            let s = vm.to_utf8(part)?;
            out.push(KV_PART_STRING);
            write_zero_escaped(&mut out, s.as_bytes());
        } else if part.is_number() {
            let n = part.as_f64().unwrap_or(0.0);
            out.push(KV_PART_NUMBER);
            // Total order preserving NaN & -0: preserve exact sign/bits in IEEE total order
            let bits = n.to_bits();
            let flipped = if (bits >> 63) != 0 {
                !bits
            } else {
                bits ^ (1u64 << 63)
            };
            out.extend_from_slice(&flipped.to_be_bytes());
        } else if part.kind() == ValueKind::BigInt {
            out.push(KV_PART_BIGINT);
            encode_bigint_order(vm, part, &mut out);
        } else if part.kind() == ValueKind::Boolean {
            out.push(KV_PART_BOOL);
            out.push(u8::from(part.to_bool()));
        } else if let Some(raw) = vm.extract_bytes(part) {
            out.push(KV_PART_BYTES);
            write_zero_escaped(&mut out, &raw);
        } else {
            return vm.throw_type_error(
                "KV key part must be Uint8Array, string, number, bigint, or boolean",
            );
        }
    }
    Ok(out)
}

pub(crate) fn decode_kv_key(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let mut parts = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let tag = bytes[pos];
        pos += 1;
        match tag {
            KV_PART_BYTES => {
                let raw = read_zero_escaped(bytes, &mut pos)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                parts.push(vm.create_uint8_array(&raw)?);
            }
            KV_PART_STRING => {
                let raw = read_zero_escaped(bytes, &mut pos)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                let s = String::from_utf8_lossy(&raw).into_owned();
                parts.push(vm.string(&s));
            }
            KV_PART_NUMBER => {
                let slice = bytes
                    .get(pos..pos + 8)
                    .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated KV number", None))?;
                pos += 8;
                let f = decode_sortable_f64(slice)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                parts.push(vm.number(f));
            }
            KV_PART_BIGINT => {
                parts.push(decode_bigint_order(vm, bytes, &mut pos)?);
            }
            KV_PART_BOOL => {
                let b = *bytes
                    .get(pos)
                    .ok_or_else(|| vm.create_error(ErrorKind::Error, "Truncated KV bool", None))?;
                pos += 1;
                parts.push(vm.bool(b != 0));
            }
            other => return vm.throw_error(&format!("Invalid KV key part tag {other}")),
        }
    }
    Ok(vm.create_array(&parts))
}

pub(crate) fn prefix_upper_bound(prefix: &[u8]) -> Vec<u8> {
    if prefix.is_empty() {
        return vec![0xff, 0xff];
    }
    let mut out = prefix.to_vec();
    for i in (0..out.len()).rev() {
        if out[i] < 0xff {
            out[i] += 1;
            out.truncate(i + 1);
            return out;
        }
    }
    out.push(0xff);
    out
}
