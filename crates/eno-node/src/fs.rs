use crate::buffer::{decode_string_to_bytes, encode_bytes};
use crate::events::{attach_emitter_methods, emit_native_event};
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::rc::Rc;

thread_local! {
    static OPEN_FDS: RefCell<HashMap<i32, std::fs::File>> = RefCell::new(HashMap::new());
    static NEXT_FD: RefCell<i32> = const { RefCell::new(100) };
    static FILE_WATCHERS: RefCell<HashMap<String, Vec<u64>>> = RefCell::new(HashMap::new());
}

fn alloc_fd(file: std::fs::File) -> i32 {
    NEXT_FD.with(|n| {
        let mut cur = n.borrow_mut();
        let fd = *cur;
        *cur += 1;
        OPEN_FDS.with(|m| {
            m.borrow_mut().insert(fd, file);
        });
        fd
    })
}

pub(crate) fn clone_stdio_for_fd(fd: i32) -> Option<std::process::Stdio> {
    if (0..=2).contains(&fd) {
        return Some(std::process::Stdio::inherit());
    }
    OPEN_FDS.with(|m| {
        m.borrow()
            .get(&fd)
            .and_then(|f| f.try_clone().ok())
            .map(std::process::Stdio::from)
    })
}

fn open_file_with_flags(vm: &JsVm, path: &str, flags_arg: Option<JsValue>) -> Result<std::fs::File, JsValue> {
    let mut opts = std::fs::OpenOptions::new();
    match flags_arg {
        Some(v) if v.is_number() => {
            let f = v.as_f64().unwrap_or(0.0) as i32;
            #[cfg(unix)]
            {
                let acc = f & libc::O_ACCMODE;
                opts.read(acc == libc::O_RDONLY || acc == libc::O_RDWR);
                opts.write(acc == libc::O_WRONLY || acc == libc::O_RDWR);
                if (f & libc::O_CREAT) != 0 {
                    if (f & libc::O_EXCL) != 0 {
                        opts.create_new(true);
                    } else {
                        opts.create(true);
                    }
                }
                if (f & libc::O_TRUNC) != 0 {
                    opts.truncate(true);
                }
                if (f & libc::O_APPEND) != 0 {
                    opts.append(true);
                }
            }
            #[cfg(not(unix))]
            {
                let _ = f;
                opts.read(true);
            }
        }
        Some(v) if v.is_string() => {
            let s = v.as_string().unwrap_or_else(|| "r".to_string());
            match s.as_str() {
                "r" | "rs" | "sr" => {
                    opts.read(true);
                }
                "r+" | "rs+" | "sr+" => {
                    opts.read(true).write(true);
                }
                "w" => {
                    opts.write(true).create(true).truncate(true);
                }
                "wx" | "xw" => {
                    opts.write(true).create_new(true);
                }
                "w+" => {
                    opts.read(true).write(true).create(true).truncate(true);
                }
                "wx+" | "xw+" => {
                    opts.read(true).write(true).create_new(true);
                }
                "a" => {
                    opts.write(true).create(true).append(true);
                }
                "ax" | "xa" => {
                    opts.write(true).create_new(true).append(true);
                }
                "a+" => {
                    opts.read(true).write(true).create(true).append(true);
                }
                "ax+" | "xa+" => {
                    opts.read(true).write(true).create_new(true).append(true);
                }
                _ => {
                    opts.read(true);
                }
            }
        }
        _ => {
            opts.read(true);
        }
    }
    opts.open(path).map_err(|e| io_err(vm, path, e))
}

fn make_buffer(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    crate::buffer::make_buffer_fast(vm, bytes)
}

fn io_err(vm: &JsVm, path: &str, e: std::io::Error) -> JsValue {
    vm.create_error(
        ErrorKind::Error,
        &format!("{e}: '{path}'"),
        io_code(&e).as_deref(),
    )
}

fn io_code(e: &std::io::Error) -> Option<String> {
    use std::io::ErrorKind as K;
    let code = match e.kind() {
        K::NotFound => "ENOENT",
        K::PermissionDenied => "EACCES",
        K::AlreadyExists => "EEXIST",
        K::IsADirectory => "EISDIR",
        K::NotADirectory => "ENOTDIR",
        K::InvalidInput => "EINVAL",
        _ => "EIO",
    };
    Some(code.to_string())
}

fn parse_encoding_opt(vm: &JsVm, opt: Option<JsValue>) -> Option<String> {
    let v = opt?;
    if v.is_nullish() {
        return None;
    }
    if v.is_string() {
        return v.as_string();
    }
    if v.is_object_like() {
        if let Ok(enc) = vm.get(v, "encoding") {
            if !enc.is_nullish() {
                return enc.as_string();
            }
        }
    }
    None
}

fn parse_bool_opt(vm: &JsVm, opt: Option<JsValue>, key: &str, default: bool) -> bool {
    opt.filter(|v| v.is_object_like())
        .and_then(|v| vm.get(v, key).ok())
        .filter(|v| !v.is_undefined())
        .map_or(default, |v| v.to_bool())
}

fn fs_path_arg(vm: &JsVm, val: JsValue) -> Result<String, JsValue> {
    if let Some(bytes) = vm.extract_bytes(val) {
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    if val.is_object_like() {
        if let (Ok(href_val), Ok(proto_val)) = (vm.get(val, "href"), vm.get(val, "protocol")) {
            if let (Some(href), Some(proto)) = (href_val.as_string(), proto_val.as_string()) {
                if proto != "file:" {
                    return vm.throw_code_error(
                        "ERR_INVALID_URL_SCHEME",
                        "The URL must be of scheme file",
                    );
                }
                if let Ok(parsed) = url::Url::parse(&href) {
                    if let Ok(p) = parsed.to_file_path() {
                        return Ok(p.to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    let s = vm.to_utf8(val)?;
    if s.starts_with("file://") {
        if let Ok(parsed) = url::Url::parse(&s) {
            if let Ok(p) = parsed.to_file_path() {
                return Ok(p.to_string_lossy().into_owned());
            }
        }
    }
    Ok(s)
}

fn extract_write_bytes(vm: &JsVm, data: JsValue, enc: Option<&str>) -> Result<Vec<u8>, JsValue> {
    if let Some(bytes) = vm.extract_bytes(data) {
        return Ok(bytes);
    }
    let s = vm.to_utf8(data)?;
    decode_string_to_bytes(&s, enc.unwrap_or("utf8"))
        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))
}

fn stat_sync_with_opts(
    vm: &JsVm,
    args: &[JsValue],
    follow_symlinks: bool,
) -> Result<JsValue, JsValue> {
    let path = fs_path_arg(vm, args[0])?;
    let throw_if_no_entry = parse_bool_opt(vm, args.get(1).copied(), "throwIfNoEntry", true);
    let meta_res = if follow_symlinks {
        std::fs::metadata(&path)
    } else {
        std::fs::symlink_metadata(&path)
    };
    match meta_res {
        Ok(meta) => build_stats(vm, &meta),
        Err(e)
            if !throw_if_no_entry
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
        {
            Ok(vm.undefined())
        }
        Err(e) => Err(io_err(vm, &path, e)),
    }
}

fn build_stats(vm: &JsVm, meta: &std::fs::Metadata) -> Result<JsValue, JsValue> {
    let st = vm.create_object();
    vm.set(st, "size", vm.number(meta.len() as f64))?;
    let is_file = meta.is_file();
    let is_dir = meta.is_dir();
    let is_sym = meta.file_type().is_symlink();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        vm.set(st, "mode", vm.number(f64::from(meta.mode())))?;
        vm.set(st, "uid", vm.number(f64::from(meta.uid())))?;
        vm.set(st, "gid", vm.number(f64::from(meta.gid())))?;
        vm.set(st, "ino", vm.number(meta.ino() as f64))?;
        vm.set(st, "dev", vm.number(meta.dev() as f64))?;
        vm.set(st, "nlink", vm.number(meta.nlink() as f64))?;
        vm.set(st, "blksize", vm.number(meta.blksize() as f64))?;
        vm.set(st, "blocks", vm.number(meta.blocks() as f64))?;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    let atime = meta
        .accessed()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    vm.set(st, "mtimeMs", vm.number(mtime))?;
    vm.set(st, "atimeMs", vm.number(atime))?;
    vm.set(st, "ctimeMs", vm.number(mtime))?;
    vm.set(st, "birthtimeMs", vm.number(mtime))?;
    if let Ok(date_ctor) = vm.get(vm.global(), "Date") {
        if let Ok(d_m) = vm.construct(date_ctor, &[vm.number(mtime)]) {
            let _ = vm.set(st, "mtime", d_m);
            let _ = vm.set(st, "ctime", d_m);
            let _ = vm.set(st, "birthtime", d_m);
        }
        if let Ok(d_a) = vm.construct(date_ctor, &[vm.number(atime)]) {
            let _ = vm.set(st, "atime", d_a);
        }
    }

    vm.set_method(st, "isFile", 0, move |vm, _, _| Ok(vm.bool(is_file)))?;
    vm.set_method(st, "isDirectory", 0, move |vm, _, _| Ok(vm.bool(is_dir)))?;
    vm.set_method(st, "isSymbolicLink", 0, move |vm, _, _| Ok(vm.bool(is_sym)))?;
    vm.set_method(st, "isFIFO", 0, |vm, _, _| Ok(vm.bool(false)))?;
    vm.set_method(st, "isSocket", 0, |vm, _, _| Ok(vm.bool(false)))?;
    vm.set_method(st, "isBlockDevice", 0, |vm, _, _| Ok(vm.bool(false)))?;
    vm.set_method(st, "isCharacterDevice", 0, |vm, _, _| Ok(vm.bool(false)))?;
    Ok(st)
}

#[derive(Clone)]
struct DirItem {
    name: String,
    is_file: bool,
    is_dir: bool,
    is_sym: bool,
}

fn read_dir_entries(path: &str) -> std::io::Result<Vec<DirItem>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        out.push(DirItem {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_file: ft.is_file(),
            is_dir: ft.is_dir(),
            is_sym: ft.is_symlink(),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn dir_items_to_js(vm: &JsVm, items: Vec<DirItem>, with_types: bool) -> Result<JsValue, JsValue> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if with_types {
            let d = vm.create_object();
            vm.set_str(d, "name", &item.name)?;
            let f = item.is_file;
            let dir = item.is_dir;
            let sym = item.is_sym;
            vm.set_method(d, "isFile", 0, move |vm, _, _| Ok(vm.bool(f)))?;
            vm.set_method(d, "isDirectory", 0, move |vm, _, _| Ok(vm.bool(dir)))?;
            vm.set_method(d, "isSymbolicLink", 0, move |vm, _, _| Ok(vm.bool(sym)))?;
            out.push(d);
        } else {
            out.push(vm.string(&item.name));
        }
    }
    Ok(vm.create_array(&out))
}

fn mkdtemp_impl(prefix: &str) -> std::io::Result<String> {
    use rand::Rng;
    let suffix: String = (0..6)
        .map(|_| {
            const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
            let idx = rand::rng().random_range(0..CHARS.len());
            CHARS[idx] as char
        })
        .collect();
    let dir = format!("{prefix}{suffix}");
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

fn constants_obj(vm: &JsVm) -> Result<JsValue, JsValue> {
    let c = vm.create_object();
    vm.set(c, "F_OK", vm.int32(0))?;
    vm.set(c, "X_OK", vm.int32(1))?;
    vm.set(c, "W_OK", vm.int32(2))?;
    vm.set(c, "R_OK", vm.int32(4))?;
    vm.set(c, "COPYFILE_EXCL", vm.int32(1))?;
    Ok(c)
}

fn dispatch_cb<F, R>(vm: &JsVm, cb: JsRoot, work: F, build: impl FnOnce(&JsVm, R) -> Result<JsValue, JsValue> + 'static) -> Result<JsValue, JsValue>
where
    F: FnOnce() -> Result<R, (String, std::io::Error)> + Send + 'static,
    R: Send + 'static,
{
    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h = host.alloc_handle(true);
    let vm_c = vm.clone();
    let host_c = host.clone();
    host.spawn_local(Box::pin(async move {
        let res = tokio::task::spawn_blocking(work).await;
        host_c.release_handle(h);
        match res {
            Ok(Ok(val)) => {
                if let Ok(js_val) = build(&vm_c, val) {
                    let _ = vm_c.call(cb.value(), vm_c.undefined(), &[vm_c.null(), js_val]);
                }
            }
            Ok(Err((path, err))) => {
                let js_err = io_err(&vm_c, &path, err);
                let _ = vm_c.call(cb.value(), vm_c.undefined(), &[js_err]);
            }
            Err(join_err) => {
                let js_err = vm_c.create_error(ErrorKind::Error, &join_err.to_string(), None);
                let _ = vm_c.call(cb.value(), vm_c.undefined(), &[js_err]);
            }
        }
        vm_c.drain_microtasks();
    }));
    Ok(vm.undefined())
}

pub fn register_fs_promises(vm: &JsVm) -> Result<JsValue, JsValue> {
    let p = vm.create_object();
    vm.set(p, "constants", constants_obj(vm)?)?;

    vm.set_method(p, "readFile", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(1).copied());
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| {
                if let Some(enc_s) = enc {
                    let s = encode_bytes(&bytes, &enc_s)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
                    Ok(vm.string(&s))
                } else {
                    make_buffer(vm, &bytes)
                }
            }) as _)
        })
    })?;

    vm.set_method(p, "writeFile", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(2).copied());
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::write(&path, &bytes)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "appendFile", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(2).copied());
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            use tokio::io::AsyncWriteExt;
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            file.write_all(&bytes)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "mkdir", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let recursive = parse_bool_opt(vm, args.get(1).copied(), "recursive", false);
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let res = if recursive {
                tokio::fs::create_dir_all(&path).await
            } else {
                tokio::fs::create_dir(&path).await
            };
            res.map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "readdir", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let with_types = parse_bool_opt(vm, args.get(1).copied(), "withFileTypes", false);
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let items = tokio::task::spawn_blocking(move || read_dir_entries(&path))
                .await
                .map_err(|e| (None, e.to_string()))?
                .map_err(|e| (io_code(&e), e.to_string()))?;
            Ok(Box::new(move |vm: &JsVm| dir_items_to_js(vm, items, with_types)) as _)
        })
    })?;

    vm.set_method(p, "stat", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| build_stats(vm, &meta)) as _)
        })
    })?;

    vm.set_method(p, "lstat", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let meta = tokio::fs::symlink_metadata(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| build_stats(vm, &meta)) as _)
        })
    })?;

    vm.set_method(p, "rm", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let recursive = parse_bool_opt(vm, args.get(1).copied(), "recursive", false);
        let force = parse_bool_opt(vm, args.get(1).copied(), "force", false);
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::task::spawn_blocking(move || rm_sync_impl(&path, recursive, force))
                .await
                .map_err(|e| (None, e.to_string()))?
                .map_err(|e| (io_code(&e), e.to_string()))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "unlink", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::remove_file(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "rmdir", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::remove_dir(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "rename", 2, |vm, _, args| {
        let from = fs_path_arg(vm, args[0])?;
        let to = fs_path_arg(vm, args[1])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::rename(&from, &to)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{from}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "copyFile", 2, |vm, _, args| {
        let src = fs_path_arg(vm, args[0])?;
        let dst = fs_path_arg(vm, args[1])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::copy(&src, &dst)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{src}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "realpath", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let p = tokio::fs::canonicalize(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            let s = p.to_string_lossy().into_owned();
            Ok(Box::new(move |vm: &JsVm| Ok(vm.string(&s))) as _)
        })
    })?;

    vm.set_method(p, "readlink", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(1).copied()).unwrap_or_else(|| "utf8".to_string());
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let target = tokio::fs::read_link(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            #[cfg(unix)]
            let bytes = {
                use std::os::unix::ffi::OsStrExt;
                target.as_os_str().as_bytes().to_vec()
            };
            #[cfg(not(unix))]
            let bytes = target.to_string_lossy().into_owned().into_bytes();
            Ok(Box::new(move |vm: &JsVm| {
                if enc.eq_ignore_ascii_case("buffer") {
                    make_buffer(vm, &bytes)
                } else {
                    let value = encode_bytes(&bytes, &enc)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
                    Ok(vm.string(&value))
                }
            }) as _)
        })
    })?;

    vm.set_method(p, "mkdtemp", 1, |vm, _, args| {
        let prefix = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            let dir = tokio::task::spawn_blocking(move || mkdtemp_impl(&prefix))
                .await
                .map_err(|e| (None, e.to_string()))?
                .map_err(|e| (io_code(&e), e.to_string()))?;
            Ok(Box::new(move |vm: &JsVm| Ok(vm.string(&dir))) as _)
        })
    })?;

    vm.set_method(p, "access", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let host = runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        spawn_promise(vm, &host, async move {
            tokio::fs::metadata(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(p, "open", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let flags_val = args.get(1).copied();
        let file = open_file_with_flags(vm, &path, flags_val)?;
        let fd = alloc_fd(file);
        let fh = make_file_handle_obj(vm, fd, path)?;
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let _ = cap.resolve(vm, fh);
        Ok(promise)
    })?;

    Ok(p)
}

fn make_file_handle_obj(vm: &JsVm, fd: i32, path: String) -> Result<JsValue, JsValue> {
    let fh = vm.create_object();
    vm.set(fh, "fd", vm.int32(fd))?;
    let p_rf = path.clone();
    vm.set_method(fh, "readFile", 0, move |vm, _, args| {
        let enc = parse_encoding_opt(vm, args.first().copied());
        let bytes = std::fs::read(&p_rf).map_err(|e| io_err(vm, &p_rf, e))?;
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let val = if let Some(enc_s) = enc {
            let s = encode_bytes(&bytes, &enc_s)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            vm.string(&s)
        } else {
            make_buffer(vm, &bytes)?
        };
        let _ = cap.resolve(vm, val);
        Ok(promise)
    })?;
    vm.set_method(fh, "read", 1, move |vm, _, args| {
        let Some(&buf) = args.first() else {
            return vm.throw_type_error("FileHandle.read requires buffer");
        };
        let buf_len = vm.extract_bytes(buf).map_or(0, |b| b.len());
        let off = args.get(1).and_then(|v| v.as_f64()).map_or(0, |n| n.max(0.0) as usize);
        let len = args.get(2).and_then(|v| v.as_f64()).map_or(buf_len.saturating_sub(off), |n| n.max(0.0) as usize);
        let pos = args.get(3).filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64);
        let nread = read_fd_into_js(vm, fd, buf, off, len, pos)?;
        let res = vm.create_object();
        vm.set(res, "bytesRead", vm.int32(nread as i32))?;
        vm.set(res, "buffer", buf)?;
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let _ = cap.resolve(vm, res);
        Ok(promise)
    })?;
    vm.set_method(fh, "write", 1, move |vm, _, args| {
        let data = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = extract_write_bytes(vm, data, None)?;
        let written = OPEN_FDS.with(|m| {
            let mut map = m.borrow_mut();
            let Some(f) = map.get_mut(&fd) else {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "EBADF"));
            };
            f.write(&bytes)
        }).map_err(|e| io_err(vm, &path, e))?;
        let res = vm.create_object();
        vm.set(res, "bytesWritten", vm.int32(written as i32))?;
        vm.set(res, "buffer", data)?;
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let _ = cap.resolve(vm, res);
        Ok(promise)
    })?;
    vm.set_method(fh, "stat", 0, move |vm, _, _| {
        let meta = OPEN_FDS.with(|m| {
            let map = m.borrow();
            let Some(f) = map.get(&fd) else {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "EBADF"));
            };
            f.metadata()
        }).map_err(|e| io_err(vm, "", e))?;
        let st = build_stats(vm, &meta)?;
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let _ = cap.resolve(vm, st);
        Ok(promise)
    })?;
    vm.set_method(fh, "close", 0, move |vm, _, _| {
        OPEN_FDS.with(|m| {
            m.borrow_mut().remove(&fd);
        });
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        let _ = cap.resolve(vm, vm.undefined());
        Ok(promise)
    })?;
    Ok(fh)
}

fn read_fd_into_js(
    vm: &JsVm,
    fd: i32,
    buf: JsValue,
    off: usize,
    len: usize,
    pos: Option<u64>,
) -> Result<usize, JsValue> {
    let max_cap = vm.extract_bytes(buf).map_or(0, |b| b.len());
    let actual_len = len.min(max_cap.saturating_sub(off));
    let mut tmp = vec![0u8; actual_len];
    let nread = OPEN_FDS.with(|m| {
        let mut map = m.borrow_mut();
        let Some(f) = map.get_mut(&fd) else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "EBADF: bad file descriptor"));
        };
        if let Some(p) = pos {
            f.seek(SeekFrom::Start(p))?;
        }
        f.read(&mut tmp)
    }).map_err(|e| io_err(vm, "", e))?;
    if nread > 0 {
        vm.write_bytes(buf, off, &tmp[..nread]);
    }
    Ok(nread)
}

fn rm_sync_impl(path: &str, recursive: bool, force: bool) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                if recursive {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_dir(path)
                }
            } else {
                std::fs::remove_file(path)
            }
        }
        Err(e) if force && e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn register_fs(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set(obj, "constants", constants_obj(vm)?)?;
    vm.set(obj, "promises", register_fs_promises(vm)?)?;

    // Sync methods
    vm.set_method(obj, "readFileSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(1).copied());
        let bytes = std::fs::read(&path).map_err(|e| io_err(vm, &path, e))?;
        if let Some(enc_s) = enc {
            let s = encode_bytes(&bytes, &enc_s)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
            Ok(vm.string(&s))
        } else {
            make_buffer(vm, &bytes)
        }
    })?;

    vm.set_method(obj, "writeFileSync", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(2).copied());
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        std::fs::write(&path, &bytes).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "appendFileSync", 2, |vm, _, args| {
        use std::io::Write;
        let path = fs_path_arg(vm, args[0])?;
        let enc = parse_encoding_opt(vm, args.get(2).copied());
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| io_err(vm, &path, e))?;
        f.write_all(&bytes).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "existsSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        Ok(vm.bool(std::path::Path::new(&path).exists()))
    })?;

    vm.set_method(obj, "mkdirSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let recursive = parse_bool_opt(vm, args.get(1).copied(), "recursive", false);
        let res = if recursive {
            std::fs::create_dir_all(&path)
        } else {
            std::fs::create_dir(&path)
        };
        res.map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "readdirSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let with_types = parse_bool_opt(vm, args.get(1).copied(), "withFileTypes", false);
        let items = read_dir_entries(&path).map_err(|e| io_err(vm, &path, e))?;
        dir_items_to_js(vm, items, with_types)
    })?;

    vm.set_method(obj, "statSync", 1, |vm, _, args| {
        stat_sync_with_opts(vm, args, true)
    })?;

    vm.set_method(obj, "lstatSync", 1, |vm, _, args| {
        stat_sync_with_opts(vm, args, false)
    })?;

    vm.set_method(obj, "rmSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let recursive = parse_bool_opt(vm, args.get(1).copied(), "recursive", false);
        let force = parse_bool_opt(vm, args.get(1).copied(), "force", false);
        rm_sync_impl(&path, recursive, force).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "unlinkSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        std::fs::remove_file(&path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "rmdirSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        std::fs::remove_dir(&path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "renameSync", 2, |vm, _, args| {
        let from = fs_path_arg(vm, args[0])?;
        let to = fs_path_arg(vm, args[1])?;
        std::fs::rename(&from, &to).map_err(|e| io_err(vm, &from, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "copyFileSync", 2, |vm, _, args| {
        let src = fs_path_arg(vm, args[0])?;
        let dst = fs_path_arg(vm, args[1])?;
        std::fs::copy(&src, &dst).map_err(|e| io_err(vm, &src, e))?;
        Ok(vm.undefined())
    })?;

    let realpath_sync = vm.create_function("realpathSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let p = std::fs::canonicalize(&path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.string(&p.to_string_lossy()))
    })?;
    vm.set(realpath_sync, "native", realpath_sync)?;
    vm.set(obj, "realpathSync", realpath_sync)?;

    vm.set_method(obj, "mkdtempSync", 1, |vm, _, args| {
        let prefix = fs_path_arg(vm, args[0])?;
        let d = mkdtemp_impl(&prefix).map_err(|e| io_err(vm, &prefix, e))?;
        Ok(vm.string(&d))
    })?;

    vm.set_method(obj, "accessSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        std::fs::metadata(&path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "chmodSync", 2, |vm, _, args| {
        use std::os::unix::fs::PermissionsExt;
        let path = fs_path_arg(vm, args[0])?;
        let mode = args[1].as_f64().unwrap_or(0o644 as f64) as u32;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "chownSync", 3, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let uid = args[1].as_f64().unwrap_or(0.0) as u32;
        let gid = args[2].as_f64().unwrap_or(0.0) as u32;
        std::os::unix::fs::chown(&path, Some(uid), Some(gid)).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "fsyncSync", 1, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let file = OPEN_FDS.with(|m| m.borrow().get(&fd).and_then(|f| f.try_clone().ok()));
        match file {
            Some(file) => file.sync_all().map_err(|e| io_err(vm, &format!("fd:{fd}"), e))?,
            None => return Err(io_err(vm, &format!("fd:{fd}"), std::io::Error::from_raw_os_error(libc::EBADF))),
        }
        Ok(vm.undefined())
    })?;

    // Callback async methods
    vm.set_method(obj, "readFile", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))?
            .root();
        let opt = if args.len() > 2 { args.get(1).copied() } else { None };
        let enc = parse_encoding_opt(vm, opt);
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::fs::read(&p_clone).map_err(|e| (p_clone, e)),
            move |vm, bytes| {
                if let Some(enc_s) = enc {
                    let s = encode_bytes(&bytes, &enc_s)
                        .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?;
                    Ok(vm.string(&s))
                } else {
                    make_buffer(vm, &bytes)
                }
            },
        )
    })?;

    vm.set_method(obj, "writeFile", 3, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))?
            .root();
        let opt = if args.len() > 3 { args.get(2).copied() } else { None };
        let enc = parse_encoding_opt(vm, opt);
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::fs::write(&p_clone, &bytes).map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    fn extract_cb(vm: &JsVm, args: &[JsValue]) -> Result<JsRoot, JsValue> {
        args.last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))
            .map(|v| v.root())
    }

    for (name, follow) in [("stat", true), ("lstat", false)] {
        vm.set_method(obj, name, 2, move |vm, _, args| {
            let path = fs_path_arg(vm, args[0])?;
            let cb = args
                .last()
                .filter(|v| v.is_function())
                .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))?
                .root();
            let p_clone = path.clone();
            dispatch_cb(
                vm,
                cb,
                move || {
                    if follow {
                        std::fs::metadata(&p_clone)
                    } else {
                        std::fs::symlink_metadata(&p_clone)
                    }
                    .map_err(|e| (p_clone, e))
                },
                |vm, meta| build_stats(vm, &meta),
            )
        })?;
    }

    vm.set_method(obj, "readdir", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))?
            .root();
        let opt = if args.len() > 2 { args.get(1).copied() } else { None };
        let with_types = parse_bool_opt(vm, opt, "withFileTypes", false);
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || read_dir_entries(&p_clone).map_err(|e| (p_clone, e)),
            move |vm, items| dir_items_to_js(vm, items, with_types),
        )
    })?;

    vm.set_method(obj, "unlink", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::fs::remove_file(&p_clone).map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "mkdir", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let opt = if args.len() > 2 { args.get(1).copied() } else { None };
        let recursive = parse_bool_opt(vm, opt, "recursive", false);
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                if recursive {
                    std::fs::create_dir_all(&p_clone)
                } else {
                    std::fs::create_dir(&p_clone)
                }
                .map_err(|e| (p_clone, e))
            },
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "rmdir", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::fs::remove_dir(&p_clone).map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "rm", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let opt = if args.len() > 2 { args.get(1).copied() } else { None };
        let recursive = parse_bool_opt(vm, opt, "recursive", false);
        let force = parse_bool_opt(vm, opt, "force", false);
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || rm_sync_impl(&p_clone, recursive, force).map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "open", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let flags_arg = if args.len() > 2 { args.get(1).copied() } else { None };
        let flags_str = match flags_arg {
            Some(v) if v.is_number() => Err(v.as_f64().unwrap_or(0.0) as i32),
            Some(v) if v.is_string() => Ok(vm.to_utf8(v)?),
            _ => Ok("r".to_string()),
        };
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                let mut opts = std::fs::OpenOptions::new();
                match &flags_str {
                    Err(f) => {
                        #[cfg(unix)]
                        {
                            let acc = f & libc::O_ACCMODE;
                            opts.read(acc == libc::O_RDONLY || acc == libc::O_RDWR);
                            opts.write(acc == libc::O_WRONLY || acc == libc::O_RDWR);
                            if (f & libc::O_CREAT) != 0 {
                                opts.create(true);
                            }
                            if (f & libc::O_TRUNC) != 0 {
                                opts.truncate(true);
                            }
                            if (f & libc::O_APPEND) != 0 {
                                opts.append(true);
                            }
                            if (f & libc::O_EXCL) != 0 {
                                opts.create_new(true);
                            }
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = f;
                            opts.read(true);
                        }
                    }
                    Ok(s) => match s.as_str() {
                        "r" => { opts.read(true); }
                        "r+" => { opts.read(true).write(true); }
                        "w" => { opts.write(true).create(true).truncate(true); }
                        "wx" => { opts.write(true).create_new(true); }
                        "w+" => { opts.read(true).write(true).create(true).truncate(true); }
                        "wx+" => { opts.read(true).write(true).create_new(true); }
                        "a" => { opts.append(true).create(true); }
                        "ax" => { opts.append(true).create_new(true); }
                        "a+" => { opts.read(true).append(true).create(true); }
                        _ => { opts.read(true); }
                    },
                }
                opts.open(&p_clone).map_err(|e| (p_clone, e))
            },
            |vm, file| Ok(vm.int32(alloc_fd(file))),
        )
    })?;

    vm.set_method(obj, "close", 2, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let cb = extract_cb(vm, args)?;
        let existed = OPEN_FDS.with(|m| m.borrow_mut().remove(&fd).is_some());
        dispatch_cb(
            vm,
            cb,
            move || {
                if existed {
                    Ok(())
                } else {
                    Err((
                        format!("fd:{fd}"),
                        std::io::Error::from_raw_os_error(libc::EBADF),
                    ))
                }
            },
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "fstat", 2, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let cb = extract_cb(vm, args)?;
        let file = OPEN_FDS.with(|m| {
            m.borrow()
                .get(&fd)
                .and_then(|f| f.try_clone().ok())
        });
        dispatch_cb(
            vm,
            cb,
            move || match file {
                Some(f) => f.metadata().map_err(|e| (format!("fd:{fd}"), e)),
                None => Err((
                    format!("fd:{fd}"),
                    std::io::Error::from_raw_os_error(libc::EBADF),
                )),
            },
            |vm, meta| build_stats(vm, &meta),
        )
    })?;

    vm.set_method(obj, "exists", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let exists = std::path::Path::new(&path).exists();
        let wrapper = vm.create_function("existsCb", 0, move |vm, _, _| {
            let _ = vm.call(cb.value(), vm.undefined(), &[vm.bool(exists)]);
            Ok(vm.undefined())
        })?;
        let qm = vm.get(vm.global(), "queueMicrotask")?;
        vm.call(qm, vm.undefined(), &[wrapper])?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "rename", 3, |vm, _, args| {
        let src = fs_path_arg(vm, args[0])?;
        let dst = fs_path_arg(vm, args[1])?;
        let cb = extract_cb(vm, args)?;
        dispatch_cb(
            vm,
            cb,
            move || std::fs::rename(&src, &dst).map_err(|e| (src, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "copyFile", 3, |vm, _, args| {
        let src = fs_path_arg(vm, args[0])?;
        let dst = fs_path_arg(vm, args[1])?;
        let cb = extract_cb(vm, args)?;
        dispatch_cb(
            vm,
            cb,
            move || std::fs::copy(&src, &dst).map(|_| ()).map_err(|e| (src, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "access", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::fs::metadata(&p_clone).map(|_| ()).map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "mkdtemp", 2, |vm, _, args| {
        let prefix = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        dispatch_cb(
            vm,
            cb,
            move || mkdtemp_impl(&prefix).map_err(|e| (prefix, e)),
            |vm, dir| Ok(vm.string(&dir)),
        )
    })?;

    vm.set_method(obj, "appendFile", 3, |vm, _, args| {
        use std::io::Write;
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let opt = if args.len() > 3 { args.get(2).copied() } else { None };
        let enc = parse_encoding_opt(vm, opt);
        let bytes = extract_write_bytes(vm, args[1], enc.as_deref())?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&p_clone)
                    .and_then(|mut f| f.write_all(&bytes))
                    .map_err(|e| (p_clone, e))
            },
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "chmod", 3, |vm, _, args| {
        use std::os::unix::fs::PermissionsExt;
        let path = fs_path_arg(vm, args[0])?;
        let mode = args[1].as_f64().unwrap_or(0o644 as f64) as u32;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                std::fs::set_permissions(&p_clone, std::fs::Permissions::from_mode(mode))
                    .map_err(|e| (p_clone, e))
            },
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "chown", 4, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let uid = args[1].as_f64().unwrap_or(0.0) as u32;
        let gid = args[2].as_f64().unwrap_or(0.0) as u32;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || std::os::unix::fs::chown(&p_clone, Some(uid), Some(gid))
                .map_err(|e| (p_clone, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "fsync", 2, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let cb = extract_cb(vm, args)?;
        let file = OPEN_FDS.with(|m| m.borrow().get(&fd).and_then(|f| f.try_clone().ok()));
        dispatch_cb(
            vm,
            cb,
            move || match file {
                Some(file) => file.sync_all().map_err(|e| (format!("fd:{fd}"), e)),
                None => Err((format!("fd:{fd}"), std::io::Error::from_raw_os_error(libc::EBADF))),
            },
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "readlinkSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let target = std::fs::read_link(&path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.string(&target.to_string_lossy()))
    })?;

    vm.set_method(obj, "readlink", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                std::fs::read_link(&p_clone)
                    .map(|p| p.to_string_lossy().into_owned())
                    .map_err(|e| (p_clone, e))
            },
            |vm, resolved| Ok(vm.string(&resolved)),
        )
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "symlinkSync", 2, |vm, _, args| {
        let target = fs_path_arg(vm, args[0])?;
        let path = fs_path_arg(vm, args[1])?;
        std::os::unix::fs::symlink(&target, &path).map_err(|e| io_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    #[cfg(unix)]
    vm.set_method(obj, "symlink", 3, |vm, _, args| {
        let target = fs_path_arg(vm, args[0])?;
        let path = fs_path_arg(vm, args[1])?;
        let cb = extract_cb(vm, args)?;
        dispatch_cb(
            vm,
            cb,
            move || std::os::unix::fs::symlink(&target, &path).map_err(|e| (path, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    vm.set_method(obj, "link", 3, |vm, _, args| {
        let existing = fs_path_arg(vm, args[0])?;
        let new_p = fs_path_arg(vm, args[1])?;
        let cb = extract_cb(vm, args)?;
        dispatch_cb(
            vm,
            cb,
            move || std::fs::hard_link(&existing, &new_p).map_err(|e| (existing, e)),
            |vm, _| Ok(vm.undefined()),
        )
    })?;

    let realpath_fn = vm.create_function("realpath", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let cb = extract_cb(vm, args)?;
        let p_clone = path.clone();
        dispatch_cb(
            vm,
            cb,
            move || {
                std::fs::canonicalize(&p_clone)
                    .map(|p| p.to_string_lossy().into_owned())
                    .map_err(|e| (p_clone, e))
            },
            |vm, resolved| Ok(vm.string(&resolved)),
        )
    })?;
    vm.set(realpath_fn, "native", realpath_fn)?;
    vm.set(obj, "realpath", realpath_fn)?;

    // FD-based sync operations & Stats / ReadStream / watch helpers
    let stats_ctor = vm.create_constructor("Stats", 0, |_vm, this, _| Ok(this))?;
    vm.set(obj, "Stats", stats_ctor)?;

    let read_stream_ctor = vm.create_constructor("ReadStream", 1, |vm, _this, args| {
        let path = fs_path_arg(vm, args.first().copied().unwrap_or_else(JsValue::undefined))?;
        crate::fs::open_read_stream(vm, path)
    })?;
    vm.set(obj, "ReadStream", read_stream_ctor)?;

    vm.set_method(obj, "openSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let file = open_file_with_flags(vm, &path, args.get(1).copied())?;
        Ok(vm.int32(alloc_fd(file)))
    })?;

    vm.set_method(obj, "closeSync", 1, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        OPEN_FDS.with(|m| {
            m.borrow_mut().remove(&fd);
        });
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "readSync", 2, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let buf = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let buf_len = vm.extract_bytes(buf).map_or(0, |b| b.len());
        let (off, len, pos) = if let Some(&third) = args.get(2) {
            if third.is_object_like() && !third.is_null() {
                let off = vm.get(third, "offset").ok().and_then(|v| v.as_f64()).map_or(0, |n| n.max(0.0) as usize);
                let len = vm.get(third, "length").ok().and_then(|v| v.as_f64()).map_or(buf_len.saturating_sub(off), |n| n.max(0.0) as usize);
                let pos = vm.get(third, "position").ok().filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64);
                (off, len, pos)
            } else {
                let off = third.as_f64().map_or(0, |n| n.max(0.0) as usize);
                let len = args.get(3).and_then(|v| v.as_f64()).map_or(buf_len.saturating_sub(off), |n| n.max(0.0) as usize);
                let pos = args.get(4).filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64);
                (off, len, pos)
            }
        } else {
            (0, buf_len, None)
        };
        let nread = read_fd_into_js(vm, fd, buf, off, len, pos)?;
        Ok(vm.int32(nread as i32))
    })?;

    vm.set_method(obj, "writeSync", 2, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let data = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let is_string = data.is_string();
        let enc = if is_string {
            parse_encoding_opt(vm, args.get(3).copied())
        } else {
            None
        };
        let bytes = extract_write_bytes(vm, data, enc.as_deref())?;

        let (off, len, pos) = if is_string {
            let pos = args
                .get(2)
                .filter(|v| !v.is_nullish())
                .and_then(|v| v.as_f64())
                .map(|n| n.max(0.0) as u64);
            (0, bytes.len(), pos)
        } else if let Some(&third) = args.get(2) {
            if third.is_object_like() && !third.is_null() {
                let off = vm
                    .get(third, "offset")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .map_or(0, |n| n.max(0.0) as usize);
                let len = vm
                    .get(third, "length")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .map_or(bytes.len().saturating_sub(off), |n| n.max(0.0) as usize);
                let pos = vm
                    .get(third, "position")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| v.as_f64())
                    .map(|n| n.max(0.0) as u64);
                (off, len, pos)
            } else {
                let off = third
                    .as_f64()
                    .map_or(0, |n| n.max(0.0) as usize);
                let len = args
                    .get(3)
                    .and_then(|v| v.as_f64())
                    .map_or(bytes.len().saturating_sub(off), |n| n.max(0.0) as usize);
                let pos = args
                    .get(4)
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| v.as_f64())
                    .map(|n| n.max(0.0) as u64);
                (off, len, pos)
            }
        } else {
            (0, bytes.len(), None)
        };

        let start = off.min(bytes.len());
        let end = start.saturating_add(len).min(bytes.len());
        let write_slice = &bytes[start..end];
        if fd == 0 {
            return Err(vm.create_error(ErrorKind::Error, "EBADF: bad file descriptor", Some("EBADF")));
        }

        let write_result = if fd == 1 {
            std::io::stdout().lock().write(write_slice)
        } else if fd == 2 {
            std::io::stderr().lock().write(write_slice)
        } else {
            OPEN_FDS.with(|m| {
                let mut map = m.borrow_mut();
                let Some(file) = map.get_mut(&fd) else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "EBADF: bad file descriptor",
                    ));
                };
                if let Some(position) = pos {
                    file.seek(SeekFrom::Start(position))?;
                }
                file.write(write_slice)
            })
        };
        let written = write_result.map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidInput && e.to_string().starts_with("EBADF") {
                vm.create_error(ErrorKind::Error, &e.to_string(), Some("EBADF"))
            } else {
                io_err(vm, "", e)
            }
        })?;
        Ok(vm.int32(written as i32))
    })?;

    vm.set_method(obj, "write", 5, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
        let data = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let is_string = data.is_string();
        let callback = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback must be a function", None))?
            .root();
        let encoding = if is_string { parse_encoding_opt(vm, args.get(3).copied()) } else { None };
        let bytes = extract_write_bytes(vm, data, encoding.as_deref())?;
        let (offset, length, position) = if is_string {
            (
                0,
                bytes.len(),
                args.get(2).filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64),
            )
        } else if let Some(third) = args.get(2) {
            if third.is_object_like() && !third.is_null() {
                let offset = vm.get(*third, "offset").ok().and_then(|v| v.as_f64()).map_or(0, |n| n.max(0.0) as usize);
                let length = vm.get(*third, "length").ok().and_then(|v| v.as_f64()).map_or(bytes.len().saturating_sub(offset), |n| n.max(0.0) as usize);
                let position = vm.get(*third, "position").ok().filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64);
                (offset, length, position)
            } else {
                let offset = third.as_f64().map_or(0, |n| n.max(0.0) as usize);
                let length = args.get(3).and_then(|v| v.as_f64()).map_or(bytes.len().saturating_sub(offset), |n| n.max(0.0) as usize);
                let position = args.get(4).filter(|v| !v.is_nullish()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as u64);
                (offset, length, position)
            }
        } else {
            (0, bytes.len(), None)
        };
        let start = offset.min(bytes.len());
        let end = start.saturating_add(length).min(bytes.len());
        let data = bytes[start..end].to_vec();
        let file = OPEN_FDS.with(|m| m.borrow().get(&fd).and_then(|f| f.try_clone().ok()));
        dispatch_cb(
            vm,
            callback,
            move || {
                let Some(mut file) = file else {
                    return Err((format!("fd:{fd}"), std::io::Error::from_raw_os_error(libc::EBADF)));
                };
                if let Some(position) = position {
                    file.seek(SeekFrom::Start(position)).map_err(|e| (format!("fd:{fd}"), e))?;
                }
                file.write(&data).map_err(|e| (format!("fd:{fd}"), e))
            },
            |vm, written| Ok(vm.int32(written as i32)),
        )
    })?;

    vm.set_method(obj, "linkSync", 2, |vm, _, args| {
        let existing = fs_path_arg(vm, args[0])?;
        let new_p = fs_path_arg(vm, args[1])?;
        std::fs::hard_link(&existing, &new_p).map_err(|e| io_err(vm, &existing, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "statfsSync", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let out = vm.create_object();
        #[cfg(unix)]
        {
            let cpath = std::ffi::CString::new(path.as_str())
                .map_err(|_| vm.create_error(ErrorKind::TypeError, "Invalid path", None))?;
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            let rc = unsafe { libc::statvfs(cpath.as_ptr(), &mut st) };
            if rc != 0 {
                return Err(io_err(vm, &path, std::io::Error::last_os_error()));
            }
            vm.set(out, "type", vm.number(st.f_fsid as f64))?;
            vm.set(out, "bsize", vm.number(st.f_bsize as f64))?;
            vm.set(out, "blocks", vm.number(st.f_blocks as f64))?;
            vm.set(out, "bfree", vm.number(st.f_bfree as f64))?;
            vm.set(out, "bavail", vm.number(st.f_bavail as f64))?;
            vm.set(out, "files", vm.number(st.f_files as f64))?;
            vm.set(out, "ffree", vm.number(st.f_ffree as f64))?;
        }
        Ok(out)
    })?;

    vm.set_method(obj, "watch", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let watcher = vm.create_object();
        attach_emitter_methods(vm, watcher)?;
        if let Some(&cb) = args.last().filter(|v| v.is_function()) {
            let on_fn = vm.get(watcher, "on")?;
            vm.call(on_fn, watcher, &[vm.string("change"), cb])?;
        }
        let closed = Rc::new(RefCell::new(false));
        let host_opt = runtime_host(vm);
        let handle_cell = Rc::new(RefCell::new(
            host_opt.as_ref().map(|h| h.alloc_handle(false)),
        ));
        if let Some(host) = host_opt {
            let closed_c = closed.clone();
            let hc = handle_cell.clone();
            let host_c = host.clone();
            let w_root = watcher.root();
            let vm_c = vm.clone();
            let watch_path = path.clone();
            host.spawn_local(Box::pin(async move {
                let mut prev = std::fs::metadata(&watch_path).and_then(|m| m.modified()).ok();
                let mut interval = tokio::time::interval(std::time::Duration::from_millis(250));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    if *closed_c.borrow() {
                        break;
                    }
                    let cur = std::fs::metadata(&watch_path).and_then(|m| m.modified()).ok();
                    if cur != prev {
                        prev = cur;
                        let fname = std::path::Path::new(&watch_path)
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let _ = emit_native_event(
                            &vm_c,
                            w_root.value(),
                            "change",
                            &[vm_c.string("change"), vm_c.string(&fname)],
                        );
                        vm_c.drain_microtasks();
                    }
                }
                if let Some(id) = hc.borrow_mut().take() {
                    host_c.release_handle(id);
                }
            }));
        }
        let closed_close = closed;
        let hc_close = handle_cell.clone();
        vm.set_method(watcher, "close", 0, move |vm, this, _| {
            *closed_close.borrow_mut() = true;
            if let (Some(h), Some(id)) = (runtime_host(vm), hc_close.borrow_mut().take()) {
                h.release_handle(id);
            }
            let _ = emit_native_event(vm, this, "close", &[]);
            Ok(vm.undefined())
        })?;
        let hc_ref = handle_cell.clone();
        vm.set_method(watcher, "ref", 0, move |vm, this, _| {
            if let (Some(h), Some(id)) = (runtime_host(vm), *hc_ref.borrow()) {
                h.set_handle_ref(id, true);
            }
            Ok(this)
        })?;
        let hc_unref = handle_cell;
        vm.set_method(watcher, "unref", 0, move |vm, this, _| {
            if let (Some(h), Some(id)) = (runtime_host(vm), *hc_unref.borrow()) {
                h.set_handle_ref(id, false);
            }
            Ok(this)
        })?;
        Ok(watcher)
    })?;

    vm.set_method(obj, "watchFile", 2, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        let watcher = vm.create_object();
        let cb_opt = args.last().filter(|v| v.is_function()).copied().map(|v| v.root());
        if let (Some(cb), Some(host)) = (cb_opt, runtime_host(vm)) {
            let hid = host.alloc_handle(false);
            FILE_WATCHERS.with(|m| {
                m.borrow_mut().entry(path.clone()).or_default().push(hid);
            });
            let host_c = host.clone();
            let vm_c = vm.clone();
            host.spawn_local(Box::pin(async move {
                let mut prev = std::fs::metadata(&path).ok();
                let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    let still_active = FILE_WATCHERS.with(|m| {
                        m.borrow().get(&path).is_some_and(|v| v.contains(&hid))
                    });
                    if !still_active {
                        break;
                    }
                    let cur = std::fs::metadata(&path).ok();
                    let changed = match (&prev, &cur) {
                        (Some(a), Some(b)) => a.modified().ok() != b.modified().ok() || a.len() != b.len(),
                        (None, Some(_)) | (Some(_), None) => true,
                        _ => false,
                    };
                    if changed {
                        if let (Some(pm), Some(cm)) = (&prev, &cur) {
                            if let (Ok(ps), Ok(cs)) = (build_stats(&vm_c, pm), build_stats(&vm_c, cm)) {
                                let _ = vm_c.call(cb.value(), vm_c.undefined(), &[cs, ps]);
                            }
                        }
                        prev = cur;
                        vm_c.drain_microtasks();
                    }
                }
                host_c.release_handle(hid);
            }));
        }
        Ok(watcher)
    })?;

    vm.set_method(obj, "unwatchFile", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let removed = FILE_WATCHERS.with(|m| m.borrow_mut().remove(&path)).unwrap_or_default();
        if let Some(host) = runtime_host(vm) {
            for id in removed {
                host.release_handle(id);
            }
        }
        Ok(vm.undefined())
    })?;

    // Stream helpers backed by node:stream Readable/Writable + async file I/O
    vm.set_method(obj, "createReadStream", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        crate::fs::open_read_stream(vm, path)
    })?;

    vm.set_method(obj, "createWriteStream", 1, |vm, _, args| {
        let path = fs_path_arg(vm, args[0])?;
        crate::stream_net_http::create_file_write_stream(vm, path)
    })?;

    Ok(obj)
}

pub fn open_read_stream(vm: &JsVm, path: String) -> Result<JsValue, JsValue> {
    let rs = crate::stream_net_http::create_readable_stream(vm)?;
    let rs_root = Rc::new(rs.root());
    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h = host.alloc_handle(true);
    let vm_c = vm.clone();
    let host_c = host.clone();
    host.spawn_local(Box::pin(async move {
        let res = tokio::fs::read(&path).await;
        host_c.release_handle(h);
        match res {
            Ok(bytes) => {
                if let Ok(buf) = make_buffer(&vm_c, &bytes) {
                    let _ = emit_native_event(&vm_c, rs_root.value(), "data", &[buf]);
                }
                let _ = emit_native_event(&vm_c, rs_root.value(), "end", &[]);
                let _ = emit_native_event(&vm_c, rs_root.value(), "close", &[]);
            }
            Err(e) => {
                let err = io_err(&vm_c, &path, e);
                let _ = emit_native_event(&vm_c, rs_root.value(), "error", &[err]);
            }
        }
        vm_c.drain_microtasks();
    }));
    Ok(rs)
}
