use eno_js::{JsValue, JsVm};

pub fn register_querystring(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "escape", 1, |vm, _, args| {
        let s = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        let encoded: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
        Ok(vm.string(&encoded))
    })?;

    vm.set_method(obj, "unescape", 1, |vm, _, args| {
        let s = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        let replaced = s.replace('+', " ");
        let decoded = percent_decode_str(&replaced);
        Ok(vm.string(&decoded))
    })?;

    let parse_fn = vm.create_function("parse", 1, |vm, _, args| {
        let str_val = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        let sep = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "&".to_string());
        let eq = args
            .get(2)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "=".to_string());

        let out = vm.create_object();
        if str_val.is_empty() {
            return Ok(out);
        }
        let mut buckets: Vec<(String, Vec<String>)> = Vec::new();
        for part in str_val.split(&sep) {
            if part.is_empty() {
                continue;
            }
            let (raw_k, raw_v) = match part.find(&eq) {
                Some(idx) => (&part[..idx], &part[idx + eq.len()..]),
                None => (part, ""),
            };
            let k = percent_decode_str(&raw_k.replace('+', " "));
            let v = percent_decode_str(&raw_v.replace('+', " "));
            if let Some((_, list)) = buckets.iter_mut().find(|(ek, _)| ek == &k) {
                list.push(v);
            } else {
                buckets.push((k, vec![v]));
            }
        }
        for (k, vals) in buckets {
            if vals.len() == 1 {
                vm.set_str(out, &k, &vals[0])?;
            } else {
                let js_vals: Vec<JsValue> = vals.into_iter().map(|s| vm.string(&s)).collect();
                vm.set(out, &k, vm.create_array(&js_vals))?;
            }
        }
        Ok(out)
    })?;
    vm.set(obj, "parse", parse_fn)?;
    vm.set(obj, "decode", parse_fn)?;

    let stringify_fn = vm.create_function("stringify", 1, |vm, _, args| {
        let Some(&target) = args.first() else {
            return Ok(vm.string(""));
        };
        if !target.is_object_like() {
            return Ok(vm.string(""));
        }
        let sep = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "&".to_string());
        let eq = args
            .get(2)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "=".to_string());

        let mut pairs = Vec::new();
        for k in vm.keys(target)? {
            let ek: String = url::form_urlencoded::byte_serialize(k.as_bytes()).collect();
            let v = vm.get(target, &k)?;
            if v.is_array() {
                let len = vm.array_len(v).unwrap_or(0);
                for i in 0..len {
                    let elem = vm.get_index(v, i as u32)?;
                    let vs = if elem.is_undefined() {
                        String::new()
                    } else {
                        vm.to_utf8(elem)?
                    };
                    let ev: String = url::form_urlencoded::byte_serialize(vs.as_bytes()).collect();
                    pairs.push(format!("{ek}{eq}{ev}"));
                }
            } else {
                let vs = if v.is_undefined() {
                    String::new()
                } else {
                    vm.to_utf8(v)?
                };
                let ev: String = url::form_urlencoded::byte_serialize(vs.as_bytes()).collect();
                pairs.push(format!("{ek}{eq}{ev}"));
            }
        }
        Ok(vm.string(&pairs.join(&sep)))
    })?;
    vm.set(obj, "stringify", stringify_fn)?;
    vm.set(obj, "encode", stringify_fn)?;

    Ok(obj)
}

pub fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
