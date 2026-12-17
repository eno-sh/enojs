use eno_js::{ErrorKind, JsValue, JsVm};

pub fn register_path_posix(vm: &JsVm) -> Result<JsValue, JsValue> {
    build_path_module(vm, false)
}

pub fn register_path_win32(vm: &JsVm) -> Result<JsValue, JsValue> {
    build_path_module(vm, true)
}

pub fn register_path(vm: &JsVm) -> Result<JsValue, JsValue> {
    let win_default = cfg!(windows);
    let obj = build_path_module(vm, win_default)?;
    let posix = build_path_module(vm, false)?;
    let win32 = build_path_module(vm, true)?;
    vm.set(obj, "posix", posix)?;
    vm.set(obj, "win32", win32)?;
    Ok(obj)
}

fn build_path_module(vm: &JsVm, win32: bool) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let sep = if win32 { "\\" } else { "/" };
    let delim = if win32 { ";" } else { ":" };
    vm.set_str(obj, "sep", sep)?;
    vm.set_str(obj, "delimiter", delim)?;

    vm.set_method(obj, "isAbsolute", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        Ok(vm.bool(is_abs(&p, win32)))
    })?;

    vm.set_method(obj, "normalize", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        Ok(vm.string(&normalize_path(&p, win32)))
    })?;

    vm.set_method(obj, "join", 0, move |vm, _this, args| {
        if args.is_empty() {
            return Ok(vm.string("."));
        }
        let mut parts = Vec::with_capacity(args.len());
        for (i, a) in args.iter().enumerate() {
            let s = req_str_val(vm, *a, i)?;
            if !s.is_empty() {
                parts.push(s);
            }
        }
        if parts.is_empty() {
            return Ok(vm.string("."));
        }
        let joined = parts.join(if win32 { "\\" } else { "/" });
        Ok(vm.string(&normalize_path(&joined, win32)))
    })?;

    vm.set_method(obj, "resolve", 0, move |vm, _this, args| {
        let mut resolved = String::new();
        for (i, a) in args.iter().enumerate().rev() {
            let s = req_str_val(vm, *a, i)?;
            if s.is_empty() {
                continue;
            }
            resolved = if resolved.is_empty() {
                s.clone()
            } else {
                format!("{s}{}{resolved}", if win32 { '\\' } else { '/' })
            };
            if is_abs(&resolved, win32) {
                break;
            }
        }
        if !is_abs(&resolved, win32) {
            let cwd = std::env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "/".to_string());
            resolved = if resolved.is_empty() {
                cwd
            } else {
                format!("{cwd}{}{resolved}", if win32 { '\\' } else { '/' })
            };
        }
        let mut norm = normalize_path(&resolved, win32);
        if norm.len() > 1 && (norm.ends_with('/') || (win32 && norm.ends_with('\\') && !is_win_drive_root(&norm))) {
            norm.pop();
        }
        Ok(vm.string(&norm))
    })?;

    vm.set_method(obj, "dirname", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        Ok(vm.string(&dirname(&p, win32)))
    })?;

    vm.set_method(obj, "basename", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        let ext = args
            .get(1)
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        Ok(vm.string(&basename(&p, ext.as_deref(), win32)))
    })?;

    vm.set_method(obj, "extname", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        Ok(vm.string(&extname(&p, win32)))
    })?;

    vm.set_method(obj, "parse", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        let (root, dir, base, ext, name) = parse_parts(&p, win32);
        let res = vm.create_object();
        vm.set_str(res, "root", &root)?;
        vm.set_str(res, "dir", &dir)?;
        vm.set_str(res, "base", &base)?;
        vm.set_str(res, "ext", &ext)?;
        vm.set_str(res, "name", &name)?;
        Ok(res)
    })?;

    vm.set_method(obj, "format", 1, move |vm, _this, args| {
        let Some(&po) = args.first() else {
            return vm.throw_type_error("path.format requires an object");
        };
        if !po.is_object_like() {
            return vm.throw_type_error("path.format argument must be an object");
        }
        let dir = opt_str(vm, po, "dir");
        let root = opt_str(vm, po, "root");
        let base = opt_str(vm, po, "base");
        let name = opt_str(vm, po, "name");
        let ext = opt_str(vm, po, "ext");

        let effective_base = if !base.is_empty() {
            base
        } else {
            format!("{name}{ext}")
        };
        let s = if !dir.is_empty() {
            if dir.ends_with('/') || (win32 && dir.ends_with('\\')) {
                format!("{dir}{effective_base}")
            } else {
                format!("{dir}{sep}{effective_base}")
            }
        } else if !root.is_empty() {
            format!("{root}{effective_base}")
        } else {
            effective_base
        };
        Ok(vm.string(&s))
    })?;

    vm.set_method(obj, "relative", 2, move |vm, _this, args| {
        let from = req_str(vm, args, 0)?;
        let to = req_str(vm, args, 1)?;
        Ok(vm.string(&relative_path(&from, &to, win32)))
    })?;

    vm.set_method(obj, "toNamespacedPath", 1, move |vm, _this, args| {
        let p = req_str(vm, args, 0)?;
        Ok(vm.string(&p))
    })?;

    Ok(obj)
}

fn req_str(vm: &JsVm, args: &[JsValue], idx: usize) -> Result<String, JsValue> {
    let Some(&v) = args.get(idx) else {
        return Err(vm.create_error(ErrorKind::TypeError, "Path must be a string", None));
    };
    req_str_val(vm, v, idx)
}

fn req_str_val(vm: &JsVm, v: JsValue, _idx: usize) -> Result<String, JsValue> {
    if !v.is_string() {
        return Err(vm.create_error(ErrorKind::TypeError, "Path must be a string", None));
    }
    vm.to_utf8(v)
}

fn opt_str(vm: &JsVm, obj: JsValue, key: &str) -> String {
    vm.get(obj, key)
        .ok()
        .filter(|v| !v.is_nullish())
        .and_then(|v| vm.to_utf8(v).ok())
        .unwrap_or_default()
}

fn is_sep(c: char, win32: bool) -> bool {
    c == '/' || (win32 && c == '\\')
}

fn is_win_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_win_drive_root(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

fn is_abs(p: &str, win32: bool) -> bool {
    if p.is_empty() {
        return false;
    }
    if win32 {
        let b = p.as_bytes();
        if is_sep(p.chars().next().unwrap_or(' '), true) {
            return true;
        }
        b.len() >= 3 && is_win_drive(p) && is_sep(b[2] as char, true)
    } else {
        p.starts_with('/')
    }
}

fn split_root(p: &str, win32: bool) -> (&str, &str) {
    if p.is_empty() {
        return ("", "");
    }
    if win32 {
        if (p.starts_with("\\\\") || p.starts_with("//")) && p.len() > 2 {
            return (&p[..2], &p[2..]);
        }
        if is_win_drive(p) {
            if p.len() >= 3 && is_sep(p.as_bytes()[2] as char, true) {
                return (&p[..3], &p[3..]);
            }
            return (&p[..2], &p[2..]);
        }
        if is_sep(p.chars().next().unwrap_or(' '), true) {
            return (&p[..1], &p[1..]);
        }
        ("", p)
    } else if p.starts_with('/') {
        ("/", &p[1..])
    } else {
        ("", p)
    }
}

pub fn normalize_path(p: &str, win32: bool) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let sep = if win32 { '\\' } else { '/' };
    let trailing = is_sep(p.chars().last().unwrap_or(' '), win32);
    let (root, rest) = split_root(p, win32);
    let is_absolute = !root.is_empty();

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split(|c| is_sep(c, win32)) {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = stack.last() {
                    if last != ".." {
                        stack.pop();
                    } else if !is_absolute {
                        stack.push("..");
                    }
                } else if !is_absolute {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }

    let mut out = if win32 {
        root.replace('/', "\\")
    } else {
        root.to_string()
    };
    let joined = stack.join(&sep.to_string());
    out.push_str(&joined);

    if out.is_empty() {
        return if trailing {
            format!(".{sep}")
        } else {
            ".".to_string()
        };
    }
    if trailing && !out.ends_with(sep) && !stack.is_empty() {
        out.push(sep);
    }
    out
}

fn dirname(p: &str, win32: bool) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let (root, rest) = split_root(p, win32);
    let trimmed = rest.trim_end_matches(|c| is_sep(c, win32));
    if trimmed.is_empty() {
        return if root.is_empty() { ".".to_string() } else { root.to_string() };
    }
    match trimmed.rfind(|c| is_sep(c, win32)) {
        Some(idx) => {
            let parent = &trimmed[..idx];
            if parent.is_empty() {
                if root.is_empty() { ".".to_string() } else { root.to_string() }
            } else {
                format!("{root}{parent}")
            }
        }
        None => {
            if root.is_empty() { ".".to_string() } else { root.to_string() }
        }
    }
}

fn basename(p: &str, ext: Option<&str>, win32: bool) -> String {
    if p.is_empty() {
        return String::new();
    }
    let (_root, rest) = split_root(p, win32);
    let trimmed = rest.trim_end_matches(|c| is_sep(c, win32));
    if trimmed.is_empty() {
        return String::new();
    }
    let base = match trimmed.rfind(|c| is_sep(c, win32)) {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    };
    if let Some(ext_s) = ext {
        if !ext_s.is_empty() && base.ends_with(ext_s) && base != ext_s {
            return base[..base.len() - ext_s.len()].to_string();
        }
    }
    base.to_string()
}

fn extname(p: &str, win32: bool) -> String {
    let base = basename(p, None, win32);
    if base.is_empty() || base == "." || base == ".." {
        return String::new();
    }
    match base.rfind('.') {
        Some(0) | None => String::new(),
        Some(idx) => base[idx..].to_string(),
    }
}

fn parse_parts(p: &str, win32: bool) -> (String, String, String, String, String) {
    if p.is_empty() {
        return (String::new(), String::new(), String::new(), String::new(), String::new());
    }
    let (root, _) = split_root(p, win32);
    let dir = {
        let d = dirname(p, win32);
        if d == "." && !p.starts_with('.') { String::new() } else { d }
    };
    let base = basename(p, None, win32);
    let ext = extname(p, win32);
    let name = base[..base.len().saturating_sub(ext.len())].to_string();
    (root.to_string(), dir, base, ext, name)
}

fn relative_path(from: &str, to: &str, win32: bool) -> String {
    let sep = if win32 { '\\' } else { '/' };
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".to_string());
    let abs_from = normalize_path(
        &if is_abs(from, win32) { from.to_string() } else { format!("{cwd}{sep}{from}") },
        win32,
    );
    let abs_to = normalize_path(
        &if is_abs(to, win32) { to.to_string() } else { format!("{cwd}{sep}{to}") },
        win32,
    );
    let from_clean = abs_from.trim_end_matches(|c| is_sep(c, win32));
    let to_clean = abs_to.trim_end_matches(|c| is_sep(c, win32));
    if from_clean == to_clean {
        return String::new();
    }
    let f_parts: Vec<&str> = from_clean.split(|c| is_sep(c, win32)).filter(|s| !s.is_empty()).collect();
    let t_parts: Vec<&str> = to_clean.split(|c| is_sep(c, win32)).filter(|s| !s.is_empty()).collect();

    let mut common = 0usize;
    while common < f_parts.len() && common < t_parts.len() {
        let eq = if win32 {
            f_parts[common].eq_ignore_ascii_case(t_parts[common])
        } else {
            f_parts[common] == t_parts[common]
        };
        if !eq {
            break;
        }
        common += 1;
    }

    let mut out = Vec::new();
    for _ in common..f_parts.len() {
        out.push("..");
    }
    for &part in &t_parts[common..] {
        out.push(part);
    }
    out.join(&sep.to_string())
}
