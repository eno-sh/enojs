use crate::buffer::{decode_string_to_bytes, encode_bytes};
use brotli::enc::BrotliEncoderParams;
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsValue, JsVm};
use flate2::Compression;
use flate2::read::{DeflateDecoder, DeflateEncoder, GzDecoder, GzEncoder, ZlibDecoder, ZlibEncoder};
use flate2::write as flate_write;
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use openssl::symm::{Cipher, Crypter, Mode};
use rand::RngCore;
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::rc::Rc;

enum Hasher {
    OpenSsl(openssl::hash::Hasher),
}

struct HmacState {
    md: openssl::hash::MessageDigest,
    block_size: usize,
    key_block: Vec<u8>,
    inner: openssl::hash::Hasher,
}

impl HmacState {
    fn new(alg: &str, key: &[u8]) -> Result<Self, String> {
        let (md, block_size) = match alg {
            "md5" => (openssl::hash::MessageDigest::md5(), 64),
            "sha1" => (openssl::hash::MessageDigest::sha1(), 64),
            "sha256" | "sha-256" => (openssl::hash::MessageDigest::sha256(), 64),
            "sha384" | "sha-384" => (openssl::hash::MessageDigest::sha384(), 128),
            "sha512" | "sha-512" => (openssl::hash::MessageDigest::sha512(), 128),
            _ => return Err(format!("Digest method not supported: {alg}")),
        };
        let mut key_block = vec![0u8; block_size];
        if key.len() > block_size {
            let hashed = openssl::hash::hash(md, key).map_err(|e| e.to_string())?;
            key_block[..hashed.len()].copy_from_slice(&hashed);
        } else {
            key_block[..key.len()].copy_from_slice(key);
        }
        let mut ipad = vec![0u8; block_size];
        for i in 0..block_size {
            ipad[i] = key_block[i] ^ 0x36;
        }
        let mut inner = openssl::hash::Hasher::new(md).map_err(|e| e.to_string())?;
        inner.update(&ipad).map_err(|e| e.to_string())?;
        Ok(Self {
            md,
            block_size,
            key_block,
            inner,
        })
    }

    fn update(&mut self, data: &[u8]) {
        let _ = self.inner.update(data);
    }

    fn finish(mut self) -> Vec<u8> {
        let inner_digest = self.inner.finish().map(|d| d.to_vec()).unwrap_or_default();
        let mut opad = vec![0u8; self.block_size];
        for i in 0..self.block_size {
            opad[i] = self.key_block[i] ^ 0x5c;
        }
        let Ok(mut outer) = openssl::hash::Hasher::new(self.md) else {
            return Vec::new();
        };
        let _ = outer.update(&opad);
        let _ = outer.update(&inner_digest);
        outer.finish().map(|d| d.to_vec()).unwrap_or_default()
    }
}

fn to_bytes_arg(vm: &JsVm, val: JsValue, enc: Option<&str>) -> Result<Vec<u8>, JsValue> {
    if let Some(b) = vm.extract_bytes(val) {
        return Ok(b);
    }
    let s = vm.to_utf8(val)?;
    decode_string_to_bytes(&s, enc.unwrap_or("utf8"))
        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))
}

fn buffer_from_vec(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    crate::buffer::make_buffer_fast(vm, bytes)
}

fn make_hasher(vm: &JsVm, alg: &str) -> Result<Hasher, JsValue> {
    let md = match alg.to_ascii_lowercase().as_str() {
        "md5" => openssl::hash::MessageDigest::md5(),
        "sha1" => openssl::hash::MessageDigest::sha1(),
        "sha256" | "sha-256" => openssl::hash::MessageDigest::sha256(),
        "sha384" | "sha-384" => openssl::hash::MessageDigest::sha384(),
        "sha512" | "sha-512" => openssl::hash::MessageDigest::sha512(),
        _ => return vm.throw_error(&format!("Digest method not supported: {alg}")),
    };
    let h = openssl::hash::Hasher::new(md)
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    Ok(Hasher::OpenSsl(h))
}

fn update_hasher(h: &mut Hasher, bytes: &[u8]) {
    let Hasher::OpenSsl(inner) = h;
    let _ = inner.update(bytes);
}

fn finish_hasher(h: Hasher) -> Vec<u8> {
    let Hasher::OpenSsl(mut inner) = h;
    inner.finish().map(|d| d.to_vec()).unwrap_or_default()
}

pub fn register_crypto(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "randomUUID", 0, |vm, _, _| {
        Ok(vm.string(&uuid::Uuid::new_v4().to_string()))
    })?;

    vm.set_method(obj, "randomBytes", 1, |vm, _, args| {
        let len = args
            .first()
            .and_then(|v| v.as_f64())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "size must be a number", None))?;
        if len < 0.0 {
            return vm.throw_range_error("size must be non-negative");
        }
        let mut buf = vec![0u8; len as usize];
        rand::rng().fill_bytes(&mut buf);
        let js_buf = buffer_from_vec(vm, &buf)?;
        if let Some(&cb) = args.get(1) {
            if cb.is_function() {
                let _ = vm.call(cb, vm.undefined(), &[vm.null(), js_buf]);
                return Ok(vm.undefined());
            }
        }
        Ok(js_buf)
    })?;

    vm.set_method(obj, "randomFillSync", 1, |vm, _, args| {
        let Some(&target) = args.first() else {
            return vm.throw_type_error("randomFillSync requires a buffer");
        };
        let existing = vm
            .extract_bytes(target)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected TypedArray/Buffer", None))?;
        let off = args.get(1).and_then(|v| v.as_f64()).map_or(0, |n| n.max(0.0) as usize);
        let len = args
            .get(2)
            .and_then(|v| v.as_f64())
            .map_or(existing.len().saturating_sub(off), |n| n.max(0.0) as usize);
        if off + len > existing.len() {
            return vm.throw_range_error("Offset/size out of range");
        }
        let mut rnd = vec![0u8; len];
        rand::rng().fill_bytes(&mut rnd);
        vm.write_bytes(target, off, &rnd);
        Ok(target)
    })?;

    vm.set_method(obj, "randomInt", 1, |vm, _, args| {
        use rand::Rng;
        let (min, max) = match args.len() {
            1 => (0i64, args[0].as_f64().unwrap_or(0.0) as i64),
            _ => (
                args[0].as_f64().unwrap_or(0.0) as i64,
                args[1].as_f64().unwrap_or(0.0) as i64,
            ),
        };
        if min >= max {
            return vm.throw_range_error("max must be greater than min");
        }
        let val = rand::rng().random_range(min..max);
        Ok(vm.number(val as f64))
    })?;

    vm.set_method(obj, "timingSafeEqual", 2, |vm, _, args| {
        let a = args
            .first()
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected Buffer", None))?;
        let b = args
            .get(1)
            .and_then(|v| vm.extract_bytes(*v))
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected Buffer", None))?;
        if a.len() != b.len() {
            return vm.throw_range_error("Input buffers must have the same byte length");
        }
        let mut diff: u8 = 0;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        Ok(vm.bool(diff == 0))
    })?;

    vm.set_method(obj, "getHashes", 0, |vm, _, _| {
        let names = ["md5", "sha1", "sha256", "sha384", "sha512"];
        Ok(vm.create_array(&names.into_iter().map(|s| vm.string(s)).collect::<Vec<_>>()))
    })?;

    vm.set_method(obj, "createHash", 1, |vm, _, args| {
        let alg = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let hasher = make_hasher(vm, &alg)?;
        let state = Rc::new(RefCell::new(Some(hasher)));
        let h_obj = vm.create_object();

        let s_up = state.clone();
        vm.set_method(h_obj, "update", 1, move |vm, this, args| {
            let Some(&data_val) = args.first() else {
                return Ok(this);
            };
            let enc = args.get(1).and_then(|v| v.as_string());
            let bytes = to_bytes_arg(vm, data_val, enc.as_deref())?;
            let mut st = s_up.borrow_mut();
            let Some(h) = st.as_mut() else {
                return vm.throw_error("Digest already called");
            };
            update_hasher(h, &bytes);
            Ok(this)
        })?;

        let s_dig = state;
        vm.set_method(h_obj, "digest", 0, move |vm, _, args| {
            let h = s_dig
                .borrow_mut()
                .take()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Digest already called", None))?;
            let raw = finish_hasher(h);
            if let Some(enc) = args.first().filter(|v| !v.is_undefined()).and_then(|v| v.as_string()) {
                if enc.eq_ignore_ascii_case("buffer") {
                    return buffer_from_vec(vm, &raw);
                }
                let text = encode_bytes(&raw, &enc)
                    .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
                return Ok(vm.string(&text));
            }
            buffer_from_vec(vm, &raw)
        })?;
        Ok(h_obj)
    })?;

    vm.set_method(obj, "hash", 2, |vm, _, args| {
        let alg = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let data = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let bytes = to_bytes_arg(vm, data, None)?;
        let mut h = make_hasher(vm, &alg)?;
        update_hasher(&mut h, &bytes);
        let raw = finish_hasher(h);
        let enc = args
            .get(2)
            .filter(|v| !v.is_undefined())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "hex".to_string());
        if enc == "buffer" {
            return buffer_from_vec(vm, &raw);
        }
        let text = encode_bytes(&raw, &enc)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        Ok(vm.string(&text))
    })?;

    vm.set_method(obj, "createHmac", 2, |vm, _, args| {
        let alg = vm
            .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
            .to_ascii_lowercase();
        let key = to_bytes_arg(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined), None)?;
        let mac = HmacState::new(&alg, &key)
            .map_err(|msg| vm.create_error(ErrorKind::Error, &msg, None))?;
        let state = Rc::new(RefCell::new(Some(mac)));
        let h_obj = vm.create_object();
        let s_up = state.clone();
        vm.set_method(h_obj, "update", 1, move |vm, this, args| {
            let Some(&data_val) = args.first() else {
                return Ok(this);
            };
            let enc = args.get(1).and_then(|v| v.as_string());
            let bytes = to_bytes_arg(vm, data_val, enc.as_deref())?;
            let mut st = s_up.borrow_mut();
            let Some(h) = st.as_mut() else {
                return vm.throw_error("Digest already called");
            };
            h.update(&bytes);
            Ok(this)
        })?;
        let s_dig = state;
        vm.set_method(h_obj, "digest", 0, move |vm, _, args| {
            let h = s_dig
                .borrow_mut()
                .take()
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "Digest already called", None))?;
            let raw = h.finish();
            if let Some(enc) = args.first().filter(|v| !v.is_undefined()).and_then(|v| v.as_string()) {
                if enc.eq_ignore_ascii_case("buffer") {
                    return buffer_from_vec(vm, &raw);
                }
                let text = encode_bytes(&raw, &enc)
                    .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
                return Ok(vm.string(&text));
            }
            buffer_from_vec(vm, &raw)
        })?;
        Ok(h_obj)
    })?;

    vm.set_method(obj, "pbkdf2Sync", 5, |vm, _, args| {
        let pass = to_bytes_arg(vm, args[0], None)?;
        let salt = to_bytes_arg(vm, args[1], None)?;
        let iter = args[2].as_f64().unwrap_or(1.0).max(1.0) as usize;
        let keylen = args[3].as_f64().unwrap_or(0.0).max(0.0) as usize;
        let alg = vm.to_utf8(args[4])?.to_ascii_lowercase();
        let md = match alg.as_str() {
            "sha1" => openssl::hash::MessageDigest::sha1(),
            "sha256" => openssl::hash::MessageDigest::sha256(),
            "sha384" => openssl::hash::MessageDigest::sha384(),
            "sha512" => openssl::hash::MessageDigest::sha512(),
            _ => return vm.throw_type_error(&format!("Unsupported digest {alg}")),
        };
        let mut out = vec![0u8; keylen];
        openssl::pkcs5::pbkdf2_hmac(&pass, &salt, iter, md, &mut out)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        buffer_from_vec(vm, &out)
    })?;

    vm.set_method(obj, "hkdfSync", 5, |vm, _, args| {
        let alg = vm.to_utf8(args[0])?.to_ascii_lowercase();
        let ikm = to_bytes_arg(vm, args[1], None)?;
        let salt = to_bytes_arg(vm, args[2], None)?;
        let info = to_bytes_arg(vm, args[3], None)?;
        let keylen = args[4].as_f64().unwrap_or(0.0).max(0.0) as usize;
        let out = derive_hkdf(&alg, &ikm, &salt, &info, keylen)
            .map_err(|e| vm.create_error(ErrorKind::RangeError, &e, None))?;
        buffer_from_vec(vm, &out)
    })?;

    vm.set_method(obj, "createCipheriv", 3, |vm, _, args| build_cipher(vm, args, Mode::Encrypt))?;
    vm.set_method(obj, "createDecipheriv", 3, |vm, _, args| build_cipher(vm, args, Mode::Decrypt))?;

    // WebCrypto object + global `crypto`
    let webcrypto = vm.create_object();
    vm.set(webcrypto, "randomUUID", vm.get(obj, "randomUUID")?)?;
    vm.set_method(webcrypto, "getRandomValues", 1, |vm, _, args| {
        let Some(&ta) = args.first() else {
            return vm.throw_type_error("getRandomValues requires TypedArray");
        };
        let bytes = vm
            .extract_bytes(ta)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected TypedArray", None))?;
        let mut rnd = vec![0u8; bytes.len()];
        rand::rng().fill_bytes(&mut rnd);
        vm.write_bytes(ta, 0, &rnd);
        Ok(ta)
    })?;
    let subtle = vm.create_object();
    vm.set_method(subtle, "digest", 2, |vm, _, args| {
        let alg_str = subtle_alg_name(vm, args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let data = to_bytes_arg(vm, args[1], None)?;
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        spawn_promise(vm, &host, async move {
            let out = subtle_digest_bytes(&alg_str, &data).map_err(|e| (None, e))?;
            Ok(Box::new(move |vm: &JsVm| vm.create_array_buffer(&out)) as _)
        })
    })?;

    #[derive(Clone)]
    struct SubtleKey {
        alg: String,
        hash: Option<String>,
        raw: Vec<u8>,
        extractable: bool,
        usages: Vec<String>,
    }

    let key_store: Rc<RefCell<std::collections::HashMap<u64, SubtleKey>>> =
        Rc::new(RefCell::new(std::collections::HashMap::new()));
    let next_key_id = Rc::new(std::cell::Cell::new(1u64));

    let wrap_crypto_key = {
        let ks = key_store.clone();
        let nkid = next_key_id.clone();
        move |vm: &JsVm, key: SubtleKey| -> Result<JsValue, JsValue> {
            let id = nkid.get();
            nkid.set(id + 1);
            let obj = vm.create_object();
            vm.set_str(obj, "type", "secret")?;
            vm.set(obj, "extractable", vm.bool(key.extractable))?;
            let alg_obj = vm.create_object();
            vm.set_str(alg_obj, "name", &key.alg)?;
            if key.alg.starts_with("AES") {
                vm.set(alg_obj, "length", vm.int32((key.raw.len() * 8) as i32))?;
            }
            if let Some(ref h) = key.hash {
                let h_obj = vm.create_object();
                vm.set_str(h_obj, "name", h)?;
                vm.set(alg_obj, "hash", h_obj)?;
            }
            vm.set(obj, "algorithm", alg_obj)?;
            let usage_vals: Vec<JsValue> = key.usages.iter().map(|u| vm.string(u)).collect();
            vm.set(obj, "usages", vm.create_array(&usage_vals))?;
            vm.set(obj, "__enoCryptoKeyId", vm.number(id as f64))?;
            ks.borrow_mut().insert(id, key);
            Ok(obj)
        }
    };

    let unwrap_crypto_key = |vm: &JsVm,
                             ks: &Rc<RefCell<std::collections::HashMap<u64, SubtleKey>>>,
                             val: JsValue|
     -> Result<SubtleKey, JsValue> {
        let id = vm
            .get(val, "__enoCryptoKeyId")
            .ok()
            .and_then(|v| v.as_f64())
            .map(|n| n as u64)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Invalid CryptoKey", None))?;
        ks.borrow()
            .get(&id)
            .cloned()
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Unknown CryptoKey", None))
    };

    let wrap_gen = wrap_crypto_key.clone();
    vm.set_method(subtle, "generateKey", 3, move |vm, _, args| {
        let alg_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let name = subtle_alg_name(vm, alg_val)?.to_ascii_uppercase();
        let bit_len = if alg_val.is_object_like() {
            vm.get(alg_val, "length").ok().and_then(|v| v.as_f64()).map(|n| n as usize)
        } else {
            None
        };
        let hash = if name == "HMAC" {
            Some(subtle_nested_hash(vm, alg_val)?)
        } else {
            None
        };
        let byte_len = match name.as_str() {
            "AES-GCM" | "AES-CBC" | "AES-CTR" => match bit_len.unwrap_or(256) {
                128 => 16,
                192 => 24,
                256 => 32,
                other => return vm.throw_type_error(&format!("Unsupported AES key length {other}")),
            },
            "HMAC" => {
                let default_bits = match hash.as_deref() {
                    Some("SHA-1") => 512,
                    Some("SHA-256") => 512,
                    Some("SHA-384") => 1024,
                    Some("SHA-512") => 1024,
                    _ => 512,
                };
                bit_len.unwrap_or(default_bits).div_ceil(8)
            }
            other => return vm.throw_type_error(&format!("Unsupported generateKey algorithm {other}")),
        };
        let extractable = args.get(1).is_some_and(|v| v.to_bool());
        let usages = read_string_array(vm, args.get(2).copied());
        let mut raw = vec![0u8; byte_len];
        rand::rng().fill_bytes(&mut raw);
        let key_obj = wrap_gen(
            vm,
            SubtleKey {
                alg: name,
                hash,
                raw,
                extractable,
                usages,
            },
        )?;
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let _ = cap.resolve(vm, key_obj);
        Ok(p)
    })?;

    let wrap_imp = wrap_crypto_key;
    vm.set_method(subtle, "importKey", 5, move |vm, _, args| {
        let fmt = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let key_data_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let alg_val = args.get(2).copied().unwrap_or_else(JsValue::undefined);
        let name = subtle_alg_name(vm, alg_val)?.to_ascii_uppercase();
        let hash = if name == "HMAC" {
            Some(subtle_nested_hash(vm, alg_val)?)
        } else {
            None
        };
        let raw = match fmt.as_str() {
            "raw" => to_bytes_arg(vm, key_data_val, None)?,
            "jwk" => {
                let k_str = vm
                    .get(key_data_val, "k")
                    .ok()
                    .and_then(|v| v.as_string())
                    .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "JWK missing 'k'", None))?;
                decode_string_to_bytes(&k_str, "base64url")
                    .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?
            }
            other => return vm.throw_type_error(&format!("Unsupported key format {other}")),
        };
        let extractable = args.get(3).is_some_and(|v| v.to_bool());
        let usages = read_string_array(vm, args.get(4).copied());
        let key_obj = wrap_imp(
            vm,
            SubtleKey {
                alg: name,
                hash,
                raw,
                extractable,
                usages,
            },
        )?;
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let _ = cap.resolve(vm, key_obj);
        Ok(p)
    })?;

    let ks_exp = key_store.clone();
    vm.set_method(subtle, "exportKey", 2, move |vm, _, args| {
        let fmt = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let key = unwrap_crypto_key(vm, &ks_exp, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        if !key.extractable {
            return vm.throw_type_error("Key is not extractable");
        }
        let val = match fmt.as_str() {
            "raw" => vm.create_array_buffer(&key.raw)?,
            "jwk" => {
                let jwk = vm.create_object();
                vm.set_str(jwk, "kty", "oct")?;
                let k = encode_bytes(&key.raw, "base64url")
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
                vm.set_str(jwk, "k", &k)?;
                vm.set(jwk, "ext", vm.bool(key.extractable))?;
                jwk
            }
            other => return vm.throw_type_error(&format!("Unsupported export format {other}")),
        };
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let _ = cap.resolve(vm, val);
        Ok(p)
    })?;

    for &is_encrypt in &[true, false] {
        let method_name = if is_encrypt { "encrypt" } else { "decrypt" };
        let ks_enc = key_store.clone();
        vm.set_method(subtle, method_name, 3, move |vm, _, args| {
            let alg_val = args.first().copied().unwrap_or_else(JsValue::undefined);
            let name = subtle_alg_name(vm, alg_val)?.to_ascii_uppercase();
            let key = unwrap_crypto_key(
                vm,
                &ks_enc,
                args.get(1).copied().unwrap_or_else(JsValue::undefined),
            )?;
            let data = to_bytes_arg(vm, args.get(2).copied().unwrap_or_else(JsValue::undefined), None)?;
            let iv = if alg_val.is_object_like() {
                vm.get(alg_val, "iv")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .map(|v| to_bytes_arg(vm, v, None))
                    .transpose()?
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let aad = if alg_val.is_object_like() {
                vm.get(alg_val, "additionalData")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .map(|v| to_bytes_arg(vm, v, None))
                    .transpose()?
            } else {
                None
            };
            let tag_bytes = if alg_val.is_object_like() {
                vm.get(alg_val, "tagLength")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .map_or(16usize, |bits| ((bits as usize) / 8).clamp(4, 16))
            } else {
                16usize
            };
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            spawn_promise(vm, &host, async move {
                let out = subtle_cipher_op(
                    &name,
                    is_encrypt,
                    &key.raw,
                    &iv,
                    aad.as_deref(),
                    tag_bytes,
                    &data,
                )
                .map_err(|e| (None, e))?;
                Ok(Box::new(move |vm: &JsVm| vm.create_array_buffer(&out)) as _)
            })
        })?;
    }

    let ks_sign = key_store.clone();
    vm.set_method(subtle, "sign", 3, move |vm, _, args| {
        let alg_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let name = subtle_alg_name(vm, alg_val)?.to_ascii_uppercase();
        let key = unwrap_crypto_key(
            vm,
            &ks_sign,
            args.get(1).copied().unwrap_or_else(JsValue::undefined),
        )?;
        let data = to_bytes_arg(vm, args.get(2).copied().unwrap_or_else(JsValue::undefined), None)?;
        if name != "HMAC" {
            return vm.throw_type_error(&format!("Unsupported sign algorithm {name}"));
        }
        let hash = key
            .hash
            .as_deref()
            .unwrap_or("SHA-256")
            .to_ascii_lowercase()
            .replace('-', "");
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        spawn_promise(vm, &host, async move {
            let mac = hmac_bytes(&hash, &key.raw, &data).map_err(|e| (None, e))?;
            Ok(Box::new(move |vm: &JsVm| vm.create_array_buffer(&mac)) as _)
        })
    })?;

    let ks_verify = key_store;
    vm.set_method(subtle, "verify", 4, move |vm, _, args| {
        let alg_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let name = subtle_alg_name(vm, alg_val)?.to_ascii_uppercase();
        let key = unwrap_crypto_key(
            vm,
            &ks_verify,
            args.get(1).copied().unwrap_or_else(JsValue::undefined),
        )?;
        let sig = to_bytes_arg(vm, args.get(2).copied().unwrap_or_else(JsValue::undefined), None)?;
        let data = to_bytes_arg(vm, args.get(3).copied().unwrap_or_else(JsValue::undefined), None)?;
        if name != "HMAC" {
            return vm.throw_type_error(&format!("Unsupported verify algorithm {name}"));
        }
        let hash = key
            .hash
            .as_deref()
            .unwrap_or("SHA-256")
            .to_ascii_lowercase()
            .replace('-', "");
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        spawn_promise(vm, &host, async move {
            let expected = hmac_bytes(&hash, &key.raw, &data).map_err(|e| (None, e))?;
            let valid = expected.len() == sig.len()
                && expected.iter().zip(sig.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
            Ok(Box::new(move |vm: &JsVm| Ok(vm.bool(valid))) as _)
        })
    })?;
    vm.set(webcrypto, "subtle", subtle)?;
    vm.set(obj, "getRandomValues", vm.get(webcrypto, "getRandomValues")?)?;
    vm.set(obj, "subtle", subtle)?;
    vm.set(obj, "webcrypto", webcrypto)?;
    let x509_ctor = vm.create_constructor("X509Certificate", 1, |vm, this, _| {
        vm.set_str(this, "subject", "")?;
        vm.set_str(this, "issuer", "")?;
        vm.set_str(this, "subjectAltName", "")?;
        Ok(this)
    })?;
    vm.set(obj, "X509Certificate", x509_ctor)?;
    vm.set(vm.global(), "crypto", webcrypto)?;

    Ok(obj)
}

fn build_cipher(vm: &JsVm, args: &[JsValue], mode: Mode) -> Result<JsValue, JsValue> {
    let alg = vm.to_utf8(args[0])?.to_ascii_lowercase();
    let key = to_bytes_arg(vm, args[1], None)?;
    let iv = to_bytes_arg(vm, args[2], None)?;

    let (cipher, is_gcm) = match alg.as_str() {
        "aes-128-cbc" => (Cipher::aes_128_cbc(), false),
        "aes-256-cbc" => (Cipher::aes_256_cbc(), false),
        "aes-128-gcm" => (Cipher::aes_128_gcm(), true),
        "aes-256-gcm" => (Cipher::aes_256_gcm(), true),
        _ => return vm.throw_error(&format!("Unsupported cipher algorithm '{alg}'")),
    };

    let crypter = Crypter::new(cipher, mode, &key, Some(&iv))
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    let state = Rc::new(RefCell::new((crypter, Vec::<u8>::new(), cipher.block_size())));
    let obj = vm.create_object();

    if is_gcm {
        let s_tag = state.clone();
        vm.set_method(obj, "getAuthTag", 0, move |vm, _, _| {
            let mut tag = [0u8; 16];
            s_tag
                .borrow_mut()
                .0
                .get_tag(&mut tag)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            buffer_from_vec(vm, &tag)
        })?;
        let s_set_tag = state.clone();
        vm.set_method(obj, "setAuthTag", 1, move |vm, this, args| {
            let tag = to_bytes_arg(vm, args[0], None)?;
            s_set_tag
                .borrow_mut()
                .0
                .set_tag(&tag)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            Ok(this)
        })?;
        let s_aad = state.clone();
        vm.set_method(obj, "setAAD", 1, move |vm, this, args| {
            let aad = to_bytes_arg(vm, args[0], None)?;
            s_aad
                .borrow_mut()
                .0
                .aad_update(&aad)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            Ok(this)
        })?;
    }

    let s_up = state.clone();
    vm.set_method(obj, "update", 1, move |vm, _, args| {
        let in_enc = args.get(1).and_then(|v| v.as_string());
        let input = to_bytes_arg(vm, args[0], in_enc.as_deref())?;
        let mut st = s_up.borrow_mut();
        let blk = st.2;
        let mut out = vec![0u8; input.len() + blk];
        let count = st
            .0
            .update(&input, &mut out)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        out.truncate(count);
        if let Some(out_enc) = args.get(2).filter(|v| !v.is_undefined()).and_then(|v| v.as_string()) {
            let s = encode_bytes(&out, &out_enc)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            return Ok(vm.string(&s));
        }
        buffer_from_vec(vm, &out)
    })?;

    let s_fin = state;
    vm.set_method(obj, "final", 0, move |vm, _, args| {
        let mut st = s_fin.borrow_mut();
        let blk = st.2;
        let mut out = vec![0u8; blk * 2];
        let count = st
            .0
            .finalize(&mut out)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        out.truncate(count);
        if let Some(out_enc) = args.first().filter(|v| !v.is_undefined()).and_then(|v| v.as_string()) {
            let s = encode_bytes(&out, &out_enc)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            return Ok(vm.string(&s));
        }
        buffer_from_vec(vm, &out)
    })?;

    Ok(obj)
}

pub fn register_zlib(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    #[derive(Clone, Copy)]
    enum ZlibKind {
        Gzip,
        Gunzip,
        Deflate,
        Inflate,
        DeflateRaw,
        InflateRaw,
        BrotliCompress,
        BrotliDecompress,
    }

    let ops: &[(&str, &str, ZlibKind)] = &[
        ("gzipSync", "gzip", ZlibKind::Gzip),
        ("gunzipSync", "gunzip", ZlibKind::Gunzip),
        ("deflateSync", "deflate", ZlibKind::Deflate),
        ("inflateSync", "inflate", ZlibKind::Inflate),
        ("deflateRawSync", "deflateRaw", ZlibKind::DeflateRaw),
        ("inflateRawSync", "inflateRaw", ZlibKind::InflateRaw),
        ("brotliCompressSync", "brotliCompress", ZlibKind::BrotliCompress),
        ("brotliDecompressSync", "brotliDecompress", ZlibKind::BrotliDecompress),
    ];

    let run_op = |kind: ZlibKind, input: &[u8]| -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        match kind {
            ZlibKind::Gzip => GzEncoder::new(input, Compression::default())
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::Gunzip => GzDecoder::new(input)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::Deflate => ZlibEncoder::new(input, Compression::default())
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::Inflate => ZlibDecoder::new(input)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::DeflateRaw => DeflateEncoder::new(input, Compression::default())
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::InflateRaw => DeflateDecoder::new(input)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?,
            ZlibKind::BrotliCompress => {
                let params = BrotliEncoderParams::default();
                brotli::BrotliCompress(&mut std::io::Cursor::new(input), &mut out, &params)
                    .map_err(|e| e.to_string())?
            }
            ZlibKind::BrotliDecompress => {
                brotli::BrotliDecompress(&mut std::io::Cursor::new(input), &mut out)
                    .map_err(|e| e.to_string())?;
                0
            }
        };
        Ok(out)
    };

    for &(sync_name, async_name, kind) in ops {
        vm.set_method(obj, sync_name, 1, move |vm, _, args| {
            let input = to_bytes_arg(vm, args[0], None)?;
            let out = run_op(kind, &input)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
            buffer_from_vec(vm, &out)
        })?;

        vm.set_method(obj, async_name, 2, move |vm, _, args| {
            let input = to_bytes_arg(vm, args[0], None)?;
            let cb = if args.last().is_some_and(|v| v.is_function()) {
                args.last().copied().unwrap().root()
            } else {
                return vm.throw_type_error("Callback must be a function");
            };
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let h = host.alloc_handle(true);
            let vm_c = vm.clone();
            let host_c = host.clone();
            host.spawn_local(Box::pin(async move {
                let res = tokio::task::spawn_blocking(move || run_op(kind, &input)).await;
                host_c.release_handle(h);
                match res {
                    Ok(Ok(bytes)) => {
                        if let Ok(js_buf) = buffer_from_vec(&vm_c, &bytes) {
                            let _ = vm_c.call(cb.value(), vm_c.undefined(), &[vm_c.null(), js_buf]);
                        }
                    }
                    Ok(Err(e)) => {
                        let err = vm_c.create_error(ErrorKind::Error, &e, None);
                        let _ = vm_c.call(cb.value(), vm_c.undefined(), &[err]);
                    }
                    Err(e) => {
                        let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                        let _ = vm_c.call(cb.value(), vm_c.undefined(), &[err]);
                    }
                }
                vm_c.drain_microtasks();
            }));
            Ok(vm.undefined())
        })?;
    }

    let pass_ctor = crate::stream_net_http::ensure_stream_ctors(vm)?.3;
    for (name, format, compress) in [
        ("createGzip", "gzip", true),
        ("createGunzip", "gzip", false),
        ("createDeflate", "deflate", true),
        ("createInflate", "deflate", false),
        ("createDeflateRaw", "deflate-raw", true),
        ("createInflateRaw", "deflate-raw", false),
    ] {
        vm.set_method(obj, name, 0, move |vm, _, _| {
            let pipe = CompressionPipe::new(format, compress)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            let cell = Rc::new(RefCell::new(Some(pipe)));
            let transform = vm.create_object();

            let write_cell = cell.clone();
            vm.set_method(transform, "transform", 3, move |vm, _, args| {
                let chunk = args.first().copied().unwrap_or_else(JsValue::undefined);
                let encoding = args.get(1).and_then(|value| value.as_string());
                let callback = args.get(2).copied().unwrap_or_else(JsValue::undefined);
                let callback_args = (|| -> Result<Vec<u8>, JsValue> {
                    let bytes = to_bytes_arg(vm, chunk, encoding.as_deref())?;
                    let mut state = write_cell.borrow_mut();
                    let Some(pipe) = state.as_mut() else {
                        return vm.throw_type_error("Compression stream already finished");
                    };
                    pipe.write_chunk(&bytes)
                        .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))
                })();
                match callback_args {
                    Ok(bytes) if bytes.is_empty() => {
                        let _ = vm.call(callback, vm.undefined(), &[vm.null()]);
                    }
                    Ok(bytes) => {
                        let output = buffer_from_vec(vm, &bytes)?;
                        let _ = vm.call(callback, vm.undefined(), &[vm.null(), output]);
                    }
                    Err(error) => {
                        let _ = vm.call(callback, vm.undefined(), &[error]);
                    }
                }
                Ok(vm.undefined())
            })?;

            let flush_cell = cell;
            vm.set_method(transform, "flush", 1, move |vm, _, args| {
                let callback = args.first().copied().unwrap_or_else(JsValue::undefined);
                let result = flush_cell
                    .borrow_mut()
                    .take()
                    .map(CompressionPipe::finish)
                    .unwrap_or_else(|| Ok(Vec::new()));
                match result {
                    Ok(bytes) if bytes.is_empty() => {
                        let _ = vm.call(callback, vm.undefined(), &[vm.null()]);
                    }
                    Ok(bytes) => {
                        let output = buffer_from_vec(vm, &bytes)?;
                        let _ = vm.call(callback, vm.undefined(), &[vm.null(), output]);
                    }
                    Err(error) => {
                        let err = vm.create_error(ErrorKind::Error, &error, None);
                        let _ = vm.call(callback, vm.undefined(), &[err]);
                    }
                }
                Ok(vm.undefined())
            })?;

            vm.construct(pass_ctor, &[transform])
        })?;
    }

    vm.set_method(obj, "crc32", 1, |vm, _, args| {
        let input = to_bytes_arg(vm, args[0], None)?;
        let initial = args.get(1).and_then(|v| v.as_f64()).map_or(0u32, |n| n as u32);
        let mut h = crc32fast::Hasher::new_with_initial(initial);
        h.update(&input);
        Ok(vm.number(f64::from(h.finalize())))
    })?;

    Ok(obj)
}

fn hmac_bytes(alg: &str, key: &[u8], data: &[u8]) -> Result<Vec<u8>, String> {
    macro_rules! run_hmac {
        ($ty:ty) => {{
            let mut mac = <Hmac<$ty> as Mac>::new_from_slice(key).map_err(|e| e.to_string())?;
            mac.update(data);
            Ok(mac.finalize().into_bytes().to_vec())
        }};
    }
    match alg {
        "sha1" => run_hmac!(Sha1),
        "sha256" => run_hmac!(Sha256),
        "sha384" => run_hmac!(Sha384),
        "sha512" => run_hmac!(Sha512),
        _ => Err(format!("Unsupported digest {alg}")),
    }
}

fn derive_hkdf(alg: &str, ikm: &[u8], salt: &[u8], info: &[u8], keylen: usize) -> Result<Vec<u8>, String> {
    let hash_len = match alg {
        "sha1" => 20,
        "sha256" => 32,
        "sha384" => 48,
        "sha512" => 64,
        _ => return Err(format!("Unsupported digest {alg}")),
    };
    if keylen > 255 * hash_len {
        return Err("Invalid HKDF output length".to_string());
    }
    let zero_salt = vec![0u8; hash_len];
    let effective_salt = if salt.is_empty() { &zero_salt[..] } else { salt };
    let prk = hmac_bytes(alg, effective_salt, ikm)?;
    let mut okm = Vec::with_capacity(keylen);
    let mut prev = Vec::new();
    let blocks = if keylen == 0 { 0 } else { keylen.div_ceil(hash_len) };
    for counter in 1..=blocks {
        let mut input = Vec::with_capacity(prev.len() + info.len() + 1);
        input.extend_from_slice(&prev);
        input.extend_from_slice(info);
        input.push(counter as u8);
        prev = hmac_bytes(alg, &prk, &input)?;
        let need = (keylen - okm.len()).min(hash_len);
        okm.extend_from_slice(&prev[..need]);
    }
    Ok(okm)
}

fn subtle_alg_name(vm: &JsVm, val: JsValue) -> Result<String, JsValue> {
    if val.is_string() {
        vm.to_utf8(val)
    } else if val.is_object_like() {
        vm.to_utf8(vm.get(val, "name")?)
    } else {
        vm.throw_type_error("Algorithm must be a string or object")
    }
}

fn subtle_nested_hash(vm: &JsVm, alg_val: JsValue) -> Result<String, JsValue> {
    if alg_val.is_object_like() {
        if let Ok(h) = vm.get(alg_val, "hash") {
            if !h.is_undefined() {
                return Ok(subtle_alg_name(vm, h)?.to_ascii_uppercase());
            }
        }
    }
    Ok("SHA-256".to_string())
}

fn read_string_array(vm: &JsVm, val: Option<JsValue>) -> Vec<String> {
    let Some(arr) = val.filter(|v| v.is_array()) else {
        return Vec::new();
    };
    let len = vm.array_len(arr).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if let Ok(item) = vm.get_index(arr, i as u32) {
            if let Some(s) = item.as_string() {
                out.push(s);
            }
        }
    }
    out
}

fn subtle_digest_bytes(alg: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    match alg.to_ascii_uppercase().as_str() {
        "SHA-1" => Ok(Sha1::digest(data).to_vec()),
        "SHA-256" => Ok(Sha256::digest(data).to_vec()),
        "SHA-384" => Ok(Sha384::digest(data).to_vec()),
        "SHA-512" => Ok(Sha512::digest(data).to_vec()),
        other => Err(format!("Unsupported digest algorithm {other}")),
    }
}

fn subtle_cipher_op(
    alg: &str,
    encrypt: bool,
    key: &[u8],
    iv: &[u8],
    aad: Option<&[u8]>,
    tag_bytes: usize,
    data: &[u8],
) -> Result<Vec<u8>, String> {
    match alg {
        "AES-GCM" => {
            let cipher = match key.len() {
                16 => Cipher::aes_128_gcm(),
                24 => Cipher::aes_192_gcm(),
                32 => Cipher::aes_256_gcm(),
                other => return Err(format!("Unsupported AES-GCM key byte length {other}")),
            };
            let mode = if encrypt { Mode::Encrypt } else { Mode::Decrypt };
            let mut c = Crypter::new(cipher, mode, key, Some(iv)).map_err(|e| e.to_string())?;
            if let Some(a) = aad {
                if !a.is_empty() {
                    c.aad_update(a).map_err(|e| e.to_string())?;
                }
            }
            if encrypt {
                let mut out = vec![0u8; data.len() + 16];
                let n = c.update(data, &mut out).map_err(|e| e.to_string())?;
                let m = c.finalize(&mut out[n..]).map_err(|e| e.to_string())?;
                out.truncate(n + m);
                let mut tag = vec![0u8; tag_bytes];
                c.get_tag(&mut tag).map_err(|e| e.to_string())?;
                out.extend_from_slice(&tag);
                Ok(out)
            } else {
                if data.len() < tag_bytes {
                    return Err("Ciphertext shorter than authentication tag".to_string());
                }
                let (ct, tag) = data.split_at(data.len() - tag_bytes);
                c.set_tag(tag).map_err(|e| e.to_string())?;
                let mut out = vec![0u8; ct.len() + 16];
                let n = c.update(ct, &mut out).map_err(|e| e.to_string())?;
                let m = c.finalize(&mut out[n..]).map_err(|e| e.to_string())?;
                out.truncate(n + m);
                Ok(out)
            }
        }
        "AES-CBC" => {
            let cipher = match key.len() {
                16 => Cipher::aes_128_cbc(),
                24 => Cipher::aes_192_cbc(),
                32 => Cipher::aes_256_cbc(),
                other => return Err(format!("Unsupported AES-CBC key byte length {other}")),
            };
            let mode = if encrypt { Mode::Encrypt } else { Mode::Decrypt };
            let mut c = Crypter::new(cipher, mode, key, Some(iv)).map_err(|e| e.to_string())?;
            c.pad(true);
            let mut out = vec![0u8; data.len() + 32];
            let n = c.update(data, &mut out).map_err(|e| e.to_string())?;
            let m = c.finalize(&mut out[n..]).map_err(|e| e.to_string())?;
            out.truncate(n + m);
            Ok(out)
        }
        other => Err(format!("Unsupported subtle cipher algorithm {other}")),
    }
}

enum CompressionPipe {
    GzEnc(flate_write::GzEncoder<Vec<u8>>),
    GzDec(flate_write::GzDecoder<Vec<u8>>),
    ZlibEnc(flate_write::ZlibEncoder<Vec<u8>>),
    ZlibDec(flate_write::ZlibDecoder<Vec<u8>>),
    RawEnc(flate_write::DeflateEncoder<Vec<u8>>),
    RawDec(flate_write::DeflateDecoder<Vec<u8>>),
}

impl CompressionPipe {
    fn new(format: &str, compress: bool) -> Result<Self, String> {
        match (format, compress) {
            ("gzip", true) => Ok(Self::GzEnc(flate_write::GzEncoder::new(
                Vec::new(),
                Compression::default(),
            ))),
            ("gzip", false) => Ok(Self::GzDec(flate_write::GzDecoder::new(Vec::new()))),
            ("deflate", true) => Ok(Self::ZlibEnc(flate_write::ZlibEncoder::new(
                Vec::new(),
                Compression::default(),
            ))),
            ("deflate", false) => Ok(Self::ZlibDec(flate_write::ZlibDecoder::new(Vec::new()))),
            ("deflate-raw", true) => Ok(Self::RawEnc(flate_write::DeflateEncoder::new(
                Vec::new(),
                Compression::default(),
            ))),
            ("deflate-raw", false) => Ok(Self::RawDec(flate_write::DeflateDecoder::new(Vec::new()))),
            _ => Err(format!("Unsupported compression format '{format}'")),
        }
    }

    fn write_chunk(&mut self, data: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::GzEnc(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
            Self::GzDec(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
            Self::ZlibEnc(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
            Self::ZlibDec(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
            Self::RawEnc(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
            Self::RawDec(w) => {
                w.write_all(data).map_err(|e| e.to_string())?;
                Ok(std::mem::take(w.get_mut()))
            }
        }
    }

    fn finish(self) -> Result<Vec<u8>, String> {
        match self {
            Self::GzEnc(w) => w.finish().map_err(|e| e.to_string()),
            Self::GzDec(w) => w.finish().map_err(|e| e.to_string()),
            Self::ZlibEnc(w) => w.finish().map_err(|e| e.to_string()),
            Self::ZlibDec(w) => w.finish().map_err(|e| e.to_string()),
            Self::RawEnc(w) => w.finish().map_err(|e| e.to_string()),
            Self::RawDec(w) => w.finish().map_err(|e| e.to_string()),
        }
    }
}

pub fn install_compression_streams(vm: &JsVm) -> Result<(), JsValue> {
    let helper = vm.create_object();
    vm.set_method(helper, "create", 2, |vm, _, args| {
        let fmt = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let compress = args.get(1).is_some_and(|v| v.to_bool());
        let pipe = CompressionPipe::new(&fmt, compress)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
        let cell = Rc::new(RefCell::new(Some(pipe)));
        let obj = vm.create_object();
        let c1 = cell.clone();
        vm.set_method(obj, "write", 1, move |vm, _, a| {
            let chunk = a
                .first()
                .and_then(|v| vm.extract_bytes(*v))
                .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected BufferSource chunk", None))?;
            let mut guard = c1.borrow_mut();
            let Some(p) = guard.as_mut() else {
                return vm.throw_type_error("Compression stream already finished");
            };
            let out = p
                .write_chunk(&chunk)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            vm.create_uint8_array(&out)
        })?;
        vm.set_method(obj, "finish", 0, move |vm, _, _| {
            let Some(p) = cell.borrow_mut().take() else {
                return vm.create_uint8_array(&[]);
            };
            let out = p
                .finish()
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            vm.create_uint8_array(&out)
        })?;
        Ok(obj)
    })?;

    let install_js = vm.eval_script(
        r#"(function(g, native) {
          function makeCompressionClass(isCompress) {
            return class extends TransformStream {
              constructor(format) {
                const pipe = native.create(String(format), isCompress);
                super({
                  transform(chunk, controller) {
                    let bytes;
                    if (chunk instanceof ArrayBuffer) bytes = new Uint8Array(chunk);
                    else if (ArrayBuffer.isView(chunk)) bytes = new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
                    else throw new TypeError("CompressionStream expects BufferSource");
                    const out = pipe.write(bytes);
                    if (out && out.byteLength > 0) controller.enqueue(out);
                  },
                  flush(controller) {
                    const tail = pipe.finish();
                    if (tail && tail.byteLength > 0) controller.enqueue(tail);
                  }
                });
              }
            };
          }
          g.CompressionStream = makeCompressionClass(true);
          g.DecompressionStream = makeCompressionClass(false);
        })"#,
        "<eno-compression-streams>",
    )?;
    let g = vm.global();
    vm.call(install_js, vm.undefined(), &[g, helper])?;
    Ok(())
}
