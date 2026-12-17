use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsValue, JsVm};
use std::rc::Rc;

pub fn register_eno_fs(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // Sync APIs
    vm.set_method(obj, "readTextSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        std::fs::read_to_string(&path)
            .map(|s| vm.string(&s))
            .map_err(|e| fs_err(vm, &path, e))
    })?;

    vm.set_method(obj, "readBytesSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let bytes = std::fs::read(&path).map_err(|e| fs_err(vm, &path, e))?;
        vm.create_uint8_array(&bytes)
    })?;

    vm.set_method(obj, "writeTextSync", 2, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let data = req_str(vm, args, 1, "data")?;
        std::fs::write(&path, data.as_bytes()).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "writeBytesSync", 2, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let val = args.get(1).copied().ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "writeBytesSync requires data argument", None)
        })?;
        let bytes = vm.extract_bytes(val).ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "Expected Uint8Array/ArrayBuffer", None)
        })?;
        std::fs::write(&path, &bytes).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "appendTextSync", 2, |vm, _this, args| {
        use std::io::Write;
        let path = req_str(vm, args, 0, "path")?;
        let data = req_str(vm, args, 1, "data")?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| fs_err(vm, &path, e))?;
        f.write_all(data.as_bytes()).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "existsSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        Ok(vm.bool(std::path::Path::new(&path).exists()))
    })?;

    vm.set_method(obj, "mkdirSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let recursive = opt_bool_field(vm, args.get(1).copied(), "recursive").unwrap_or(true);
        let res = if recursive {
            std::fs::create_dir_all(&path)
        } else {
            std::fs::create_dir(&path)
        };
        res.map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "readDirSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let entries = collect_readdir(&path).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.create_array(&entries.into_iter().map(|s| vm.string(&s)).collect::<Vec<_>>()))
    })?;

    vm.set_method(obj, "statSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let meta = std::fs::metadata(&path).map_err(|e| fs_err(vm, &path, e))?;
        build_stat_obj(vm, &meta)
    })?;

    vm.set_method(obj, "removeSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let recursive = opt_bool_field(vm, args.get(1).copied(), "recursive").unwrap_or(true);
        remove_path_sync(&path, recursive).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "copySync", 2, |vm, _this, args| {
        let src = req_str(vm, args, 0, "src")?;
        let dst = req_str(vm, args, 1, "dst")?;
        std::fs::copy(&src, &dst).map_err(|e| fs_err(vm, &src, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "renameSync", 2, |vm, _this, args| {
        let from = req_str(vm, args, 0, "from")?;
        let to = req_str(vm, args, 1, "to")?;
        std::fs::rename(&from, &to).map_err(|e| fs_err(vm, &from, e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "realpathSync", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let p = std::fs::canonicalize(&path).map_err(|e| fs_err(vm, &path, e))?;
        Ok(vm.string(&p.to_string_lossy()))
    })?;

    // Async Promise-backed APIs
    vm.set_method(obj, "readText", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            let text = tokio::fs::read_to_string(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| Ok(vm.string(&text))) as _)
        })
    })?;

    vm.set_method(obj, "readBytes", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            let data = tokio::fs::read(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| vm.create_uint8_array(&data)) as _)
        })
    })?;

    vm.set_method(obj, "writeText", 2, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let text = req_str(vm, args, 1, "data")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            tokio::fs::write(&path, text.as_bytes())
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(obj, "writeBytes", 2, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let val = args.get(1).copied().ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "writeBytes requires bytes", None)
        })?;
        let bytes = vm.extract_bytes(val).ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "Expected Uint8Array/ArrayBuffer", None)
        })?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            tokio::fs::write(&path, &bytes)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(obj, "exists", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            let exists = tokio::fs::try_exists(&path).await.unwrap_or(false);
            Ok(Box::new(move |vm: &JsVm| Ok(vm.bool(exists))) as _)
        })
    })?;

    vm.set_method(obj, "mkdir", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let recursive = opt_bool_field(vm, args.get(1).copied(), "recursive").unwrap_or(true);
        let host = need_host(vm)?;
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

    vm.set_method(obj, "readDir", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            let mut rd = tokio::fs::read_dir(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            let mut names = Vec::new();
            while let Some(entry) = rd.next_entry().await.map_err(|e| (io_code(&e), e.to_string()))? {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            names.sort();
            Ok(Box::new(move |vm: &JsVm| {
                let vals: Vec<JsValue> = names.into_iter().map(|n| vm.string(&n)).collect();
                Ok(vm.create_array(&vals))
            }) as _)
        })
    })?;

    vm.set_method(obj, "stat", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{path}'")))?;
            Ok(Box::new(move |vm: &JsVm| build_stat_obj(vm, &meta)) as _)
        })
    })?;

    vm.set_method(obj, "remove", 1, |vm, _this, args| {
        let path = req_str(vm, args, 0, "path")?;
        let recursive = opt_bool_field(vm, args.get(1).copied(), "recursive").unwrap_or(true);
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            tokio::task::spawn_blocking(move || remove_path_sync(&path, recursive))
                .await
                .map_err(|e| (None, e.to_string()))?
                .map_err(|e| (io_code(&e), e.to_string()))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(obj, "rename", 2, |vm, _this, args| {
        let from = req_str(vm, args, 0, "from")?;
        let to = req_str(vm, args, 1, "to")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            tokio::fs::rename(&from, &to)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{from}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    vm.set_method(obj, "copy", 2, |vm, _this, args| {
        let src = req_str(vm, args, 0, "src")?;
        let dst = req_str(vm, args, 1, "dst")?;
        let host = need_host(vm)?;
        spawn_promise(vm, &host, async move {
            tokio::fs::copy(&src, &dst)
                .await
                .map_err(|e| (io_code(&e), format!("{e}: '{src}'")))?;
            Ok(Box::new(|vm: &JsVm| Ok(vm.undefined())) as _)
        })
    })?;

    Ok(obj)
}

fn collect_readdir(path: &str) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path)? {
        out.push(entry?.file_name().to_string_lossy().into_owned());
    }
    out.sort();
    Ok(out)
}

fn remove_path_sync(path: &str, recursive: bool) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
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

fn build_stat_obj(vm: &JsVm, meta: &std::fs::Metadata) -> Result<JsValue, JsValue> {
    let st = vm.create_object();
    vm.set(st, "size", vm.number(meta.len() as f64))?;
    vm.set(st, "isFile", vm.bool(meta.is_file()))?;
    vm.set(st, "isDirectory", vm.bool(meta.is_dir()))?;
    vm.set(st, "isSymlink", vm.bool(meta.file_type().is_symlink()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    vm.set(st, "mtimeMs", vm.number(mtime))?;
    Ok(st)
}

fn req_str(vm: &JsVm, args: &[JsValue], idx: usize, name: &str) -> Result<String, JsValue> {
    let Some(&val) = args.get(idx) else {
        return vm.throw_type_error(&format!("Missing required string argument '{name}'"));
    };
    vm.to_utf8(val)
}

fn opt_bool_field(vm: &JsVm, obj: Option<JsValue>, key: &str) -> Option<bool> {
    let o = obj?;
    if !o.is_object_like() {
        return None;
    }
    vm.get(o, key).ok().filter(|v| !v.is_undefined()).map(|v| v.to_bool())
}

fn io_code(e: &std::io::Error) -> Option<String> {
    use std::io::ErrorKind as K;
    let code = match e.kind() {
        K::NotFound => "ENOENT",
        K::PermissionDenied => "EACCES",
        K::AlreadyExists => "EEXIST",
        K::IsADirectory => "EISDIR",
        K::NotADirectory => "ENOTDIR",
        _ => "EIO",
    };
    Some(code.to_string())
}

fn fs_err(vm: &JsVm, path: &str, e: std::io::Error) -> JsValue {
    vm.create_error(
        ErrorKind::Error,
        &format!("{e}: '{path}'"),
        io_code(&e).as_deref(),
    )
}

fn need_host(vm: &JsVm) -> Result<Rc<dyn eno_ext::RuntimeHost>, JsValue> {
    runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))
}
