use crate::vfs::{global_vfs, normalize_vfs_path};
use base64::Engine as _;
use eno_ext::{runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsValue, JsVm};
use sha2::{Digest, Sha256, Sha512};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug)]
pub enum FileBacking {
    Disk {
        path: PathBuf,
        slice: Option<(u64, u64)>,
    },
    Embedded {
        vfs_path: String,
        slice: Option<(u64, u64)>,
    },
}

#[derive(Clone, Debug)]
pub struct EnoFile {
    pub backing: FileBacking,
    pub display_path: String,
    pub name: String,
    pub basename: String,
    pub ext: String,
    pub mime_type: String,
    pub size: u64,
    pub embedded: bool,
    pub exists: bool,
}

#[derive(Clone, Debug)]
pub struct EnoFileStat {
    pub size: u64,
    pub mtime_ms: f64,
    pub ctime_ms: f64,
    pub is_file: bool,
    pub readonly: bool,
}

impl EnoFile {
    pub fn from_disk(path: &Path) -> Self {
        let abs_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let display_path = abs_path.to_string_lossy().into_owned();
        let (name, basename, ext) = split_filename_parts(&abs_path);
        let meta = std::fs::metadata(&abs_path).ok();
        let exists = meta.as_ref().is_some_and(|m| m.is_file());
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let mime_type = detect_mime_disk(&abs_path, exists);

        Self {
            backing: FileBacking::Disk {
                path: abs_path,
                slice: None,
            },
            display_path,
            name,
            basename,
            ext,
            mime_type,
            size,
            embedded: false,
            exists,
        }
    }

    pub fn from_embedded(vfs_path: &str) -> Self {
        let norm = normalize_vfs_path(vfs_path);
        let display_path = format!("eno-vfs://{norm}");
        let path_obj = Path::new(&norm);
        let (name, basename, ext) = split_filename_parts(path_obj);

        let (exists, size, mime_type) = if let Some(vfs) = global_vfs() {
            if let Some(entry) = vfs.get_entry(&norm) {
                (true, entry.raw_size, entry.mime_type.clone())
            } else {
                (false, 0, guess_mime_from_ext(path_obj))
            }
        } else {
            (false, 0, guess_mime_from_ext(path_obj))
        };

        Self {
            backing: FileBacking::Embedded {
                vfs_path: norm,
                slice: None,
            },
            display_path,
            name,
            basename,
            ext,
            mime_type,
            size,
            embedded: true,
            exists,
        }
    }

    pub fn slice(&self, start: Option<i64>, end: Option<i64>) -> Self {
        let len = i64::try_from(self.size).unwrap_or(i64::MAX);
        let norm_idx = |idx: i64| -> u64 {
            if idx < 0 {
                len.saturating_add(idx).clamp(0, len) as u64
            } else {
                idx.min(len) as u64
            }
        };

        let rel_start = start.map(norm_idx).unwrap_or(0);
        let rel_end = end.map(norm_idx).unwrap_or(self.size).max(rel_start);

        let new_backing = match &self.backing {
            FileBacking::Disk { path, slice } => {
                let base_start = slice.map(|(s, _)| s).unwrap_or(0);
                FileBacking::Disk {
                    path: path.clone(),
                    slice: Some((base_start.saturating_add(rel_start), base_start.saturating_add(rel_end))),
                }
            }
            FileBacking::Embedded { vfs_path, slice } => {
                let base_start = slice.map(|(s, _)| s).unwrap_or(0);
                FileBacking::Embedded {
                    vfs_path: vfs_path.clone(),
                    slice: Some((base_start.saturating_add(rel_start), base_start.saturating_add(rel_end))),
                }
            }
        };

        Self {
            backing: new_backing,
            display_path: self.display_path.clone(),
            name: self.name.clone(),
            basename: self.basename.clone(),
            ext: self.ext.clone(),
            mime_type: self.mime_type.clone(),
            size: rel_end - rel_start,
            embedded: self.embedded,
            exists: self.exists,
        }
    }

    pub fn read_bytes(&self) -> io::Result<Vec<u8>> {
        match &self.backing {
            FileBacking::Disk { path, slice } => match slice {
                None => std::fs::read(path),
                Some((start, end)) => {
                    let len = usize::try_from(end.saturating_sub(*start))
                        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Slice too large"))?;
                    if len == 0 {
                        return Ok(Vec::new());
                    }
                    let mut f = File::open(path)?;
                    f.seek(SeekFrom::Start(*start))?;
                    let mut buf = vec![0u8; len];
                    let mut read_total = 0;
                    while read_total < len {
                        match f.read(&mut buf[read_total..]) {
                            Ok(0) => break,
                            Ok(n) => read_total += n,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e),
                        }
                    }
                    buf.truncate(read_total);
                    Ok(buf)
                }
            },
            FileBacking::Embedded { vfs_path, slice } => {
                let vfs = global_vfs().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Embedded VFS not initialized")
                })?;
                match slice {
                    None => vfs.read_bytes(vfs_path),
                    Some((start, end)) => vfs.read_slice(vfs_path, *start, *end),
                }
            }
        }
    }

    pub fn read_text(&self) -> io::Result<String> {
        let bytes = self.read_bytes()?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn read_base64(&self) -> io::Result<String> {
        let bytes = self.read_bytes()?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn read_data_url(&self) -> io::Result<String> {
        let b64 = self.read_base64()?;
        Ok(format!("data:{};base64,{}", self.mime_type, b64))
    }

    pub fn hash_hex(&self, alg: &str) -> io::Result<String> {
        let bytes = self.read_bytes()?;
        match alg.to_ascii_lowercase().as_str() {
            "sha256" | "sha-256" => {
                let digest = Sha256::digest(&bytes);
                Ok(hex_encode(&digest))
            }
            "sha512" | "sha-512" => {
                let digest = Sha512::digest(&bytes);
                Ok(hex_encode(&digest))
            }
            "blake3" => {
                let digest = blake3::hash(&bytes);
                Ok(digest.to_hex().to_string())
            }
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Unsupported hash algorithm '{other}' (expected sha256, sha512, or blake3)"),
            )),
        }
    }

    pub fn stat(&self) -> io::Result<EnoFileStat> {
        match &self.backing {
            FileBacking::Disk { path, .. } => {
                let meta = std::fs::metadata(path)?;
                let to_ms = |res: io::Result<std::time::SystemTime>| -> f64 {
                    res.ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs_f64() * 1000.0)
                        .unwrap_or(0.0)
                };
                Ok(EnoFileStat {
                    size: self.size,
                    mtime_ms: to_ms(meta.modified()),
                    ctime_ms: to_ms(meta.created()),
                    is_file: meta.is_file(),
                    readonly: meta.permissions().readonly(),
                })
            }
            FileBacking::Embedded { .. } => {
                if !self.exists {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("Embedded file not found: {}", self.display_path),
                    ));
                }
                Ok(EnoFileStat {
                    size: self.size,
                    mtime_ms: 0.0,
                    ctime_ms: 0.0,
                    is_file: true,
                    readonly: true,
                })
            }
        }
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn split_filename_parts(path: &Path) -> (String, String, String) {
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let basename = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    (name, basename, ext)
}

pub fn guess_mime_from_ext(path: &Path) -> String {
    mime_guess::from_path(path)
        .first()
        .map(|m| m.essence_str().to_string())
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

pub fn detect_mime_from_bytes_and_path(path: &Path, sample: &[u8]) -> String {
    if let Some(guessed) = mime_guess::from_path(path).first() {
        return guessed.essence_str().to_string();
    }
    if let Some(kind) = infer::get(sample) {
        return kind.mime_type().to_string();
    }
    "application/octet-stream".to_string()
}

fn detect_mime_disk(path: &Path, exists: bool) -> String {
    if let Some(guessed) = mime_guess::from_path(path).first() {
        return guessed.essence_str().to_string();
    }
    if exists {
        if let Ok(mut f) = File::open(path) {
            let mut buf = [0u8; 8192];
            if let Ok(n) = f.read(&mut buf) {
                if let Some(kind) = infer::get(&buf[..n]) {
                    return kind.mime_type().to_string();
                }
            }
        }
    }
    "application/octet-stream".to_string()
}

fn run_async_file_op<F, T, B>(vm: &JsVm, op: F, build_js: B) -> Result<JsValue, JsValue>
where
    F: FnOnce() -> io::Result<T> + Send + 'static,
    T: Send + 'static,
    B: FnOnce(&JsVm, T) -> Result<JsValue, JsValue> + 'static,
{
    if let Some(host) = runtime_host(vm) {
        spawn_promise(vm, &host, async move {
            let joined = tokio::task::spawn_blocking(op)
                .await
                .map_err(|e| (None, format!("EnoFile task failed: {e}")))?;
            match joined {
                Ok(val) => Ok(Box::new(move |vm: &JsVm| build_js(vm, val))
                    as Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>),
                Err(e) => Err((None, e.to_string())),
            }
        })
    } else {
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        match op() {
            Ok(val) => match build_js(vm, val) {
                Ok(js_val) => {
                    let _ = cap.resolve(vm, js_val);
                }
                Err(js_err) => {
                    let _ = cap.reject(vm, js_err);
                }
            },
            Err(e) => {
                let err = vm.create_error(ErrorKind::Error, &e.to_string(), None);
                let _ = cap.reject(vm, err);
            }
        }
        Ok(promise)
    }
}

pub fn build_eno_file_object(vm: &JsVm, file: EnoFile) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set(obj, "__enoFile", vm.bool(true))?;
    vm.set(obj, "path", vm.string(&file.display_path))?;
    vm.set(obj, "name", vm.string(&file.name))?;
    vm.set(obj, "basename", vm.string(&file.basename))?;
    vm.set(obj, "ext", vm.string(&file.ext))?;
    vm.set(obj, "type", vm.string(&file.mime_type))?;
    vm.set(obj, "size", vm.number(file.size as f64))?;
    vm.set(obj, "embedded", vm.bool(file.embedded))?;
    vm.set(obj, "exists", vm.bool(file.exists))?;

    // Sync convenience methods
    let f_b64_sync = file.clone();
    vm.set_method(obj, "base64Sync", 0, move |vm, _, _| {
        let s = f_b64_sync
            .read_base64()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.string(&s))
    })?;

    let f_bytes_sync = file.clone();
    vm.set_method(obj, "bytesSync", 0, move |vm, _, _| {
        let bytes = f_bytes_sync
            .read_bytes()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        vm.create_uint8_array(&bytes)
    })?;

    let f_text_sync = file.clone();
    vm.set_method(obj, "textSync", 0, move |vm, _, _| {
        let s = f_text_sync
            .read_text()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.string(&s))
    })?;

    // Async methods
    let f_b64 = file.clone();
    vm.set_method(obj, "base64", 0, move |vm, _, _| {
        let f = f_b64.clone();
        run_async_file_op(vm, move || f.read_base64(), |vm, s| Ok(vm.string(&s)))
    })?;

    let f_data_url = file.clone();
    vm.set_method(obj, "dataUrl", 0, move |vm, _, _| {
        let f = f_data_url.clone();
        run_async_file_op(vm, move || f.read_data_url(), |vm, s| Ok(vm.string(&s)))
    })?;

    let f_bytes = file.clone();
    vm.set_method(obj, "bytes", 0, move |vm, _, _| {
        let f = f_bytes.clone();
        run_async_file_op(vm, move || f.read_bytes(), |vm, b| vm.create_uint8_array(&b))
    })?;

    let f_ab = file.clone();
    vm.set_method(obj, "arrayBuffer", 0, move |vm, _, _| {
        let f = f_ab.clone();
        run_async_file_op(vm, move || f.read_bytes(), |vm, b| vm.create_array_buffer(&b))
    })?;

    let f_text = file.clone();
    vm.set_method(obj, "text", 0, move |vm, _, _| {
        let f = f_text.clone();
        run_async_file_op(vm, move || f.read_text(), |vm, s| Ok(vm.string(&s)))
    })?;

    let f_json = file.clone();
    vm.set_method(obj, "json", 0, move |vm, _, _| {
        let f = f_json.clone();
        run_async_file_op(
            vm,
            move || f.read_text(),
            |vm, s| vm.json_parse(&s),
        )
    })?;

    let f_hash = file.clone();
    vm.set_method(obj, "hash", 1, move |vm, _, args| {
        let alg = args
            .first()
            .and_then(|v| vm.to_utf8(*v).ok())
            .filter(|s| !s.is_empty() && s != "undefined")
            .unwrap_or_else(|| "sha256".to_string());
        let f = f_hash.clone();
        run_async_file_op(vm, move || f.hash_hex(&alg), |vm, s| Ok(vm.string(&s)))
    })?;

    let f_stat = file.clone();
    vm.set_method(obj, "stat", 0, move |vm, _, _| {
        let f = f_stat.clone();
        run_async_file_op(
            vm,
            move || f.stat(),
            |vm, st| {
                let o = vm.create_object();
                vm.set(o, "size", vm.number(st.size as f64))?;
                vm.set(o, "mtime", vm.number(st.mtime_ms))?;
                vm.set(o, "ctime", vm.number(st.ctime_ms))?;
                vm.set(o, "isFile", vm.bool(st.is_file))?;
                vm.set(o, "readonly", vm.bool(st.readonly))?;
                Ok(o)
            },
        )
    })?;

    // slice(start?, end?)
    let f_slice = file.clone();
    vm.set_method(obj, "slice", 2, move |vm, _, args| {
        let start = args.first().and_then(|v| {
            if v.is_undefined() || v.is_null() {
                None
            } else {
                vm.to_number(*v).ok().map(|n| n as i64)
            }
        });
        let end = args.get(1).and_then(|v| {
            if v.is_undefined() || v.is_null() {
                None
            } else {
                vm.to_number(*v).ok().map(|n| n as i64)
            }
        });
        let sliced = f_slice.slice(start, end);
        build_eno_file_object(vm, sliced)
    })?;

    // stream() -> ReadableStream<Uint8Array>
    let f_stream = file.clone();
    vm.set_method(obj, "stream", 0, move |vm, _, _| {
        let state = Arc::new(Mutex::new(StreamCursor {
            file: f_stream.clone(),
            offset: 0,
        }));

        let pull_state = state.clone();
        let next_chunk_fn = vm.create_function("__enoFileNextChunk", 0, move |vm, _, _| {
            let st = pull_state.clone();
            run_async_file_op(
                vm,
                move || read_next_chunk(&st, 65536),
                |vm, chunk| match chunk {
                    Some(bytes) => vm.create_uint8_array(&bytes),
                    None => Ok(vm.null()),
                },
            )
        })?;

        let g = vm.global();
        let rs_ctor = vm.get(g, "ReadableStream")?;
        if rs_ctor.is_undefined() {
            return vm.throw_type_error("ReadableStream is not available in this runtime");
        }
        // Wrap pull in JS using async pull(controller) { const chunk = await next(); ... }
        let factory_src = r#"(function(nextChunk) {
            return {
                async pull(controller) {
                    const chunk = await nextChunk();
                    if (chunk === null) {
                        controller.close();
                    } else {
                        controller.enqueue(chunk);
                    }
                }
            };
        })"#;
        let factory_fn = vm.eval_script(factory_src, "<eno-file-stream>")?;
        let source = vm.call(factory_fn, vm.undefined(), &[next_chunk_fn])?;
        vm.construct(rs_ctor, &[source])
    })?;

    Ok(obj)
}

struct StreamCursor {
    file: EnoFile,
    offset: u64,
}

fn read_next_chunk(cursor: &Arc<Mutex<StreamCursor>>, chunk_size: u64) -> io::Result<Option<Vec<u8>>> {
    let mut guard = cursor
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let total = guard.file.size;
    if guard.offset >= total {
        return Ok(None);
    }
    let start = guard.offset;
    let end = (start + chunk_size).min(total);
    let sliced = guard.file.slice(Some(start as i64), Some(end as i64));
    let bytes = sliced.read_bytes()?;
    guard.offset = end;
    if bytes.is_empty() {
        Ok(None)
    } else {
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_eno_file_metadata_slice_and_hash() {
        let tmp = std::env::temp_dir().join(format!("eno_file_test_{}.svg", std::process::id()));
        std::fs::write(&tmp, b"<svg>hello world</svg>").unwrap();

        let ef = EnoFile::from_disk(&tmp);
        assert!(ef.exists);
        assert!(!ef.embedded);
        assert_eq!(ef.ext, ".svg");
        assert_eq!(ef.mime_type, "image/svg+xml");
        assert_eq!(ef.size, 22);
        assert_eq!(ef.read_text().unwrap(), "<svg>hello world</svg>");
        assert!(ef.read_data_url().unwrap().starts_with("data:image/svg+xml;base64,"));
        assert_eq!(ef.hash_hex("sha256").unwrap().len(), 64);
        assert_eq!(ef.hash_hex("blake3").unwrap().len(), 64);

        let sub = ef.slice(Some(5), Some(10));
        assert_eq!(sub.size, 5);
        assert_eq!(sub.read_text().unwrap(), "hello");

        let _ = std::fs::remove_file(&tmp);
    }
}
