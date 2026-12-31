use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, JsWeak, PropDescSpec};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use url::Url;
use uuid::Uuid;

const URL_HREF_KEY: &str = "__enoUrlHref";

thread_local! {
    static OBJECT_URLS: RefCell<HashMap<usize, HashMap<String, JsRoot>>> = RefCell::new(HashMap::new());
    static LAST_BASE_URL: RefCell<Option<(String, Url)>> = RefCell::new(None);
}

fn ensure_object_url_cleanup(vm: &JsVm) {
    let vm_key = vm.dispatch_id();
    let needs_hook = OBJECT_URLS.with(|map| {
        let mut g = map.borrow_mut();
        if g.contains_key(&vm_key) {
            false
        } else {
            g.insert(vm_key, HashMap::new());
            true
        }
    });
    if needs_hook {
        vm.on_destroy(Box::new(move || {
            OBJECT_URLS.with(|map| {
                map.borrow_mut().remove(&vm_key);
            });
        }));
    }
}

pub(crate) fn resolve_object_url(vm: &JsVm, url_str: &str) -> Option<JsValue> {
    let vm_key = vm.dispatch_id();
    OBJECT_URLS.with(|map| {
        map.borrow()
            .get(&vm_key)
            .and_then(|m| m.get(url_str))
            .map(JsRoot::value)
    })
}

fn get_url_field(u: &Url, field: &str) -> String {
    match field {
        "href" => u.as_str().to_string(),
        "protocol" => format!("{}:", u.scheme()),
        "username" => u.username().to_string(),
        "password" => u.password().unwrap_or("").to_string(),
        "host" => match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => String::new(),
        },
        "hostname" => u.host_str().unwrap_or("").to_string(),
        "port" => u.port().map_or(String::new(), |p| p.to_string()),
        "pathname" => u.path().to_string(),
        "search" => match u.query() {
            Some(q) if !q.is_empty() => format!("?{q}"),
            _ => String::new(),
        },
        "hash" => match u.fragment() {
            Some(f) if !f.is_empty() => format!("#{f}"),
            _ => String::new(),
        },
        "origin" => {
            if matches!(u.scheme(), "http" | "https" | "ws" | "wss" | "ftp") {
                u.origin().ascii_serialization()
            } else {
                "null".to_string()
            }
        }
        _ => String::new(),
    }
}

fn set_url_field(u: &mut Url, field: &str, val: &str) -> bool {
    match field {
        "href" => {
            if let Ok(parsed) = Url::parse(val) {
                *u = parsed;
                return true;
            }
            false
        }
        "protocol" => {
            let scheme = val.trim_end_matches(':');
            let _ = u.set_scheme(scheme);
            true
        }
        "username" => {
            let _ = u.set_username(val);
            true
        }
        "password" => {
            let _ = u.set_password(if val.is_empty() { None } else { Some(val) });
            true
        }
        "host" => {
            if val.is_empty() {
                let _ = u.set_host(None);
                let _ = u.set_port(None);
            } else if val.starts_with('[') {
                if let Some(end_bracket) = val.find(']') {
                    let host_part = &val[..=end_bracket];
                    let _ = u.set_host(Some(host_part));
                    if let Some(rest) = val[end_bracket + 1..].strip_prefix(':') {
                        let _ = u.set_port(rest.parse::<u16>().ok());
                    }
                }
            } else if let Some((h, p)) = val.rsplit_once(':') {
                let _ = u.set_host(Some(h));
                let _ = u.set_port(if p.is_empty() {
                    None
                } else {
                    p.parse::<u16>().ok()
                });
            } else {
                let _ = u.set_host(Some(val));
            }
            true
        }
        "hostname" => {
            let _ = u.set_host(if val.is_empty() { None } else { Some(val) });
            true
        }
        "port" => {
            let _ = u.set_port(if val.is_empty() {
                None
            } else {
                val.trim().parse::<u16>().ok()
            });
            true
        }
        "pathname" => {
            let _ = u.set_path(val);
            true
        }
        "search" => {
            let q = val.strip_prefix('?').unwrap_or(val);
            u.set_query(if q.is_empty() { None } else { Some(q) });
            true
        }
        "hash" => {
            let f = val.strip_prefix('#').unwrap_or(val);
            u.set_fragment(if f.is_empty() { None } else { Some(f) });
            true
        }
        _ => false,
    }
}

fn parse_url_with_cached_base(
    input: &str,
    base: Option<&str>,
) -> Result<Url, (bool, url::ParseError)> {
    let Some(base_str) = base else {
        return Url::parse(input).map_err(|err| (false, err));
    };
    LAST_BASE_URL.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some((cached_str, cached_url)) = guard.as_ref() {
            if cached_str == base_str {
                return cached_url.join(input).map_err(|err| (false, err));
            }
        }
        let parsed_base = Url::parse(base_str).map_err(|err| (true, err))?;
        let joined = parsed_base.join(input).map_err(|err| (false, err));
        *guard = Some((base_str.to_string(), parsed_base));
        joined
    })
}

fn fast_url_pathname(href: &str) -> &str {
    let after_scheme = if let Some(rest) = href
        .strip_prefix("http://")
        .or_else(|| href.strip_prefix("https://"))
        .or_else(|| href.strip_prefix("ws://"))
        .or_else(|| href.strip_prefix("wss://"))
    {
        rest
    } else {
        return "";
    };
    let bytes = after_scheme.as_bytes();
    let mut path_start = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'/' {
            path_start = Some(idx);
            break;
        }
        if b == b'?' || b == b'#' {
            return "/";
        }
    }
    let Some(start) = path_start else {
        return "/";
    };
    let mut end = bytes.len();
    for (idx, &b) in bytes[start..].iter().enumerate() {
        if b == b'?' || b == b'#' {
            end = start + idx;
            break;
        }
    }
    &after_scheme[start..end]
}

fn read_url_href(vm: &JsVm, this: JsValue) -> Result<String, JsValue> {
    vm.get(this, URL_HREF_KEY)?
        .as_string()
        .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Invalid URL receiver", None))
}

fn bind_url_accessors(vm: &JsVm, proto: JsValue) -> Result<(), JsValue> {
    for &field in &[
        "href", "protocol", "username", "password", "host", "hostname", "port", "pathname",
        "search", "hash",
    ] {
        let getter = if field == "href" {
            vm.create_shared_function(field, 0, |vm, this, _| vm.get(this, URL_HREF_KEY))?
        } else if field == "pathname" {
            vm.create_shared_function(field, 0, |vm, this, _| {
                let href_val = vm.get(this, URL_HREF_KEY)?;
                if !href_val.is_string() {
                    return Err(vm.create_error(
                        ErrorKind::TypeError,
                        "Invalid URL receiver",
                        None,
                    ));
                }
                vm.with_utf8(href_val, |href| {
                    let path = fast_url_pathname(href);
                    if !path.is_empty() {
                        return Ok(vm.string(path));
                    }
                    let parsed = Url::parse(href).map_err(|e| {
                        vm.create_error(
                            ErrorKind::TypeError,
                            &format!("Invalid URL: {e}"),
                            Some("ERR_INVALID_URL"),
                        )
                    })?;
                    Ok(vm.string(parsed.path()))
                })?
            })?
        } else {
            vm.create_shared_function(field, 0, move |vm, this, _| {
                let href = read_url_href(vm, this)?;
                let parsed = Url::parse(&href).map_err(|e| {
                    vm.create_error(
                        ErrorKind::TypeError,
                        &format!("Invalid URL: {e}"),
                        Some("ERR_INVALID_URL"),
                    )
                })?;
                Ok(vm.string(&get_url_field(&parsed, field)))
            })?
        };
        let setter = vm.create_shared_function(field, 1, move |vm, this, args| {
            let val = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let href = read_url_href(vm, this)?;
            let mut parsed = Url::parse(&href).map_err(|e| {
                vm.create_error(
                    ErrorKind::TypeError,
                    &format!("Invalid URL: {e}"),
                    Some("ERR_INVALID_URL"),
                )
            })?;
            let ok = set_url_field(&mut parsed, field, &val);
            if field == "href" && !ok {
                return vm.throw_type_error("Invalid URL");
            }
            vm.set(this, URL_HREF_KEY, vm.string(parsed.as_str()))?;
            Ok(vm.undefined())
        })?;
        vm.define_prop_val(
            proto,
            vm.string(field),
            PropDescSpec {
                value: None,
                getter: Some(getter),
                setter: Some(setter),
                writable: false,
                enumerable: true,
                configurable: true,
            },
        )?;
    }

    let origin_getter = vm.create_shared_function("origin", 0, |vm, this, _| {
        let href = read_url_href(vm, this)?;
        let parsed = Url::parse(&href).map_err(|e| {
            vm.create_error(
                ErrorKind::TypeError,
                &format!("Invalid URL: {e}"),
                Some("ERR_INVALID_URL"),
            )
        })?;
        Ok(vm.string(&get_url_field(&parsed, "origin")))
    })?;
    vm.define_prop_val(
        proto,
        vm.string("origin"),
        PropDescSpec {
            value: None,
            getter: Some(origin_getter),
            setter: None,
            writable: false,
            enumerable: true,
            configurable: true,
        },
    )?;
    Ok(())
}

fn sync_url_fields(vm: &JsVm, obj: JsValue, u: &Url) -> Result<(), JsValue> {
    for &field in &[
        "href", "protocol", "username", "password", "host", "hostname", "port", "pathname",
        "search", "hash", "origin",
    ] {
        vm.set_str(obj, field, &get_url_field(u, field))?;
    }
    Ok(())
}

fn url_search_params_change_callback(
    vm: &JsVm,
    url_weak: JsWeak,
) -> Rc<dyn Fn(&[(String, String)])> {
    let callback_vm = vm.clone();
    Rc::new(move |updated| {
        let Some(url_obj) = url_weak.get() else {
            return;
        };
        let Some(href) = callback_vm
            .get(url_obj, URL_HREF_KEY)
            .ok()
            .and_then(|value| value.as_string())
        else {
            return;
        };
        let Ok(mut url) = Url::parse(&href) else {
            return;
        };
        if updated.is_empty() {
            url.set_query(None);
        } else {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for (key, value) in updated {
                ser.append_pair(key, value);
            }
            let query = ser.finish();
            url.set_query(Some(&query));
        }
        let _ = callback_vm.set(url_obj, URL_HREF_KEY, callback_vm.string(url.as_str()));
    })
}

fn make_search_params_instance(
    vm: &JsVm,
    proto: JsValue,
    initial_pairs: Vec<(String, String)>,
    on_change: Option<Rc<dyn Fn(&[(String, String)])>>,
) -> Result<JsValue, JsValue> {
    let pairs = Rc::new(RefCell::new(initial_pairs));
    let obj = vm.create_object_with_proto(proto);

    let update_size_and_notify =
        |vm: &JsVm, obj: JsValue, pairs: &Rc<RefCell<Vec<(String, String)>>>| {
            let len = pairs.borrow().len();
            let _ = vm.set(obj, "size", vm.int32(len as i32));
            if let Some(cb) = &on_change {
                cb(&pairs.borrow());
            }
        };
    let _ = vm.set(obj, "size", vm.int32(pairs.borrow().len() as i32));

    let p = pairs.clone();
    let cb = on_change.clone();
    vm.set_method(obj, "append", 2, move |vm, this, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let v = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        p.borrow_mut().push((k, v));
        let len = p.borrow().len();
        let _ = vm.set(this, "size", vm.int32(len as i32));
        if let Some(f) = &cb {
            f(&p.borrow());
        }
        Ok(vm.undefined())
    })?;

    let p = pairs.clone();
    let cb = on_change.clone();
    vm.set_method(obj, "set", 2, move |vm, this, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let v = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        {
            let mut guard = p.borrow_mut();
            let mut replaced = false;
            guard.retain_mut(|(ek, ev)| {
                if ek == &k {
                    if !replaced {
                        *ev = v.clone();
                        replaced = true;
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            });
            if !replaced {
                guard.push((k, v));
            }
        }
        let len = p.borrow().len();
        let _ = vm.set(this, "size", vm.int32(len as i32));
        if let Some(f) = &cb {
            f(&p.borrow());
        }
        Ok(vm.undefined())
    })?;

    let p = pairs.clone();
    let cb = on_change.clone();
    vm.set_method(obj, "delete", 1, move |vm, this, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let val_filter = args
            .get(1)
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        p.borrow_mut().retain(|(ek, ev)| {
            if ek != &k {
                return true;
            }
            if let Some(ref vf) = val_filter {
                ev != vf
            } else {
                false
            }
        });
        let len = p.borrow().len();
        let _ = vm.set(this, "size", vm.int32(len as i32));
        if let Some(f) = &cb {
            f(&p.borrow());
        }
        Ok(vm.undefined())
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "get", 1, move |vm, _, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let found = p
            .borrow()
            .iter()
            .find(|(ek, _)| ek == &k)
            .map(|(_, v)| v.clone());
        Ok(found.map_or_else(|| vm.null(), |s| vm.string(&s)))
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "getAll", 1, move |vm, _, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let vals: Vec<JsValue> = p
            .borrow()
            .iter()
            .filter(|(ek, _)| ek == &k)
            .map(|(_, v)| vm.string(v))
            .collect();
        Ok(vm.create_array(&vals))
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "has", 1, move |vm, _, args| {
        let k = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let val_filter = args
            .get(1)
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let ok = p
            .borrow()
            .iter()
            .any(|(ek, ev)| ek == &k && val_filter.as_ref().is_none_or(|vf| ev == vf));
        Ok(vm.bool(ok))
    })?;

    let p = pairs.clone();
    let cb = on_change.clone();
    vm.set_method(obj, "sort", 0, move |vm, this, _| {
        p.borrow_mut().sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(f) = &cb {
            f(&p.borrow());
        }
        let _ = this;
        Ok(vm.undefined())
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "forEach", 1, move |vm, this, args| {
        let Some(&func) = args.first() else {
            return vm.throw_type_error("forEach requires a callback");
        };
        let this_arg = args.get(1).copied().unwrap_or(this);
        let snap = p.borrow().clone();
        for (k, v) in snap {
            vm.call(func, this_arg, &[vm.string(&v), vm.string(&k), this])?;
        }
        Ok(vm.undefined())
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "entries", 0, move |vm, _, _| {
        let snap: Vec<JsValue> = p
            .borrow()
            .iter()
            .map(|(k, v)| vm.create_array(&[vm.string(k), vm.string(v)]))
            .collect();
        let arr = vm.create_array(&snap);
        let values_fn = vm.get(arr, "values")?;
        vm.call(values_fn, arr, &[])
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "keys", 0, move |vm, _, _| {
        let snap: Vec<JsValue> = p.borrow().iter().map(|(k, _)| vm.string(k)).collect();
        let arr = vm.create_array(&snap);
        let values_fn = vm.get(arr, "values")?;
        vm.call(values_fn, arr, &[])
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "values", 0, move |vm, _, _| {
        let snap: Vec<JsValue> = p.borrow().iter().map(|(_, v)| vm.string(v)).collect();
        let arr = vm.create_array(&snap);
        let values_fn = vm.get(arr, "values")?;
        vm.call(values_fn, arr, &[])
    })?;

    let p = pairs.clone();
    vm.set_method(obj, "toString", 0, move |vm, _, _| {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in p.borrow().iter() {
            ser.append_pair(k, v);
        }
        Ok(vm.string(&ser.finish()))
    })?;

    // URLSearchParams is iterable in Node and the web platform. Keep entries()
    // as the single source of pair iteration semantics.
    let iterator_setup = vm.eval_script(
        "(function(it){ it[Symbol.iterator] = it.entries; })",
        "<url_search_params_iterator>",
    )?;
    vm.call(iterator_setup, vm.undefined(), &[obj])?;

    update_size_and_notify(vm, obj, &pairs);
    Ok(obj)
}

fn parse_search_init(vm: &JsVm, init: Option<JsValue>) -> Result<Vec<(String, String)>, JsValue> {
    let Some(val) = init else {
        return Ok(Vec::new());
    };
    if val.is_nullish() {
        return Ok(Vec::new());
    }
    if val.is_string() {
        let s = vm.to_utf8(val)?;
        let q = s.strip_prefix('?').unwrap_or(&s);
        return Ok(url::form_urlencoded::parse(q.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect());
    }
    if val.is_array() {
        let len = vm.array_len(val).unwrap_or(0);
        let mut pairs = Vec::with_capacity(len);
        for i in 0..len {
            let pair = vm.get_index(val, i as u32)?;
            let k = vm.to_utf8(vm.get_index(pair, 0)?)?;
            let v = vm.to_utf8(vm.get_index(pair, 1)?)?;
            pairs.push((k, v));
        }
        return Ok(pairs);
    }
    if val.is_object_like() {
        if let Ok(entries_fn) = vm.get(val, "entries") {
            if entries_fn.is_function() {
                if let Ok(ts) = vm.get(val, "toString") {
                    if ts.is_function() {
                        if let Ok(s_val) = vm.call(ts, val, &[]) {
                            if let Some(s) = s_val.as_string() {
                                if !s.starts_with("[object ") {
                                    return Ok(url::form_urlencoded::parse(s.as_bytes())
                                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                                        .collect());
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut pairs = Vec::new();
        for k in vm.keys(val)? {
            let v = vm.to_utf8(vm.get(val, &k)?)?;
            pairs.push((k, v));
        }
        return Ok(pairs);
    }
    Ok(Vec::new())
}

fn can_parse_url_args(vm: &JsVm, args: &[JsValue]) -> bool {
    let Some(&first) = args.first() else {
        return false;
    };
    if first.is_undefined() {
        return false;
    }
    let Ok(input) = vm.to_utf8(first) else {
        return false;
    };
    let base = args
        .get(1)
        .filter(|v| !v.is_undefined())
        .and_then(|v| vm.to_utf8(*v).ok());
    match base.as_deref() {
        Some(b) => Url::parse(b).and_then(|bu| bu.join(&input)).is_ok(),
        None => Url::parse(&input).is_ok(),
    }
}

pub fn register_url(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();

    let sp_proto = vm.create_object();
    let sp_proto_root = sp_proto.root();
    let sp_p = sp_proto_root.clone();
    let sp_ctor = vm.create_constructor("URLSearchParams", 0, move |vm, _this, args| {
        let pairs = parse_search_init(vm, args.first().copied())?;
        make_search_params_instance(vm, sp_p.value(), pairs, None)
    })?;
    vm.set(sp_ctor, "prototype", sp_proto)?;
    vm.set(sp_proto, "constructor", sp_ctor)?;

    let url_proto = vm.create_object();
    let url_proto_root = url_proto.root();
    vm.set_shared_method(url_proto, "toString", 0, |vm, this, _| {
        vm.get(this, URL_HREF_KEY)
    })?;
    vm.set_shared_method(url_proto, "toJSON", 0, |vm, this, _| {
        vm.get(this, URL_HREF_KEY)
    })?;
    bind_url_accessors(vm, url_proto)?;

    let sp_p2 = sp_proto_root.clone();
    let search_params_getter =
        vm.create_shared_function("searchParams", 0, move |vm, this, _| {
            if let Ok(existing) = vm.get(this, "__enoUrlSearchParams") {
                if existing.is_object_like() {
                    return Ok(existing);
                }
            }
            let href = read_url_href(vm, this)?;
            let parsed = Url::parse(&href).map_err(|e| {
                vm.create_error(
                    ErrorKind::TypeError,
                    &format!("Invalid URL: {e}"),
                    Some("ERR_INVALID_URL"),
                )
            })?;
            let pairs = parsed
                .query_pairs()
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect();
            let search_params = make_search_params_instance(
                vm,
                sp_p2.value(),
                pairs,
                Some(url_search_params_change_callback(vm, JsWeak::new(this))),
            )?;
            vm.define_readonly(this, "__enoUrlSearchParams", search_params, false)?;
            Ok(search_params)
        })?;
    vm.define_prop_val(
        url_proto,
        vm.string("searchParams"),
        PropDescSpec {
            value: None,
            getter: Some(search_params_getter),
            setter: None,
            writable: false,
            enumerable: true,
            configurable: true,
        },
    )?;

    let up_r = url_proto_root.clone();
    let href_key_root = vm.string(URL_HREF_KEY).root();
    let url_ctor = vm.create_constructor("URL", 1, move |vm, _this, args| {
        let input_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let base_val = args.get(1).copied().filter(|v| !v.is_undefined());

        let parsed = vm.with_utf8(input_val, |input| match base_val {
            Some(bv) => vm.with_utf8(bv, |base| parse_url_with_cached_base(input, Some(base))),
            None => Ok(parse_url_with_cached_base(input, None)),
        })??;
        let parsed = parsed.map_err(|(is_base, e)| {
            let prefix = if is_base {
                "Invalid base URL"
            } else {
                "Invalid URL"
            };
            vm.create_error(
                ErrorKind::TypeError,
                &format!("{prefix}: {e}"),
                Some("ERR_INVALID_URL"),
            )
        })?;

        let instance = vm.create_object_with_proto(up_r.value());
        vm.define_prop_val(
            instance,
            href_key_root.value(),
            PropDescSpec {
                value: Some(vm.string(parsed.as_str())),
                getter: None,
                setter: None,
                writable: true,
                enumerable: false,
                configurable: false,
            },
        )?;
        Ok(instance)
    })?;
    vm.set(url_ctor, "prototype", url_proto)?;
    vm.set(url_proto, "constructor", url_ctor)?;

    let url_ctor_r = url_ctor.root();
    vm.set_method(url_ctor, "parse", 1, move |vm, _, args| {
        if !can_parse_url_args(vm, args) {
            return Ok(vm.null());
        }
        Ok(vm
            .construct(url_ctor_r.value(), args)
            .unwrap_or_else(|_| vm.null()))
    })?;

    vm.set_method(url_ctor, "canParse", 1, |vm, _, args| {
        Ok(vm.bool(can_parse_url_args(vm, args)))
    })?;

    ensure_object_url_cleanup(vm);
    vm.set_method(url_ctor, "createObjectURL", 1, |vm, _, args| {
        let Some(&obj) = args.first() else {
            return vm.throw_type_error("URL.createObjectURL requires a Blob argument");
        };
        let blob_ctor = vm.get(vm.global(), "Blob")?;
        if !blob_ctor.is_function() || !vm.instance_of(obj, blob_ctor).unwrap_or(false) {
            return vm.throw_type_error("Argument 1 to URL.createObjectURL must be a Blob");
        }
        let origin = "https://eno.local";
        let id = Uuid::new_v4();
        let url_str = format!("blob:{origin}/{id}");
        let vm_key = vm.dispatch_id();
        OBJECT_URLS.with(|map| {
            map.borrow_mut()
                .entry(vm_key)
                .or_default()
                .insert(url_str.clone(), obj.root());
        });
        Ok(vm.string(&url_str))
    })?;

    vm.set_method(url_ctor, "revokeObjectURL", 1, |vm, _, args| {
        if let Some(&u) = args.first() {
            if !u.is_undefined() {
                let s = vm.to_utf8(u)?;
                let vm_key = vm.dispatch_id();
                OBJECT_URLS.with(|map| {
                    if let Some(m) = map.borrow_mut().get_mut(&vm_key) {
                        m.remove(&s);
                    }
                });
            }
        }
        Ok(vm.undefined())
    })?;

    vm.set(g, "URL", url_ctor)?;
    vm.set(g, "URLSearchParams", sp_ctor)?;

    // node:url module object
    let mod_obj = vm.create_object();
    vm.set(mod_obj, "URL", url_ctor)?;
    vm.set(mod_obj, "URLSearchParams", sp_ctor)?;

    vm.set_method(mod_obj, "fileURLToPath", 1, |vm, _, args| {
        let s = if args[0].is_object_like() {
            vm.to_utf8(vm.get(args[0], "href")?)?
        } else {
            vm.to_utf8(args[0])?
        };
        let u = Url::parse(&s).map_err(|e| {
            vm.create_error(ErrorKind::TypeError, &format!("Invalid URL: {e}"), None)
        })?;
        if u.scheme() != "file" {
            return vm.throw_type_error("The URL must be of scheme file");
        }
        let pb = u
            .to_file_path()
            .map_err(|_| vm.create_error(ErrorKind::TypeError, "File URL path invalid", None))?;
        Ok(vm.string(&pb.to_string_lossy()))
    })?;

    vm.set_method(mod_obj, "pathToFileURL", 1, move |vm, _, args| {
        let p = vm.to_utf8(args[0])?;
        let has_trailing_slash = p.ends_with('/') || (cfg!(windows) && p.ends_with('\\'));
        let abs = if std::path::Path::new(&p).is_absolute() {
            std::path::PathBuf::from(&p)
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("/"))
                .join(&p)
        };
        let u = if has_trailing_slash {
            Url::from_directory_path(&abs)
        } else {
            Url::from_file_path(&abs)
        }
        .map_err(|_| {
            vm.create_error(
                ErrorKind::TypeError,
                "Cannot convert path to file URL",
                None,
            )
        })?;
        vm.construct(url_ctor, &[vm.string(u.as_str())])
    })?;

    vm.set_method(mod_obj, "parse", 1, |vm, _, args| {
        let s = vm.to_utf8(args[0])?;
        let u = Url::parse(&s)
            .or_else(|_| Url::parse(&format!("http://localhost/{}", s.trim_start_matches('/'))));
        let Ok(parsed) = u else {
            return Ok(vm.create_object());
        };
        let o = vm.create_object();
        sync_url_fields(vm, o, &parsed)?;
        vm.set_str(
            o,
            "path",
            &match parsed.query() {
                Some(q) => format!("{}?{q}", parsed.path()),
                None => parsed.path().to_string(),
            },
        )?;
        Ok(o)
    })?;

    vm.set_method(mod_obj, "format", 1, |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        if val.is_object_like() {
            if let Ok(href) = vm.get(val, "href") {
                if !href.is_undefined() {
                    return Ok(href);
                }
            }
        }
        Ok(vm.string(&vm.to_utf8(val)?))
    })?;

    vm.set_method(mod_obj, "resolve", 2, |vm, _, args| {
        let from = vm.to_utf8(args[0])?;
        let to = vm.to_utf8(args[1])?;
        let base = Url::parse(&from)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e.to_string(), None))?;
        let joined = base
            .join(&to)
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e.to_string(), None))?;
        Ok(vm.string(joined.as_str()))
    })?;

    Ok(mod_obj)
}
