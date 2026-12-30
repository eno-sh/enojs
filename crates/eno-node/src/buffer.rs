use data_encoding::{BASE64, BASE64URL_NOPAD};
use eno_js::{BufferKind, ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static BUFFER_PROTOS: RefCell<HashMap<usize, JsRoot>> = RefCell::new(HashMap::new());
}

fn buffer_bytes_slice<'a>(vm: &JsVm, val: JsValue) -> Option<&'a [u8]> {
    let info = vm.buffer_info(val);
    if info.kind == BufferKind::None
        || (info.array_buffer.is_object_like() && vm.is_detached_arraybuffer(info.array_buffer))
    {
        return None;
    }
    if info.byte_len == 0 {
        return Some(&[]);
    }
    if info.data.is_null() {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(info.data, info.byte_len) })
}

fn cache_buffer_prototype(vm: &JsVm, proto: JsRoot) {
    let vm_key = vm.dispatch_id();
    let needs_destroy = BUFFER_PROTOS.with(|map| {
        let mut guard = map.borrow_mut();
        let fresh = !guard.contains_key(&vm_key);
        guard.insert(vm_key, proto);
        fresh
    });
    if needs_destroy {
        vm.on_destroy(Box::new(move || {
            BUFFER_PROTOS.with(|map| {
                map.borrow_mut().remove(&vm_key);
            });
        }));
    }
}

pub fn encode_bytes(bytes: &[u8], enc: &str) -> Result<String, String> {
    match enc.to_ascii_lowercase().as_str() {
        "utf8" | "utf-8" => Ok(String::from_utf8_lossy(bytes).into_owned()),
        "ascii" => {
            let ascii: String = bytes.iter().map(|&b| (b & 0x7f) as char).collect();
            Ok(ascii)
        }
        "latin1" | "binary" => {
            let s: String = bytes.iter().map(|&b| b as char).collect();
            Ok(s)
        }
        "hex" => Ok(hex::encode(bytes)),
        "base64" => Ok(BASE64.encode(bytes)),
        "base64url" => Ok(BASE64URL_NOPAD.encode(bytes)),
        "utf16le" | "utf-16le" | "ucs2" | "ucs-2" => {
            let mut u16s = Vec::with_capacity(bytes.len() / 2);
            for chunk in bytes.chunks_exact(2) {
                u16s.push(u16::from_le_bytes([chunk[0], chunk[1]]));
            }
            Ok(String::from_utf16_lossy(&u16s))
        }
        other => Err(format!("Unknown encoding: {other}")),
    }
}

pub fn decode_string_to_bytes(s: &str, enc: &str) -> Result<Vec<u8>, String> {
    match enc.to_ascii_lowercase().as_str() {
        "utf8" | "utf-8" | "" => Ok(s.as_bytes().to_vec()),
        "ascii" => Ok(s.bytes().collect()),
        "latin1" | "binary" => Ok(s.chars().map(|c| (c as u32 & 0xff) as u8).collect()),
        "hex" => {
            let even_len = s.len() - (s.len() % 2);
            hex::decode(&s[..even_len]).map_err(|e| format!("Invalid hex: {e}"))
        }
        "base64" => {
            let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            let mut padded = cleaned;
            while padded.len() % 4 != 0 {
                padded.push('=');
            }
            BASE64
                .decode(padded.as_bytes())
                .map_err(|e| format!("Invalid base64: {e}"))
        }
        "base64url" => {
            let stripped = s.trim_end_matches('=');
            BASE64URL_NOPAD
                .decode(stripped.as_bytes())
                .map_err(|e| format!("Invalid base64url: {e}"))
        }
        "utf16le" | "utf-16le" | "ucs2" | "ucs-2" => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            Ok(out)
        }
        other => Err(format!("Unknown encoding: {other}")),
    }
}

fn is_valid_encoding_name(enc: &str) -> bool {
    matches!(
        enc.to_ascii_lowercase().as_str(),
        "utf8"
            | "utf-8"
            | "ascii"
            | "latin1"
            | "binary"
            | "hex"
            | "base64"
            | "base64url"
            | "utf16le"
            | "utf-16le"
            | "ucs2"
            | "ucs-2"
    )
}

fn make_buffer_from_bytes(vm: &JsVm, proto: &JsRoot, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let arr = vm.create_uint8_array(bytes)?;
    vm.set_prototype(arr, proto.value())?;
    Ok(arr)
}

fn copy_buffer_instance(
    vm: &JsVm,
    uint8_array_ctor: JsValue,
    proto: &JsRoot,
    source: JsValue,
) -> Result<JsValue, JsValue> {
    let copy = vm.construct(uint8_array_ctor, &[source])?;
    vm.set_prototype(copy, proto.value())?;
    Ok(copy)
}

pub(crate) fn make_buffer_fast(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let arr = vm.create_uint8_array(bytes)?;
    let vm_key = vm.dispatch_id();
    let cached = BUFFER_PROTOS.with(|map| map.borrow().get(&vm_key).map(JsRoot::value));
    if let Some(proto) = cached {
        let _ = vm.set_prototype(arr, proto);
        return Ok(arr);
    }
    let g = vm.global();
    if let Ok(ctor) = vm.get(g, "Buffer") {
        if let Ok(proto) = vm.get(ctor, "prototype") {
            cache_buffer_prototype(vm, proto.root());
            let _ = vm.set_prototype(arr, proto);
        }
    }
    Ok(arr)
}

pub fn install_buffer_and_encoding_globals(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(existing_buf) = vm.get(g, "Buffer") {
        if existing_buf.is_function() {
            return build_buffer_module_exports(vm, g, existing_buf);
        }
    }
    let u8_ctor = vm.get(g, "Uint8Array")?;
    let u8_proto = vm.get(u8_ctor, "prototype")?;

    let buf_proto = vm.create_object_with_proto(u8_proto);
    let buf_proto_root = buf_proto.root();
    cache_buffer_prototype(vm, buf_proto_root.clone());
    let u8_ctor_root = u8_ctor.root();

    let bp_ref = buf_proto_root.clone();
    let buf_ctor = vm.create_constructor("Buffer", 1, move |vm, _this, args| {
        let Some(&first) = args.first() else {
            return make_buffer_from_bytes(vm, &bp_ref, &[]);
        };
        if first.is_number() {
            let len = first.as_f64().unwrap_or(0.0).max(0.0) as usize;
            return make_buffer_from_bytes(vm, &bp_ref, &vec![0u8; len]);
        }
        if first.is_string() {
            let s = vm.to_utf8(first)?;
            let enc = args
                .get(1)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| "utf8".to_string());
            let bytes = decode_string_to_bytes(&s, &enc)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            return make_buffer_from_bytes(vm, &bp_ref, &bytes);
        }
        if let Some(bytes) = vm.extract_bytes(first) {
            return make_buffer_from_bytes(vm, &bp_ref, &bytes);
        }
        if first.is_array() {
            let bytes = read_byte_array(vm, first)?;
            return make_buffer_from_bytes(vm, &bp_ref, &bytes);
        }
        vm.throw_type_error("Unsupported Buffer constructor argument")
    })?;

    let buf_ctor_root = buf_ctor.root();
    vm.set(buf_ctor, "prototype", buf_proto)?;
    vm.set(buf_proto, "constructor", buf_ctor)?;

    // Buffer static methods
    let bp = buf_proto_root.clone();
    let buffer_ctor = buf_ctor_root.clone();
    let u8_ctor = u8_ctor_root.clone();
    vm.set_method(buf_ctor, "from", 1, move |vm, _, args| {
        let Some(&val) = args.first() else {
            return vm.throw_type_error("Buffer.from requires an argument");
        };
        if val.is_string() {
            let s = vm.to_utf8(val)?;
            let enc = args
                .get(1)
                .filter(|v| !v.is_undefined())
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_else(|| "utf8".to_string());
            let bytes = decode_string_to_bytes(&s, &enc)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            return make_buffer_from_bytes(vm, &bp, &bytes);
        }
        if val.kind() == ValueKind::ArrayBuffer
            || matches!(
                vm.get(vm.global(), "SharedArrayBuffer")
                    .and_then(|sab| vm.instance_of(val, sab).map_err(|e| e)),
                Ok(true)
            )
        {
            let u8_ctor = vm.get(vm.global(), "Uint8Array")?;
            let off_opt = args.get(1).copied().filter(|v| !v.is_undefined());
            let len_opt = args.get(2).copied().filter(|v| !v.is_undefined());
            let view = match (off_opt, len_opt) {
                (Some(off), Some(len)) => vm.construct(u8_ctor, &[val, off, len])?,
                (Some(off), None) => vm.construct(u8_ctor, &[val, off])?,
                (None, Some(len)) => vm.construct(u8_ctor, &[val, vm.int32(0), len])?,
                (None, None) => vm.construct(u8_ctor, &[val])?,
            };
            vm.set_prototype(view, bp.value())?;
            return Ok(view);
        }
        if vm.instance_of(val, buffer_ctor.value()).unwrap_or(false) {
            return copy_buffer_instance(vm, u8_ctor.value(), &bp, val);
        }
        if let Some(bytes) = vm.extract_bytes(val) {
            return make_buffer_from_bytes(vm, &bp, &bytes);
        }
        if val.is_array() {
            let bytes = read_byte_array(vm, val)?;
            return make_buffer_from_bytes(vm, &bp, &bytes);
        }
        if val.is_object_like() {
            if let Ok(typ) = vm.get(val, "type") {
                if typ.as_string().as_deref() == Some("Buffer") {
                    if let Ok(data) = vm.get(val, "data") {
                        let bytes = read_byte_array(vm, data)?;
                        return make_buffer_from_bytes(vm, &bp, &bytes);
                    }
                }
            }
        }
        vm.throw_type_error(
            "First argument must be string, Buffer, ArrayBuffer, Array, or Array-like",
        )
    })?;

    let bp = buf_proto_root.clone();
    vm.set_method(buf_ctor, "alloc", 1, move |vm, _, args| {
        let size = args
            .first()
            .and_then(|v| v.as_f64())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "size must be a number", None))?;
        if size < 0.0 {
            return vm.throw_range_error("Invalid typed array length");
        }
        let len = size as usize;
        let mut bytes = vec![0u8; len];
        if let Some(&fill) = args.get(1) {
            if !fill.is_undefined() && len > 0 {
                let pat = if fill.is_number() {
                    vec![fill.as_f64().unwrap_or(0.0) as u8]
                } else if fill.is_string() {
                    let s = vm.to_utf8(fill)?;
                    let enc = args
                        .get(2)
                        .filter(|v| !v.is_undefined())
                        .map(|v| vm.to_utf8(*v))
                        .transpose()?
                        .unwrap_or_else(|| "utf8".to_string());
                    decode_string_to_bytes(&s, &enc)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?
                } else {
                    vm.extract_bytes(fill).unwrap_or_default()
                };
                if !pat.is_empty() {
                    for (i, b) in bytes.iter_mut().enumerate() {
                        *b = pat[i % pat.len()];
                    }
                }
            }
        }
        make_buffer_from_bytes(vm, &bp, &bytes)
    })?;

    let bp = buf_proto_root.clone();
    let alloc_unsafe = vm.create_function("allocUnsafe", 1, move |vm, _, args| {
        let size = args
            .first()
            .and_then(|v| v.as_f64())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "size must be a number", None))?;
        if size < 0.0 {
            return vm.throw_range_error("Invalid typed array length");
        }
        make_buffer_from_bytes(vm, &bp, &vec![0u8; size as usize])
    })?;
    vm.set(buf_ctor, "allocUnsafe", alloc_unsafe)?;
    vm.set(buf_ctor, "allocUnsafeSlow", alloc_unsafe)?;

    let bp = buf_proto_root.clone();
    let buffer_ctor = buf_ctor_root.clone();
    let u8_ctor = u8_ctor_root.clone();
    vm.set_method(buf_ctor, "concat", 1, move |vm, _, args| {
        let Some(&list) = args.first() else {
            return vm.throw_type_error("Buffer.concat expects an array");
        };
        let len = vm.array_len(list).unwrap_or(0);
        if len == 1 {
            let item = vm.get_index(list, 0)?;
            if vm.instance_of(item, buffer_ctor.value()).unwrap_or(false) {
                let item_len = vm.buffer_info(item).byte_len;
                let target_len = args
                    .get(1)
                    .and_then(|v| v.as_f64())
                    .map_or(item_len, |n| (n.max(0.0) as usize).min(item_len));
                if target_len == item_len {
                    return copy_buffer_instance(vm, u8_ctor.value(), &bp, item);
                }
            }
        }
        let mut chunks = Vec::with_capacity(len);
        let mut total = 0usize;
        for i in 0..len {
            let item = vm.get_index(list, i as u32)?;
            let bytes = vm.extract_bytes(item).ok_or_else(|| {
                vm.create_error(
                    ErrorKind::TypeError,
                    "List elements must be Uint8Array",
                    None,
                )
            })?;
            total += bytes.len();
            chunks.push(bytes);
        }
        let target_len = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(total, |n| (n.max(0.0) as usize).min(total));
        let mut out = Vec::with_capacity(target_len);
        for chunk in chunks {
            let rem = target_len.saturating_sub(out.len());
            if rem == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..chunk.len().min(rem)]);
        }
        if out.len() < target_len {
            out.resize(target_len, 0);
        }
        make_buffer_from_bytes(vm, &bp, &out)
    })?;

    let ctor_chk = buf_ctor_root.clone();
    vm.set_method(buf_ctor, "isBuffer", 1, move |vm, _, args| {
        let Some(&val) = args.first() else {
            return Ok(vm.bool(false));
        };
        Ok(vm.bool(vm.instance_of(val, ctor_chk.value()).unwrap_or(false)))
    })?;

    vm.set_method(buf_ctor, "isEncoding", 1, |vm, _, args| {
        let Some(enc) = args.first().and_then(|v| v.as_string()) else {
            return Ok(vm.bool(false));
        };
        Ok(vm.bool(is_valid_encoding_name(&enc)))
    })?;

    vm.set_shared_method(buf_ctor, "byteLength", 1, |vm, _, args| {
        let Some(&val) = args.first() else {
            return vm.throw_type_error("byteLength requires string or Buffer");
        };
        if !val.is_string() {
            let info = vm.buffer_info(val);
            if info.kind != BufferKind::None
                && (!info.array_buffer.is_object_like()
                    || !vm.is_detached_arraybuffer(info.array_buffer))
            {
                return Ok(vm.number(info.byte_len as f64));
            }
        }
        let enc_arg = args.get(1).copied().filter(|v| !v.is_undefined());
        let len = if let Some(enc_val) = enc_arg {
            let enc = vm.to_utf8(enc_val)?;
            vm.with_utf8(val, |s| match enc.to_ascii_lowercase().as_str() {
                "utf8" | "utf-8" | "" | "ascii" => Ok(s.len()),
                "latin1" | "binary" => Ok(s.chars().count()),
                "utf16le" | "utf-16le" | "ucs2" | "ucs-2" => Ok(s.encode_utf16().count() * 2),
                other => decode_string_to_bytes(s, other)
                    .map(|bytes| bytes.len())
                    .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None)),
            })??
        } else {
            vm.with_utf8(val, str::len)?
        };
        Ok(vm.number(len as f64))
    })?;

    vm.set_method(buf_ctor, "compare", 2, |vm, _, args| {
        let a = args
            .first()
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| {
                vm.create_error(ErrorKind::TypeError, "Arguments must be Uint8Array", None)
            })?;
        let b = args
            .get(1)
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| {
                vm.create_error(ErrorKind::TypeError, "Arguments must be Uint8Array", None)
            })?;
        Ok(vm.int32(match a.cmp(&b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        }))
    })?;

    // Buffer.prototype methods
    vm.set_shared_method(buf_proto, "toString", 0, |vm, this, args| {
        if buffer_bytes_slice(vm, this).is_none() {
            return Err(vm.create_error(ErrorKind::TypeError, "Not a Buffer", None));
        }
        let enc_arg = args.first().copied().filter(|v| !v.is_undefined());
        let enc = enc_arg.map(|v| vm.to_utf8(v)).transpose()?;
        let start_arg = args.get(1).and_then(|v| v.as_f64());
        let end_arg = args.get(2).and_then(|v| v.as_f64());
        let bytes = buffer_bytes_slice(vm, this)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
        let start = start_arg
            .map_or(0, |n| n.max(0.0) as usize)
            .min(bytes.len());
        let end = end_arg
            .map_or(bytes.len(), |n| n.max(0.0) as usize)
            .min(bytes.len());
        if start >= end {
            return Ok(vm.string(""));
        }
        let slice = &bytes[start..end];
        let enc_str = enc.as_deref().unwrap_or("utf8");
        if enc_str.eq_ignore_ascii_case("utf8") || enc_str.eq_ignore_ascii_case("utf-8") {
            if let Ok(utf8) = std::str::from_utf8(slice) {
                return Ok(vm.string(utf8));
            }
        }
        let s = encode_bytes(slice, enc_str)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        Ok(vm.string(&s))
    })?;

    vm.set_method(buf_proto, "write", 1, |vm, this, args| {
        let bytes = vm
            .extract_bytes(this)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
        let s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let mut offset = 0usize;
        let mut max_len = bytes.len();
        let mut enc = "utf8".to_string();

        if let Some(&arg1) = args.get(1) {
            if arg1.is_string() {
                enc = vm.to_utf8(arg1)?;
            } else if arg1.is_number() {
                offset = arg1.as_f64().unwrap_or(0.0).max(0.0) as usize;
                if let Some(&arg2) = args.get(2) {
                    if arg2.is_string() {
                        enc = vm.to_utf8(arg2)?;
                    } else if arg2.is_number() {
                        max_len = arg2.as_f64().unwrap_or(0.0).max(0.0) as usize;
                        if let Some(&arg3) = args.get(3) {
                            if !arg3.is_undefined() {
                                enc = vm.to_utf8(arg3)?;
                            }
                        }
                    }
                }
            }
        }
        if offset >= bytes.len() {
            return Ok(vm.int32(0));
        }
        let src = decode_string_to_bytes(&s, &enc)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let avail = (bytes.len() - offset).min(max_len).min(src.len());
        vm.write_bytes(this, offset, &src[..avail]);
        Ok(vm.number(avail as f64))
    })?;

    let bp = buf_proto_root.clone();
    let slice_fn = vm.create_function("slice", 0, move |vm, this, args| {
        let u8_ctor = vm.get(vm.global(), "Uint8Array")?;
        let u8_proto = vm.get(u8_ctor, "prototype")?;
        let sub_fn = vm.get(u8_proto, "subarray")?;
        let view = vm.call(sub_fn, this, args)?;
        vm.set_prototype(view, bp.value())?;
        Ok(view)
    })?;
    vm.set(buf_proto, "slice", slice_fn)?;
    vm.set(buf_proto, "subarray", slice_fn)?;

    vm.set_method(buf_proto, "equals", 1, |vm, this, args| {
        let a = vm
            .extract_bytes(this)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
        let b = args
            .first()
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected Uint8Array", None))?;
        Ok(vm.bool(a == b))
    })?;

    vm.set_method(buf_proto, "compare", 1, |vm, this, args| {
        let a = vm
            .extract_bytes(this)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
        let b = args
            .first()
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected Uint8Array", None))?;
        Ok(vm.int32(match a.cmp(&b) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        }))
    })?;

    vm.set_method(buf_proto, "copy", 1, |vm, this, args| {
        let src = vm
            .extract_bytes(this)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
        let Some(&target) = args.first() else {
            return vm.throw_type_error("Buffer.copy requires target");
        };
        let dst = vm.extract_bytes(target).ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "Target must be Uint8Array", None)
        })?;
        let target_start = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n.max(0.0) as usize);
        let src_start = args
            .get(2)
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n.max(0.0) as usize);
        let src_end = args
            .get(3)
            .and_then(|v| v.as_f64())
            .map_or(src.len(), |n| (n.max(0.0) as usize).min(src.len()));
        if target_start >= dst.len() || src_start >= src_end {
            return Ok(vm.int32(0));
        }
        let count = (src_end - src_start).min(dst.len() - target_start);
        vm.write_bytes(target, target_start, &src[src_start..src_start + count]);
        Ok(vm.number(count as f64))
    })?;

    vm.set_method(buf_proto, "toJSON", 0, |vm, this, _| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let obj = vm.create_object();
        vm.set_str(obj, "type", "Buffer")?;
        let arr: Vec<JsValue> = bytes.into_iter().map(|b| vm.int32(i32::from(b))).collect();
        vm.set(obj, "data", vm.create_array(&arr))?;
        Ok(obj)
    })?;

    vm.set_method(buf_proto, "includes", 1, |vm, this, args| {
        let idx = find_in_buffer(vm, this, args)?;
        Ok(vm.bool(idx >= 0))
    })?;
    vm.set_method(buf_proto, "indexOf", 1, |vm, this, args| {
        let idx = find_in_buffer(vm, this, args)?;
        Ok(vm.number(idx as f64))
    })?;

    install_endian_helpers(vm, buf_proto)?;

    vm.set(g, "Buffer", buf_ctor)?;

    // Global atob / btoa
    vm.set_method(g, "btoa", 1, |vm, _, args| {
        let s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let bytes: Vec<u8> = s.chars().map(|c| (c as u32 & 0xff) as u8).collect();
        Ok(vm.string(&BASE64.encode(&bytes)))
    })?;
    vm.set_method(g, "atob", 1, |vm, _, args| {
        let s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = decode_string_to_bytes(&cleaned, "base64")
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        let out: String = bytes.into_iter().map(|b| b as char).collect();
        Ok(vm.string(&out))
    })?;

    // Global TextEncoder / TextDecoder backed by encoding_rs
    let enc_ctor = vm.create_constructor("TextEncoder", 0, |vm, this, _| {
        vm.set_str(this, "encoding", "utf-8")?;
        Ok(this)
    })?;
    let enc_proto = vm.create_object();
    vm.set_str(enc_proto, "encoding", "utf-8")?;
    vm.set_method(enc_proto, "encode", 0, |vm, _, args| {
        let s = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        vm.create_uint8_array(s.as_bytes())
    })?;
    vm.set_method(enc_proto, "encodeInto", 2, |vm, _, args| {
        let s = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let Some(&dst) = args.get(1) else {
            return vm.throw_type_error("encodeInto requires destination Uint8Array");
        };
        let dst_bytes = vm.extract_bytes(dst).ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "Destination must be Uint8Array", None)
        })?;
        let mut written = 0usize;
        let mut read = 0usize;
        for ch in s.chars() {
            let b_len = ch.len_utf8();
            if written + b_len > dst_bytes.len() {
                break;
            }
            let mut tmp = [0u8; 4];
            let slice = ch.encode_utf8(&mut tmp).as_bytes();
            vm.write_bytes(dst, written, slice);
            written += b_len;
            read += ch.len_utf16();
        }
        let res = vm.create_object();
        vm.set(res, "read", vm.number(read as f64))?;
        vm.set(res, "written", vm.number(written as f64))?;
        Ok(res)
    })?;
    vm.set(enc_ctor, "prototype", enc_proto)?;
    vm.set(enc_proto, "constructor", enc_ctor)?;
    vm.set(g, "TextEncoder", enc_ctor)?;

    let dec_ctor = vm.create_constructor("TextDecoder", 0, |vm, this, args| {
        let label = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| "utf-8".to_string());
        let enc = encoding_rs::Encoding::for_label(label.trim().as_bytes()).ok_or_else(|| {
            vm.create_error(
                ErrorKind::RangeError,
                &format!("Unsupported encoding '{label}'"),
                None,
            )
        })?;
        vm.set_str(this, "encoding", &enc.name().to_ascii_lowercase())?;
        Ok(this)
    })?;
    let dec_proto = vm.create_object();
    vm.set_method(dec_proto, "decode", 0, |vm, this, args| {
        let Some(&buf) = args.first() else {
            return Ok(vm.string(""));
        };
        if buf.is_undefined() {
            return Ok(vm.string(""));
        }
        let bytes = vm.extract_bytes(buf).ok_or_else(|| {
            vm.create_error(
                ErrorKind::TypeError,
                "TextDecoder.decode requires ArrayBuffer/TypedArray",
                None,
            )
        })?;
        let label = vm
            .get(this, "encoding")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "utf-8".to_string());
        let enc = encoding_rs::Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::UTF_8);
        let (cow, _, _) = enc.decode(&bytes);
        Ok(vm.string(&cow))
    })?;
    vm.set(dec_ctor, "prototype", dec_proto)?;
    vm.set(dec_proto, "constructor", dec_ctor)?;
    vm.set(g, "TextDecoder", dec_ctor)?;

    vm.set(enc_ctor, "prototype", enc_proto)?;
    vm.set(enc_proto, "constructor", enc_ctor)?;
    vm.set(g, "TextEncoder", enc_ctor)?;

    build_buffer_module_exports(vm, g, buf_ctor)
}

fn build_buffer_module_exports(
    vm: &JsVm,
    g: JsValue,
    buf_ctor: JsValue,
) -> Result<JsValue, JsValue> {
    let mod_obj = vm.create_object();
    vm.set(mod_obj, "Buffer", buf_ctor)?;
    vm.set(mod_obj, "SlowBuffer", buf_ctor)?;
    vm.set(mod_obj, "constants", vm.create_object())?;
    vm.set(mod_obj, "kMaxLength", vm.number((i32::MAX as u32) as f64))?;
    if let Ok(btoa_fn) = vm.get(g, "btoa") {
        let _ = vm.set(mod_obj, "btoa", btoa_fn);
    }
    if let Ok(atob_fn) = vm.get(g, "atob") {
        let _ = vm.set(mod_obj, "atob", atob_fn);
    }
    if let Ok(blob_ctor) = vm.get(g, "Blob") {
        if !blob_ctor.is_undefined() {
            let _ = vm.set(mod_obj, "Blob", blob_ctor);
        }
    }
    if let Ok(file_ctor) = vm.get(g, "File") {
        if !file_ctor.is_undefined() {
            let _ = vm.set(mod_obj, "File", file_ctor);
        }
    }
    vm.set_method(mod_obj, "resolveObjectURL", 1, |vm, _, args| {
        let Some(&id_val) = args.first() else {
            return Ok(vm.undefined());
        };
        if id_val.is_undefined() || id_val.is_null() {
            return Ok(vm.undefined());
        }
        let s = vm.to_utf8(id_val)?;
        Ok(crate::url::resolve_object_url(vm, &s).unwrap_or_else(|| vm.undefined()))
    })?;
    Ok(mod_obj)
}

fn read_byte_array(vm: &JsVm, arr: JsValue) -> Result<Vec<u8>, JsValue> {
    let len = vm.array_len(arr).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let elem = vm.get_index(arr, i as u32)?;
        let n = elem.as_f64().unwrap_or(0.0) as i64;
        out.push((n & 0xff) as u8);
    }
    Ok(out)
}

fn find_in_buffer(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<isize, JsValue> {
    let hay = vm
        .extract_bytes(this)
        .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Not a Buffer", None))?;
    let Some(&val) = args.first() else {
        return Ok(-1);
    };
    let offset = args
        .get(1)
        .and_then(|v| v.as_f64())
        .map_or(0, |n| n.max(0.0) as usize);
    if offset >= hay.len() {
        return Ok(-1);
    }
    let needle = if val.is_number() {
        vec![(val.as_f64().unwrap_or(0.0) as i64 & 0xff) as u8]
    } else if val.is_string() {
        let enc = args
            .get(2)
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| "utf8".to_string());
        decode_string_to_bytes(&vm.to_utf8(val)?, &enc)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?
    } else if let Some(b) = vm.extract_bytes(val) {
        b
    } else {
        return Ok(-1);
    };
    if needle.is_empty() {
        return Ok(offset as isize);
    }
    Ok(hay[offset..]
        .windows(needle.len())
        .position(|w| w == needle.as_slice())
        .map_or(-1, |pos| (offset + pos) as isize))
}

fn install_endian_helpers(vm: &JsVm, proto: JsValue) -> Result<(), JsValue> {
    vm.set_method(proto, "readUInt8", 0, |vm, this, args| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let off = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        let b = *bytes
            .get(off)
            .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "Offset out of range", None))?;
        Ok(vm.int32(i32::from(b)))
    })?;
    vm.set_method(proto, "readUInt16BE", 0, |vm, this, args| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let off = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        let s = bytes
            .get(off..off + 2)
            .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "Offset out of range", None))?;
        Ok(vm.int32(i32::from(u16::from_be_bytes([s[0], s[1]]))))
    })?;
    vm.set_method(proto, "readUInt16LE", 0, |vm, this, args| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let off = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        let s = bytes
            .get(off..off + 2)
            .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "Offset out of range", None))?;
        Ok(vm.int32(i32::from(u16::from_le_bytes([s[0], s[1]]))))
    })?;
    vm.set_method(proto, "readUInt32BE", 0, |vm, this, args| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let off = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        let s = bytes
            .get(off..off + 4)
            .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "Offset out of range", None))?;
        Ok(vm.number(f64::from(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))))
    })?;
    vm.set_method(proto, "readUInt32LE", 0, |vm, this, args| {
        let bytes = vm.extract_bytes(this).unwrap_or_default();
        let off = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        let s = bytes
            .get(off..off + 4)
            .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "Offset out of range", None))?;
        Ok(vm.number(f64::from(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))))
    })?;
    vm.set_method(proto, "writeUInt8", 1, |vm, this, args| {
        let val = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u8;
        let off = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        if !vm.write_bytes(this, off, &[val]) {
            return vm.throw_range_error("Offset out of range");
        }
        Ok(vm.int32((off + 1) as i32))
    })?;
    vm.set_method(proto, "writeUInt32BE", 1, |vm, this, args| {
        let val = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
        let off = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        if !vm.write_bytes(this, off, &val.to_be_bytes()) {
            return vm.throw_range_error("Offset out of range");
        }
        Ok(vm.int32((off + 4) as i32))
    })?;
    vm.set_method(proto, "writeUInt32LE", 1, |vm, this, args| {
        let val = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
        let off = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as usize);
        if !vm.write_bytes(this, off, &val.to_le_bytes()) {
            return vm.throw_range_error("Offset out of range");
        }
        Ok(vm.int32((off + 4) as i32))
    })?;
    Ok(())
}
