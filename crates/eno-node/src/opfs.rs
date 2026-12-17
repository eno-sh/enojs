use crate::web_codec::{
    available_quota_bytes, dir_size_bytes, make_dom_exception, resolve_storage_subdir,
    throw_dom_exception,
};
use eno_js::{BufferKind, ErrorKind, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use uuid::Uuid;

thread_local! {
    static ACTIVE_SYNC_LOCKS: RefCell<HashSet<PathBuf>> = RefCell::new(HashSet::new());
}

fn validate_entry_name(vm: &JsVm, name: &str) -> Result<(), JsValue> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return vm.throw_type_error(&format!("Invalid FileSystem entry name: '{name}'"));
    }
    Ok(())
}

fn opfs_root_dir(vm: &JsVm) -> Result<PathBuf, String> {
    let dir = resolve_storage_subdir(Some(vm), "ENO_OPFS_DIR", "opfs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    dir.canonicalize().map_err(|e| e.to_string())
}

fn resolve_opfs_segments(vm: &JsVm, segments_arr: JsValue) -> Result<(PathBuf, PathBuf), JsValue> {
    let root = opfs_root_dir(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
    if !segments_arr.is_array() {
        return vm.throw_type_error("OPFS path must be an array of segment names");
    }
    let len = vm.array_len(segments_arr).unwrap_or(0);
    let mut cur = root.clone();
    for i in 0..len {
        let seg = vm.to_utf8(vm.get_index(segments_arr, i as u32)?)?;
        validate_entry_name(vm, &seg)?;
        if cur.exists() {
            if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    return throw_dom_exception(vm, "SecurityError", "Symlinks are not allowed in OPFS");
                }
            }
        }
        cur.push(&seg);
    }
    if cur.exists() {
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return throw_dom_exception(vm, "SecurityError", "Symlinks are not allowed in OPFS");
            }
        }
        let canon = cur
            .canonicalize()
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        if !canon.starts_with(&root) {
            return throw_dom_exception(vm, "SecurityError", "Path escapes OPFS root");
        }
    }
    Ok((root, cur))
}

fn canonical_lock_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn is_sync_locked(path: &Path) -> bool {
    let key = canonical_lock_key(path);
    ACTIVE_SYNC_LOCKS.with(|s| s.borrow().contains(&key))
}

struct SyncAccessHandleInner {
    file: Option<File>,
    lock_key: PathBuf,
}

impl Drop for SyncAccessHandleInner {
    fn drop(&mut self) {
        if let Some(f) = self.file.take() {
            #[cfg(unix)]
            unsafe {
                libc::flock(f.as_raw_fd(), libc::LOCK_UN);
            }
            drop(f);
            ACTIVE_SYNC_LOCKS.with(|s| {
                s.borrow_mut().remove(&self.lock_key);
            });
        }
    }
}

struct StagingFile {
    temp_path: PathBuf,
    target_path: PathBuf,
    file: Option<File>,
    cursor: u64,
}

impl Drop for StagingFile {
    fn drop(&mut self) {
        self.file.take();
        if self.temp_path.exists() {
            let _ = std::fs::remove_file(&self.temp_path);
        }
    }
}

pub fn install_opfs_globals(vm: &JsVm) -> Result<(), JsValue> {
    let native = vm.create_object();
    let staging: Rc<RefCell<HashMap<u64, StagingFile>>> = Rc::new(RefCell::new(HashMap::new()));
    let sync_handles: Rc<RefCell<HashMap<u64, SyncAccessHandleInner>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let next_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(1));

    vm.set_method(native, "estimate", 0, |vm, _, _| {
        let root = resolve_storage_subdir(Some(vm), "ENO_OPFS_DIR", "opfs");
        let idb = resolve_storage_subdir(Some(vm), "ENO_IDB_DIR", "indexeddb");
        let caches = resolve_storage_subdir(Some(vm), "ENO_CACHE_DIR", "caches");
        let ls = crate::web_codec::resolve_storage_file(
            Some(vm),
            "ENO_LOCALSTORAGE_PATH",
            "localstorage.sqlite",
        );
        let fs_usage = dir_size_bytes(&root);
        let idb_usage = dir_size_bytes(&idb);
        let cache_usage = dir_size_bytes(&caches);
        let ls_usage = dir_size_bytes(&ls);
        let usage = fs_usage
            .saturating_add(idb_usage)
            .saturating_add(cache_usage)
            .saturating_add(ls_usage);
        let quota = available_quota_bytes(&root).max(usage);
        let out = vm.create_object();
        vm.set(out, "usage", vm.number(usage as f64))?;
        vm.set(out, "quota", vm.number(quota as f64))?;
        let details = vm.create_object();
        vm.set(details, "fileSystem", vm.number(fs_usage as f64))?;
        vm.set(details, "indexedDB", vm.number(idb_usage as f64))?;
        vm.set(details, "caches", vm.number(cache_usage as f64))?;
        vm.set(details, "localStorage", vm.number(ls_usage as f64))?;
        vm.set(out, "usageDetails", details)?;
        Ok(out)
    })?;

    vm.set_method(native, "ensureRoot", 0, |vm, _, _| {
        let _ = opfs_root_dir(vm).map_err(|e| make_dom_exception(vm, "UnknownError", &e))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(native, "getFileHandle", 2, |vm, _, args| {
        let create = args.get(1).is_some_and(|v| v.to_bool());
        let (_, path) = resolve_opfs_segments(vm, args[0])?;
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.is_dir() {
                return throw_dom_exception(vm, "TypeMismatchError", "Entry is a directory");
            }
            if !meta.is_file() {
                return throw_dom_exception(vm, "TypeMismatchError", "Entry is not a file");
            }
            return Ok(vm.undefined());
        }
        if !create {
            return throw_dom_exception(vm, "NotFoundError", "File does not exist");
        }
        if let Some(parent) = path.parent() {
            if !parent.is_dir() {
                return throw_dom_exception(vm, "NotFoundError", "Parent directory does not exist");
            }
        }
        OpenOptions::new()
            .create(true)
            .write(true)
            .open(&path)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(native, "getDirectoryHandle", 2, |vm, _, args| {
        let create = args.get(1).is_some_and(|v| v.to_bool());
        let (_, path) = resolve_opfs_segments(vm, args[0])?;
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.is_file() {
                return throw_dom_exception(vm, "TypeMismatchError", "Entry is a file");
            }
            if !meta.is_dir() {
                return throw_dom_exception(vm, "TypeMismatchError", "Entry is not a directory");
            }
            return Ok(vm.undefined());
        }
        if !create {
            return throw_dom_exception(vm, "NotFoundError", "Directory does not exist");
        }
        if let Some(parent) = path.parent() {
            if !parent.is_dir() {
                return throw_dom_exception(vm, "NotFoundError", "Parent directory does not exist");
            }
        }
        std::fs::create_dir(&path)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(native, "removeEntry", 2, |vm, _, args| {
        let recursive = args.get(1).is_some_and(|v| v.to_bool());
        let (root, path) = resolve_opfs_segments(vm, args[0])?;
        if path == root {
            return throw_dom_exception(vm, "InvalidModificationError", "Cannot remove OPFS root directory");
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return throw_dom_exception(vm, "NotFoundError", "Entry does not exist");
        };
        if meta.is_file() {
            if is_sync_locked(&path) {
                return throw_dom_exception(vm, "NoModificationAllowedError", "File has an active SyncAccessHandle");
            }
            std::fs::remove_file(&path)
                .map_err(|e| make_dom_exception(vm, "NoModificationAllowedError", &e.to_string()))?;
            return Ok(vm.undefined());
        }
        if meta.is_dir() {
            let lock_present = ACTIVE_SYNC_LOCKS.with(|s| {
                let canon_dir = canonical_lock_key(&path);
                s.borrow().iter().any(|p| p.starts_with(&canon_dir))
            });
            if lock_present {
                return throw_dom_exception(
                    vm,
                    "NoModificationAllowedError",
                    "Directory contains a file with an active SyncAccessHandle",
                );
            }
            if recursive {
                std::fs::remove_dir_all(&path)
                    .map_err(|e| make_dom_exception(vm, "InvalidModificationError", &e.to_string()))?;
            } else {
                std::fs::remove_dir(&path).map_err(|_| {
                    make_dom_exception(
                        vm,
                        "InvalidModificationError",
                        "Directory is not empty",
                    )
                })?;
            }
            return Ok(vm.undefined());
        }
        throw_dom_exception(vm, "InvalidModificationError", "Unsupported entry kind")
    })?;

    vm.set_method(native, "listDir", 1, |vm, _, args| {
        let (_, path) = resolve_opfs_segments(vm, args[0])?;
        let Ok(rd) = std::fs::read_dir(&path) else {
            return throw_dom_exception(vm, "NotFoundError", "Directory does not exist");
        };
        let mut entries = Vec::new();
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with(".eno-opfs-tmp-") {
                continue;
            }
            let Ok(ft) = item.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let kind = if ft.is_dir() {
                "directory"
            } else if ft.is_file() {
                "file"
            } else {
                continue;
            };
            let pair = vm.create_object();
            vm.set_str(pair, "name", &name)?;
            vm.set_str(pair, "kind", kind)?;
            entries.push(pair);
        }
        Ok(vm.create_array(&entries))
    })?;

    vm.set_method(native, "readFile", 1, |vm, _, args| {
        let (_, path) = resolve_opfs_segments(vm, args[0])?;
        let Ok(meta) = std::fs::metadata(&path) else {
            return throw_dom_exception(vm, "NotFoundError", "File does not exist");
        };
        if !meta.is_file() {
            return throw_dom_exception(vm, "TypeMismatchError", "Entry is not a file");
        }
        let bytes = std::fs::read(&path)
            .map_err(|e| make_dom_exception(vm, "NotReadableError", &e.to_string()))?;
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        let obj = vm.create_object();
        vm.set(obj, "bytes", vm.create_uint8_array(&bytes)?)?;
        vm.set(obj, "lastModified", vm.number(mtime_ms))?;
        Ok(obj)
    })?;

    // Staging writable file stream helpers
    let st_create = staging.clone();
    let id_create = next_id.clone();
    vm.set_method(native, "stageCreate", 2, move |vm, _, args| {
        let keep = args.get(1).is_some_and(|v| v.to_bool());
        let (root, target) = resolve_opfs_segments(vm, args[0])?;
        let Ok(meta) = std::fs::symlink_metadata(&target) else {
            return throw_dom_exception(vm, "NotFoundError", "File does not exist");
        };
        if !meta.is_file() {
            return throw_dom_exception(vm, "TypeMismatchError", "Target is not a file");
        }
        if is_sync_locked(&target) {
            return throw_dom_exception(vm, "NoModificationAllowedError", "File is locked by SyncAccessHandle");
        }
        let temp_path = root.join(format!(".eno-opfs-tmp-{}", Uuid::new_v4()));
        if keep {
            std::fs::copy(&target, &temp_path)
                .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&temp_path)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        let mut id_g = id_create.borrow_mut();
        let id = *id_g;
        *id_g += 1;
        st_create.borrow_mut().insert(
            id,
            StagingFile {
                temp_path,
                target_path: target,
                file: Some(file),
                cursor: 0,
            },
        );
        Ok(vm.number(id as f64))
    })?;

    let st_write = staging.clone();
    vm.set_method(native, "stageWrite", 3, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let bytes = vm
            .extract_bytes(args[1])
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Expected bytes", None))?;
        let pos_opt = args
            .get(2)
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as u64);
        let mut guard = st_write.borrow_mut();
        let Some(entry) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "Writable stream is closed");
        };
        let Some(ref mut file) = entry.file else {
            return throw_dom_exception(vm, "InvalidStateError", "Writable stream is closed");
        };
        let pos = pos_opt.unwrap_or(entry.cursor);
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        file.write_all(&bytes)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        entry.cursor = pos.saturating_add(bytes.len() as u64);
        Ok(vm.undefined())
    })?;

    let st_seek = staging.clone();
    vm.set_method(native, "stageSeek", 2, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let pos = args
            .get(1)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Seek position must be a non-negative integer", None))?;
        let mut guard = st_seek.borrow_mut();
        let Some(entry) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "Writable stream is closed");
        };
        entry.cursor = pos as u64;
        Ok(vm.undefined())
    })?;

    let st_trunc = staging.clone();
    vm.set_method(native, "stageTruncate", 2, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let size = args
            .get(1)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Truncate size must be non-negative", None))?;
        let size_u = size as u64;
        let mut guard = st_trunc.borrow_mut();
        let Some(entry) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "Writable stream is closed");
        };
        let Some(ref mut file) = entry.file else {
            return throw_dom_exception(vm, "InvalidStateError", "Writable stream is closed");
        };
        file.set_len(size_u)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        if entry.cursor > size_u {
            entry.cursor = size_u;
        }
        Ok(vm.undefined())
    })?;

    let st_commit = staging.clone();
    vm.set_method(native, "stageClose", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let Some(mut entry) = st_commit.borrow_mut().remove(&id) else {
            return Ok(vm.undefined());
        };
        if is_sync_locked(&entry.target_path) {
            return throw_dom_exception(vm, "NoModificationAllowedError", "Target file locked by SyncAccessHandle");
        }
        if let Some(f) = entry.file.take() {
            let _ = f.sync_all();
        }
        std::fs::rename(&entry.temp_path, &entry.target_path)
            .map_err(|e| make_dom_exception(vm, "NoModificationAllowedError", &e.to_string()))?;
        Ok(vm.undefined())
    })?;

    let st_abort = staging;
    vm.set_method(native, "stageAbort", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        drop(st_abort.borrow_mut().remove(&id));
        Ok(vm.undefined())
    })?;

    // SyncAccessHandle helpers with OS + intra-process exclusive lock
    let sy_open = sync_handles.clone();
    let id_sync = next_id;
    vm.set_method(native, "syncOpen", 1, move |vm, _, args| {
        let (_, path) = resolve_opfs_segments(vm, args[0])?;
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return throw_dom_exception(vm, "NotFoundError", "File does not exist");
        };
        if !meta.is_file() {
            return throw_dom_exception(vm, "TypeMismatchError", "Target is not a file");
        }
        let lock_key = canonical_lock_key(&path);
        let already = ACTIVE_SYNC_LOCKS.with(|s| s.borrow().contains(&lock_key));
        if already {
            return throw_dom_exception(
                vm,
                "NoModificationAllowedError",
                "Access handle already open for this file",
            );
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| make_dom_exception(vm, "NoModificationAllowedError", &e.to_string()))?;
        #[cfg(unix)]
        {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc != 0 {
                return throw_dom_exception(
                    vm,
                    "NoModificationAllowedError",
                    "File is exclusively locked by another handle",
                );
            }
        }
        ACTIVE_SYNC_LOCKS.with(|s| {
            s.borrow_mut().insert(lock_key.clone());
        });
        let mut id_g = id_sync.borrow_mut();
        let id = *id_g;
        *id_g += 1;
        sy_open.borrow_mut().insert(
            id,
            SyncAccessHandleInner {
                file: Some(file),
                lock_key,
            },
        );
        Ok(vm.number(id as f64))
    })?;

    let sy_read = sync_handles.clone();
    vm.set_method(native, "syncRead", 3, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let buf = args[1];
        let at = args
            .get(2)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(0u64, |n| n as u64);
        let info = vm.buffer_info(buf);
        if info.kind == BufferKind::None {
            return vm.throw_type_error("SyncAccessHandle.read requires an ArrayBuffer or ArrayBufferView");
        }
        let ab = if info.kind == BufferKind::ArrayBuffer {
            buf
        } else {
            info.array_buffer
        };
        if vm.is_detached_arraybuffer(ab) {
            return vm.throw_type_error("Destination buffer is detached");
        }
        let mut guard = sy_read.borrow_mut();
        let Some(handle) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let Some(ref mut file) = handle.file else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        if info.byte_len == 0 || info.data.is_null() {
            return Ok(vm.number(0.0));
        }
        file.seek(SeekFrom::Start(at))
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        let dst = unsafe { std::slice::from_raw_parts_mut(info.data, info.byte_len) };
        let mut total = 0usize;
        while total < dst.len() {
            match file.read(&mut dst[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return throw_dom_exception(vm, "UnknownError", &e.to_string()),
            }
        }
        Ok(vm.number(total as f64))
    })?;

    let sy_write = sync_handles.clone();
    vm.set_method(native, "syncWrite", 3, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let bytes = vm
            .extract_bytes(args[1])
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "SyncAccessHandle.write requires a BufferSource", None))?;
        let at = args
            .get(2)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(0u64, |n| n as u64);
        let mut guard = sy_write.borrow_mut();
        let Some(handle) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let Some(ref mut file) = handle.file else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        file.seek(SeekFrom::Start(at))
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        file.write_all(&bytes)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        Ok(vm.number(bytes.len() as f64))
    })?;

    let sy_trunc = sync_handles.clone();
    vm.set_method(native, "syncTruncate", 2, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let new_size = args
            .get(1)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "truncate size must be non-negative", None))?;
        let mut guard = sy_trunc.borrow_mut();
        let Some(handle) = guard.get_mut(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let Some(ref mut file) = handle.file else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        file.set_len(new_size as u64)
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        Ok(vm.undefined())
    })?;

    let sy_size = sync_handles.clone();
    vm.set_method(native, "syncGetSize", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let guard = sy_size.borrow();
        let Some(handle) = guard.get(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let Some(ref file) = handle.file else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let len = file
            .metadata()
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?
            .len();
        Ok(vm.number(len as f64))
    })?;

    let sy_flush = sync_handles.clone();
    vm.set_method(native, "syncFlush", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        let guard = sy_flush.borrow();
        let Some(handle) = guard.get(&id) else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        let Some(ref file) = handle.file else {
            return throw_dom_exception(vm, "InvalidStateError", "SyncAccessHandle is closed");
        };
        file.sync_all()
            .map_err(|e| make_dom_exception(vm, "UnknownError", &e.to_string()))?;
        Ok(vm.undefined())
    })?;

    let sy_close = sync_handles;
    vm.set_method(native, "syncClose", 1, move |vm, _, args| {
        let id = args[0].as_f64().unwrap_or(0.0) as u64;
        drop(sy_close.borrow_mut().remove(&id));
        Ok(vm.undefined())
    })?;

    let install_js = vm.eval_script(
        r#"(function(g, native) {
          function guessMime(name) {
            const dot = String(name).lastIndexOf(".");
            if (dot === -1) return "";
            switch (name.slice(dot + 1).toLowerCase()) {
              case "txt": return "text/plain";
              case "json": return "application/json";
              case "js": case "mjs": return "text/javascript";
              case "html": return "text/html";
              case "css": return "text/css";
              case "wasm": return "application/wasm";
              case "png": return "image/png";
              case "svg": return "image/svg+xml";
              default: return "";
            }
          }

          class FileSystemHandle {
            constructor(kind, segments) {
              this.kind = kind;
              this._segments = segments.slice();
              this.name = segments.length ? segments[segments.length - 1] : "";
            }
            async isSameEntry(other) {
              if (!(other instanceof FileSystemHandle)) return false;
              if (this.kind !== other.kind) return false;
              if (this._segments.length !== other._segments.length) return false;
              return this._segments.every((s, i) => s === other._segments[i]);
            }
            async queryPermission() { return "granted"; }
            async requestPermission() { return "granted"; }
            get [Symbol.toStringTag]() { return "FileSystemHandle"; }
          }

          class FileSystemSyncAccessHandle {
            constructor(id) {
              this._id = id;
              this._closed = false;
            }
            _ensureOpen() {
              if (this._closed) throw new DOMException("Access handle is closed", "InvalidStateError");
            }
            read(buffer, options = {}) {
              this._ensureOpen();
              const at = options && options.at !== undefined ? Number(options.at) : 0;
              return native.syncRead(this._id, buffer, at);
            }
            write(buffer, options = {}) {
              this._ensureOpen();
              const at = options && options.at !== undefined ? Number(options.at) : 0;
              let src = buffer;
              if (typeof src === "string") src = Buffer.from(src, "utf8");
              return native.syncWrite(this._id, src, at);
            }
            truncate(newSize) {
              this._ensureOpen();
              native.syncTruncate(this._id, Number(newSize));
            }
            getSize() {
              this._ensureOpen();
              return native.syncGetSize(this._id);
            }
            flush() {
              this._ensureOpen();
              native.syncFlush(this._id);
            }
            close() {
              if (this._closed) return;
              this._closed = true;
              native.syncClose(this._id);
            }
            get [Symbol.toStringTag]() { return "FileSystemSyncAccessHandle"; }
          }

          class FileSystemWritableFileStream extends global.WritableStream {
            constructor(stageId) {
              super({
                async write(chunk) {
                  if (chunk != null && typeof chunk === "object" && !(chunk instanceof Blob) && !(chunk instanceof ArrayBuffer) && !ArrayBuffer.isView(chunk)) {
                    const t = chunk.type;
                    if (t === "seek") {
                      if (chunk.position === undefined) throw new DOMException("Missing seek position", "SyntaxError");
                      native.stageSeek(stageId, Number(chunk.position));
                      return;
                    }
                    if (t === "truncate") {
                      if (chunk.size === undefined) throw new DOMException("Missing truncate size", "SyntaxError");
                      native.stageTruncate(stageId, Number(chunk.size));
                      return;
                    }
                    if (t === "write") {
                      if (!("data" in chunk)) throw new DOMException("Missing write data", "SyntaxError");
                      let bytes;
                      if (chunk.data instanceof Blob) bytes = new Uint8Array(await chunk.data.arrayBuffer());
                      else if (chunk.data instanceof ArrayBuffer) bytes = new Uint8Array(chunk.data);
                      else if (ArrayBuffer.isView(chunk.data)) bytes = new Uint8Array(chunk.data.buffer, chunk.data.byteOffset, chunk.data.byteLength);
                      else bytes = Buffer.from(String(chunk.data), "utf8");
                      native.stageWrite(stageId, bytes, chunk.position);
                      return;
                    }
                    throw new TypeError(`Invalid write command type: ${t}`);
                  }
                  let bytes;
                  if (chunk instanceof Blob) bytes = new Uint8Array(await chunk.arrayBuffer());
                  else if (chunk instanceof ArrayBuffer) bytes = new Uint8Array(chunk);
                  else if (ArrayBuffer.isView(chunk)) bytes = new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
                  else bytes = Buffer.from(String(chunk), "utf8");
                  native.stageWrite(stageId, bytes, undefined);
                },
                close() { native.stageClose(stageId); },
                abort() { native.stageAbort(stageId); }
              });
              this._stageId = stageId;
            }
            async write(data) {
              const w = this.getWriter();
              try { return await w.write(data); }
              finally { w.releaseLock(); }
            }
            async seek(position) {
              return this.write({ type: "seek", position });
            }
            async truncate(size) {
              return this.write({ type: "truncate", size });
            }
            get [Symbol.toStringTag]() { return "FileSystemWritableFileStream"; }
          }

          class FileSystemFileHandle extends FileSystemHandle {
            constructor(segments) { super("file", segments); }
            async getFile() {
              const info = native.readFile(this._segments);
              return new File([info.bytes], this.name, {
                type: guessMime(this.name),
                lastModified: info.lastModified
              });
            }
            async createWritable(options = {}) {
              const id = native.stageCreate(this._segments, Boolean(options?.keepExistingData));
              return new FileSystemWritableFileStream(id);
            }
            async createSyncAccessHandle() {
              const id = native.syncOpen(this._segments);
              return new FileSystemSyncAccessHandle(id);
            }
            get [Symbol.toStringTag]() { return "FileSystemFileHandle"; }
          }

          class FileSystemDirectoryHandle extends FileSystemHandle {
            constructor(segments) { super("directory", segments); }
            async getFileHandle(name, options = {}) {
              const child = [...this._segments, String(name)];
              native.getFileHandle(child, Boolean(options?.create));
              return new FileSystemFileHandle(child);
            }
            async getDirectoryHandle(name, options = {}) {
              const child = [...this._segments, String(name)];
              native.getDirectoryHandle(child, Boolean(options?.create));
              return new FileSystemDirectoryHandle(child);
            }
            async removeEntry(name, options = {}) {
              const child = [...this._segments, String(name)];
              native.removeEntry(child, Boolean(options?.recursive));
            }
            async resolve(possibleDescendant) {
              if (!(possibleDescendant instanceof FileSystemHandle)) return null;
              if (possibleDescendant._segments.length < this._segments.length) return null;
              for (let i = 0; i < this._segments.length; i++) {
                if (possibleDescendant._segments[i] !== this._segments[i]) return null;
              }
              return possibleDescendant._segments.slice(this._segments.length);
            }
            async *entries() {
              const list = native.listDir(this._segments);
              for (const item of list) {
                const segs = [...this._segments, item.name];
                const h = item.kind === "directory"
                  ? new FileSystemDirectoryHandle(segs)
                  : new FileSystemFileHandle(segs);
                yield [item.name, h];
              }
            }
            async *keys() {
              for await (const [k] of this.entries()) yield k;
            }
            async *values() {
              for await (const [, v] of this.entries()) yield v;
            }
            [Symbol.asyncIterator]() { return this.entries(); }
            get [Symbol.toStringTag]() { return "FileSystemDirectoryHandle"; }
          }

          class StorageManager {
            async getDirectory() {
              native.ensureRoot();
              return new FileSystemDirectoryHandle([]);
            }
            async estimate() { return native.estimate(); }
            async persisted() { return true; }
            async persist() { return true; }
            get [Symbol.toStringTag]() { return "StorageManager"; }
          }

          g.StorageManager = StorageManager;
          g.FileSystemHandle = FileSystemHandle;
          g.FileSystemFileHandle = FileSystemFileHandle;
          g.FileSystemDirectoryHandle = FileSystemDirectoryHandle;
          g.FileSystemWritableFileStream = FileSystemWritableFileStream;
          g.FileSystemSyncAccessHandle = FileSystemSyncAccessHandle;
          if (!g.navigator) g.navigator = {};
          g.navigator.storage = new StorageManager();
        })"#,
        "<eno-opfs>",
    )?;
    let g = vm.global();
    vm.call(install_js, vm.undefined(), &[g, native])?;
    Ok(())
}
