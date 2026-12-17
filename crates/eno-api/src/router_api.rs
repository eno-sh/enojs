use eno_js::{ErrorKind, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Debug)]
struct CompiledRoute {
    route_name: String,
    file_path: String,
    rel: String,
    segs: Vec<RouteSeg>,
    kind: &'static str,
    priority: u8,
}

#[derive(Clone, Debug)]
enum RouteSeg {
    Static(String),
    Dynamic(String),
    CatchAll(String),
    OptionalCatchAll(String),
}

struct RouterState {
    dir: String,
    origin: Option<String>,
    asset_prefix: Option<String>,
    prefix: String,
    exts: Vec<String>,
    compiled: Vec<CompiledRoute>,
}

impl RouterState {
    fn reload(&mut self) -> HashMap<String, String> {
        let abs_dir =
            std::fs::canonicalize(&self.dir).unwrap_or_else(|_| Path::new(&self.dir).to_path_buf());
        let mut compiled = Vec::new();
        walk_dir(&abs_dir, &abs_dir, &self.exts, &mut compiled);
        compiled.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| b.segs.len().cmp(&a.segs.len()))
                .then_with(|| a.route_name.cmp(&b.route_name))
        });
        let mut map = HashMap::with_capacity(compiled.len());
        for r in &compiled {
            map.insert(r.route_name.clone(), r.file_path.clone());
        }
        self.compiled = compiled;
        map
    }

    fn match_input<'a>(
        &'a self,
        raw: &str,
        params_buf: &mut Vec<(&'a str, String)>,
        query_buf: &mut Vec<(String, String)>,
    ) -> Option<(&'a CompiledRoute, String)> {
        let trimmed = raw.trim();
        let after_origin = if let Some(rest) = trimmed.strip_prefix("http://") {
            match rest.find('/') {
                Some(idx) => &rest[idx..],
                None => "/",
            }
        } else if let Some(rest) = trimmed.strip_prefix("https://") {
            match rest.find('/') {
                Some(idx) => &rest[idx..],
                None => "/",
            }
        } else {
            trimmed
        };

        let (no_hash, _) = after_origin.split_once('#').unwrap_or((after_origin, ""));
        let (path_raw, search_raw) = match no_hash.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (no_hash, None),
        };

        let mut pathname = if path_raw.is_empty() { "/" } else { path_raw };
        if pathname.len() > 1 && pathname.ends_with('/') {
            pathname = &pathname[..pathname.len() - 1];
        }

        let full_pathname = match search_raw {
            Some(q) if !q.is_empty() => format!("{pathname}?{q}"),
            _ => pathname.to_string(),
        };

        query_buf.clear();
        if let Some(q) = search_raw {
            for pair in q.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                query_buf.push((decode_query_part(k), decode_query_part(v)));
            }
        }

        let req_segs: Vec<&str> = if pathname == "/" {
            Vec::new()
        } else {
            pathname[1..].split('/').collect()
        };

        for route in &self.compiled {
            params_buf.clear();
            let mut matched = true;
            let mut ri = 0usize;
            let mut si = 0usize;
            while si < route.segs.len() {
                match &route.segs[si] {
                    RouteSeg::OptionalCatchAll(key) => {
                        params_buf.push((key.as_str(), req_segs[ri..].join("/")));
                        ri = req_segs.len();
                        si += 1;
                        break;
                    }
                    RouteSeg::CatchAll(key) => {
                        if ri >= req_segs.len() {
                            matched = false;
                            break;
                        }
                        params_buf.push((key.as_str(), req_segs[ri..].join("/")));
                        ri = req_segs.len();
                        si += 1;
                        break;
                    }
                    RouteSeg::Dynamic(key) => {
                        if ri >= req_segs.len() {
                            matched = false;
                            break;
                        }
                        params_buf.push((key.as_str(), req_segs[ri].to_string()));
                        ri += 1;
                        si += 1;
                    }
                    RouteSeg::Static(lit) => {
                        if ri >= req_segs.len() || req_segs[ri] != lit {
                            matched = false;
                            break;
                        }
                        ri += 1;
                        si += 1;
                    }
                }
            }
            if matched && ri == req_segs.len() {
                return Some((route, full_pathname));
            }
        }
        None
    }
}

fn decode_query_part(s: &str) -> String {
    if !s.contains('%') && !s.contains('+') {
        return s.to_string();
    }
    let replaced = s.replace('+', " ");
    url::form_urlencoded::parse(replaced.as_bytes())
        .next()
        .map(|(k, _)| k.into_owned())
        .unwrap_or(replaced)
}

fn walk_dir(root_dir: &Path, dir: &Path, exts: &[String], out: &mut Vec<CompiledRoute>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_dir(root_dir, &p, exts, out);
        } else if p.is_file() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let Some(matched_ext) = exts.iter().find(|ext| name.ends_with(ext.as_str())) else {
                continue;
            };
            let rel_path = p.strip_prefix(root_dir).unwrap_or(&p);
            let rel = rel_path.to_string_lossy().replace('\\', "/");
            let no_ext = &rel[..rel.len().saturating_sub(matched_ext.len())];
            let mut parts: Vec<&str> = no_ext.split('/').collect();
            if parts.last().copied() == Some("index") {
                parts.pop();
            }

            let mut segs = Vec::new();
            let mut route_parts = Vec::new();
            let mut kind = "exact";
            let mut priority = 0u8;

            for &s in &parts {
                if s.is_empty() {
                    continue;
                }
                route_parts.push(s);
                if s.starts_with("[[...") && s.ends_with("]]") {
                    kind = "optional-catch-all";
                    priority = priority.max(3);
                    segs.push(RouteSeg::OptionalCatchAll(s[5..s.len() - 2].to_string()));
                } else if s.starts_with("[...") && s.ends_with(']') {
                    kind = "catch-all";
                    priority = priority.max(2);
                    segs.push(RouteSeg::CatchAll(s[4..s.len() - 1].to_string()));
                } else if s.starts_with('[') && s.ends_with(']') {
                    kind = "dynamic";
                    priority = priority.max(1);
                    segs.push(RouteSeg::Dynamic(s[1..s.len() - 1].to_string()));
                } else {
                    segs.push(RouteSeg::Static(s.to_string()));
                }
            }

            out.push(CompiledRoute {
                route_name: format!("/{}", route_parts.join("/")),
                file_path: p.to_string_lossy().into_owned(),
                rel,
                segs,
                kind,
                priority,
            });
        }
    }
}

pub fn create_file_system_router_class(vm: &JsVm) -> Result<JsValue, JsValue> {
    let routers: Rc<RefCell<Vec<Rc<RefCell<RouterState>>>>> = Rc::new(RefCell::new(Vec::new()));
    let routers_init = routers.clone();

    let ctor = vm.create_constructor("FileSystemRouter", 1, move |vm, this, args| {
        let Some(&params) = args.first() else {
            return vm.throw_type_error("FileSystemRouter requires an options object");
        };
        if !params.is_object_like() {
            return vm.throw_type_error("FileSystemRouter requires an options object");
        }
        let style = vm
            .get(params, "style")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        if style != "nextjs" {
            return vm.throw_type_error("FileSystemRouter only supports style: 'nextjs'");
        }
        let dir = vm
            .get(params, "dir")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        if dir.is_empty() {
            return vm.throw_type_error("FileSystemRouter requires 'dir'");
        }

        let origin = vm
            .get(params, "origin")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| vm.to_utf8(v).ok());
        let asset_prefix = vm
            .get(params, "assetPrefix")
            .ok()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| vm.to_utf8(v).ok());

        let mut exts = Vec::new();
        if let Ok(ext_arr) = vm.get(params, "fileExtensions") {
            if let Ok(len_v) = vm.get(ext_arr, "length") {
                let len = vm.to_number(len_v).unwrap_or(0.0) as u32;
                for i in 0..len {
                    if let Ok(item) = vm.get_index(ext_arr, i) {
                        if let Ok(s) = vm.to_utf8(item) {
                            exts.push(if s.starts_with('.') { s } else { format!(".{s}") });
                        }
                    }
                }
            }
        }
        if exts.is_empty() {
            exts = vec![
                ".tsx".into(),
                ".ts".into(),
                ".jsx".into(),
                ".js".into(),
                ".mjs".into(),
                ".cjs".into(),
            ];
        }

        let mut prefix = String::new();
        if let Some(ref o) = origin {
            prefix.push_str(o.trim_end_matches('/'));
        }
        if let Some(ref ap) = asset_prefix {
            let trimmed = ap.trim_matches('/');
            if !trimmed.is_empty() {
                prefix.push('/');
                prefix.push_str(trimmed);
            }
        }

        let state = Rc::new(RefCell::new(RouterState {
            dir,
            origin: origin.clone(),
            asset_prefix: asset_prefix.clone(),
            prefix,
            exts,
            compiled: Vec::new(),
        }));
        let route_map = state.borrow_mut().reload();

        routers_init.borrow_mut().push(state.clone());

        vm.set(this, "style", vm.string("nextjs"))?;
        vm.set(
            this,
            "origin",
            match origin {
                Some(ref o) => vm.string(o),
                None => vm.null(),
            },
        )?;
        vm.set(
            this,
            "assetPrefix",
            match asset_prefix {
                Some(ref a) => vm.string(a),
                None => vm.null(),
            },
        )?;

        let routes_obj = vm.create_object();
        for (k, v) in route_map {
            vm.set(routes_obj, &k, vm.string(&v))?;
        }
        vm.set(this, "routes", routes_obj)?;

        let state_reload = state.clone();
        vm.set_method(this, "reload", 0, move |vm, this, _| {
            let route_map = state_reload.borrow_mut().reload();
            let routes_obj = vm.create_object();
            for (k, v) in route_map {
                vm.set(routes_obj, &k, vm.string(&v))?;
            }
            vm.set(this, "routes", routes_obj)?;
            Ok(this)
        })?;

        let state_match = state;
        vm.set_method(this, "match", 1, move |vm, _, args| {
            let input_val = args.first().copied().unwrap_or_else(JsValue::undefined);
            let raw = if let Some(s) = input_val.as_string() {
                s
            } else if input_val.is_object_like() {
                vm.get(input_val, "url")
                    .ok()
                    .and_then(|u| u.as_string())
                    .unwrap_or_else(|| "/".to_string())
            } else {
                "/".to_string()
            };

            let st = state_match.borrow();
            let mut params_buf = Vec::with_capacity(4);
            let mut query_buf = Vec::with_capacity(4);
            let Some((route, full_pathname)) = st.match_input(&raw, &mut params_buf, &mut query_buf)
            else {
                return Ok(vm.null());
            };

            let src = if st.prefix.is_empty() {
                route.rel.clone()
            } else {
                format!("{}/{}", st.prefix, route.rel)
            };

            let res = vm.create_object();
            vm.set(res, "filePath", vm.string(&route.file_path))?;
            vm.set(res, "kind", vm.string(route.kind))?;
            vm.set(res, "name", vm.string(&route.route_name))?;
            vm.set(res, "pathname", vm.string(&full_pathname))?;
            vm.set(res, "src", vm.string(&src))?;

            if !params_buf.is_empty() {
                let p_obj = vm.create_object();
                for (k, v) in &params_buf {
                    vm.set(p_obj, k, vm.string(v))?;
                }
                vm.set(res, "params", p_obj)?;
            }
            if !query_buf.is_empty() {
                let q_obj = vm.create_object();
                for (k, v) in &query_buf {
                    vm.set(q_obj, k, vm.string(v))?;
                }
                vm.set(res, "query", q_obj)?;
            }

            Ok(res)
        })?;

        Ok(this)
    })?;

    if !ctor.is_function() {
        return Err(vm.create_error(ErrorKind::Error, "Failed to construct FileSystemRouter", None));
    }
    Ok(ctor)
}

pub fn register_eno_router(vm: &JsVm) -> Result<JsValue, JsValue> {
    let ctor = create_file_system_router_class(vm)?;
    let obj = vm.create_object();
    vm.set(obj, "FileSystemRouter", ctor)?;
    Ok(obj)
}

pub fn install_eno_global(vm: &JsVm) -> Result<(), JsValue> {
    let g = vm.global();
    let ctor = create_file_system_router_class(vm)?;
    let existing = vm.get(g, "Eno").ok().filter(|v| v.is_object_like());
    let eno_obj = match existing {
        Some(obj) => obj,
        None => {
            let obj = vm.create_object();
            vm.set(g, "Eno", obj)?;
            obj
        }
    };
    vm.set(eno_obj, "FileSystemRouter", ctor)?;
    Ok(())
}
