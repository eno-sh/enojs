use crate::ssh_api::{
    SftpServerCfg, SshClientHandler, connect_ssh_handle, create_ssh_server_with_defaults,
    parse_ssh_connect_opts, spawn_api_promise,
};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use russh::server::Msg;
use russh::{Channel, Disconnect, client};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode, Version,
};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Mutex;

fn status_ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".to_string(),
        language_tag: "en-US".to_string(),
    }
}

fn map_io_status(err: std::io::Error) -> StatusCode {
    match err.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        std::io::ErrorKind::AlreadyExists => StatusCode::Failure,
        _ => StatusCode::Failure,
    }
}

fn sftp_string_to_lossy(s: &SftpString) -> String {
    s.clone()
}

fn attrs_to_js(vm: &JsVm, attrs: &FileAttributes) -> Result<JsValue, JsValue> {
    let o = vm.create_object();
    vm.set(o, "size", vm.number(attrs.len() as f64))?;
    vm.set(o, "isFile", vm.bool(attrs.is_regular()))?;
    vm.set(o, "isDirectory", vm.bool(attrs.is_dir()))?;
    vm.set(o, "isSymlink", vm.bool(attrs.is_symlink()))?;
    vm.set(
        o,
        "permissions",
        attrs
            .permissions
            .map_or_else(|| vm.null(), |p| vm.number(f64::from(p))),
    )?;
    vm.set(
        o,
        "atime",
        attrs
            .atime
            .map_or_else(|| vm.null(), |t| vm.number(f64::from(t))),
    )?;
    vm.set(
        o,
        "mtime",
        attrs
            .mtime
            .map_or_else(|| vm.null(), |t| vm.number(f64::from(t))),
    )?;
    vm.set(
        o,
        "uid",
        attrs
            .uid
            .map_or_else(|| vm.null(), |u| vm.number(f64::from(u))),
    )?;
    vm.set(
        o,
        "gid",
        attrs
            .gid
            .map_or_else(|| vm.null(), |g| vm.number(f64::from(g))),
    )?;
    Ok(o)
}

fn parse_open_flags(vm: &JsVm, val: JsValue) -> Result<OpenFlags, JsValue> {
    if let Some(n) = val.as_f64() {
        return Ok(OpenFlags::from_bits_truncate(n as u32));
    }
    let s = vm.to_utf8(val)?;
    let flags = match s.as_str() {
        "r" => OpenFlags::READ,
        "r+" => OpenFlags::READ | OpenFlags::WRITE,
        "w" => OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
        "w+" => OpenFlags::READ | OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
        "wx" => OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        "wx+" => OpenFlags::READ | OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        "a" => OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::APPEND,
        "a+" => OpenFlags::READ | OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::APPEND,
        _ => {
            return vm.throw_type_error(&format!("Invalid SFTP open flags '{s}'"));
        }
    };
    Ok(flags)
}

struct OpenDirEntry {
    files: Vec<File>,
    sent: bool,
}

struct LocalFsSftpHandler {
    root_dir: PathBuf,
    read_only: bool,
    version_seen: Option<u32>,
    next_id: AtomicU64,
    files: HashMap<SftpHandle, (tokio::fs::File, PathBuf)>,
    dirs: HashMap<SftpHandle, OpenDirEntry>,
}

impl LocalFsSftpHandler {
    fn new(cfg: SftpServerCfg) -> Self {
        let root_dir = std::fs::canonicalize(&cfg.root_dir).unwrap_or(cfg.root_dir);
        Self {
            root_dir,
            read_only: cfg.read_only,
            version_seen: None,
            next_id: AtomicU64::new(1),
            files: HashMap::new(),
            dirs: HashMap::new(),
        }
    }

    fn next_handle(&self, prefix: &str) -> SftpHandle {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        SftpHandle::from(format!("{prefix}-{n}"))
    }

    /// Resolves a remote SFTP path strictly inside `self.root_dir`.
    fn resolve_jailed(&self, raw: &str, follow_leaf: bool) -> Result<(PathBuf, String), StatusCode> {
        let mut parts: Vec<String> = Vec::new();
        for seg in raw.split(['/', '\\']) {
            match seg {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                other => parts.push(other.to_string()),
            }
        }
        let mut candidate = self.root_dir.clone();
        for p in &parts {
            candidate.push(p);
        }

        // Verify longest existing ancestor stays inside `self.root_dir`
        if follow_leaf {
            if let Ok(canon) = std::fs::canonicalize(&candidate) {
                if !canon.starts_with(&self.root_dir) {
                    return Err(StatusCode::PermissionDenied);
                }
            } else {
                self.check_existing_ancestor(&candidate)?;
            }
        } else {
            if let Some(parent) = candidate.parent() {
                self.check_existing_ancestor(parent)?;
            }
        }

        let virt = if parts.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", parts.join("/"))
        };
        Ok((candidate, virt))
    }

    fn check_existing_ancestor(&self, path: &Path) -> Result<(), StatusCode> {
        let mut cur = path.to_path_buf();
        while !cur.exists() {
            if !cur.pop() {
                return Err(StatusCode::PermissionDenied);
            }
        }
        let canon = std::fs::canonicalize(&cur).map_err(map_io_status)?;
        if !canon.starts_with(&self.root_dir) {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(())
    }

    fn ensure_writable(&self) -> Result<(), StatusCode> {
        if self.read_only {
            Err(StatusCode::PermissionDenied)
        } else {
            Ok(())
        }
    }
}

impl russh_sftp::server::Handler for LocalFsSftpHandler {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        if self.version_seen.is_some() {
            return Err(StatusCode::ConnectionLost);
        }
        self.version_seen = Some(version);
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        if pflags.intersects(OpenFlags::WRITE | OpenFlags::APPEND | OpenFlags::CREATE | OpenFlags::TRUNCATE) {
            self.ensure_writable()?;
        }
        let raw = sftp_string_to_lossy(&filename);
        let (path, _) = self.resolve_jailed(&raw, true)?;
        let mut std_opts = std::fs::OpenOptions::from(pflags);
        // SFTPv3 clients sometimes pass TRUNCATE/CREATE without explicit WRITE/READ bits.
        if !pflags.intersects(OpenFlags::READ | OpenFlags::WRITE | OpenFlags::APPEND) {
            std_opts.read(true);
        }
        let file = tokio::fs::OpenOptions::from(std_opts)
            .open(&path)
            .await
            .map_err(map_io_status)?;
        let handle = self.next_handle("f");
        self.files.insert(handle.clone(), (file, path));
        Ok(Handle { id, handle })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        if self.files.remove(&handle).is_some() || self.dirs.remove(&handle).is_some() {
            Ok(status_ok(id))
        } else {
            Err(StatusCode::BadMessage)
        }
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let Some((file, _)) = self.files.get_mut(&handle) else {
            return Err(StatusCode::BadMessage);
        };
        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(map_io_status)?;
        let cap = (len as usize).min(262_144);
        let mut buf = vec![0u8; cap];
        let n = file.read(&mut buf).await.map_err(map_io_status)?;
        if n == 0 && cap > 0 {
            return Err(StatusCode::Eof);
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let Some((file, _)) = self.files.get_mut(&handle) else {
            return Err(StatusCode::BadMessage);
        };
        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(map_io_status)?;
        file.write_all(&data).await.map_err(map_io_status)?;
        file.flush().await.map_err(map_io_status)?;
        Ok(status_ok(id))
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let raw = sftp_string_to_lossy(&path);
        let (fs_path, _) = self.resolve_jailed(&raw, false)?;
        let meta = tokio::fs::symlink_metadata(&fs_path)
            .await
            .map_err(map_io_status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&meta),
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let raw = sftp_string_to_lossy(&path);
        let (fs_path, _) = self.resolve_jailed(&raw, true)?;
        let meta = tokio::fs::metadata(&fs_path).await.map_err(map_io_status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&meta),
        })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let Some((file, _)) = self.files.get(&handle) else {
            return Err(StatusCode::BadMessage);
        };
        let meta = file.metadata().await.map_err(map_io_status)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&meta),
        })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let raw = sftp_string_to_lossy(&path);
        let (fs_path, _) = self.resolve_jailed(&raw, true)?;
        apply_attrs(&fs_path, &attrs).await?;
        Ok(status_ok(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: SftpHandle,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let Some((_, path)) = self.files.get(&handle) else {
            return Err(StatusCode::BadMessage);
        };
        let path = path.clone();
        apply_attrs(&path, &attrs).await?;
        Ok(status_ok(id))
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let raw = sftp_string_to_lossy(&path);
        let (dir_path, _) = self.resolve_jailed(&raw, true)?;
        let mut rd = tokio::fs::read_dir(&dir_path).await.map_err(map_io_status)?;
        let mut files = Vec::new();
        while let Some(entry) = rd.next_entry().await.map_err(map_io_status)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let attrs = match tokio::fs::symlink_metadata(entry.path()).await {
                Ok(m) => FileAttributes::from(&m),
                Err(_) => FileAttributes::empty(),
            };
            files.push(File::new(name, attrs));
        }
        let handle = self.next_handle("d");
        self.dirs.insert(handle.clone(), OpenDirEntry { files, sent: false });
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let Some(entry) = self.dirs.get_mut(&handle) else {
            return Err(StatusCode::BadMessage);
        };
        if entry.sent {
            return Err(StatusCode::Eof);
        }
        entry.sent = true;
        Ok(Name {
            id,
            files: std::mem::take(&mut entry.files),
        })
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let raw = sftp_string_to_lossy(&filename);
        let (fs_path, _) = self.resolve_jailed(&raw, false)?;
        tokio::fs::remove_file(&fs_path).await.map_err(map_io_status)?;
        Ok(status_ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let raw = sftp_string_to_lossy(&path);
        let (fs_path, _) = self.resolve_jailed(&raw, true)?;
        tokio::fs::create_dir(&fs_path).await.map_err(map_io_status)?;
        Ok(status_ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let raw = sftp_string_to_lossy(&path);
        let (fs_path, _) = self.resolve_jailed(&raw, false)?;
        if fs_path == self.root_dir {
            return Err(StatusCode::PermissionDenied);
        }
        tokio::fs::remove_dir(&fs_path).await.map_err(map_io_status)?;
        Ok(status_ok(id))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let raw = sftp_string_to_lossy(&path);
        let (_, virt) = self.resolve_jailed(&raw, true)?;
        Ok(Name {
            id,
            files: vec![File::dummy(virt)],
        })
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let (old_fs, _) = self.resolve_jailed(&sftp_string_to_lossy(&oldpath), false)?;
        let (new_fs, _) = self.resolve_jailed(&sftp_string_to_lossy(&newpath), true)?;
        tokio::fs::rename(&old_fs, &new_fs).await.map_err(map_io_status)?;
        Ok(status_ok(id))
    }

    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let (fs_path, _) = self.resolve_jailed(&sftp_string_to_lossy(&path), false)?;
        let target = tokio::fs::read_link(&fs_path).await.map_err(map_io_status)?;
        let virt_target = if target.is_absolute() {
            match target.strip_prefix(&self.root_dir) {
                Ok(rel) => format!("/{}", to_posix_rel(rel)),
                Err(_) => target.to_string_lossy().into_owned(),
            }
        } else {
            target.to_string_lossy().into_owned()
        };
        Ok(Name {
            id,
            files: vec![File::dummy(virt_target)],
        })
    }

    async fn symlink(
        &mut self,
        id: u32,
        linkpath: SftpString,
        targetpath: SftpString,
    ) -> Result<Status, Self::Error> {
        self.ensure_writable()?;
        let (target_fs, _) = self.resolve_jailed(&sftp_string_to_lossy(&linkpath), true)?;
        let (link_fs, _) = self.resolve_jailed(&sftp_string_to_lossy(&targetpath), false)?;
        #[cfg(unix)]
        tokio::fs::symlink(&target_fs, &link_fs)
            .await
            .map_err(map_io_status)?;
        #[cfg(not(unix))]
        let _ = (&target_fs, &link_fs);
        Ok(status_ok(id))
    }
}

fn to_posix_rel(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

async fn apply_attrs(path: &Path, attrs: &FileAttributes) -> Result<(), StatusCode> {
    if let Some(sz) = attrs.size {
        let f = tokio::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .await
            .map_err(map_io_status)?;
        f.set_len(sz).await.map_err(map_io_status)?;
    }
    #[cfg(unix)]
    if let Some(perm) = attrs.permissions {
        use std::os::unix::fs::PermissionsExt;
        let p = std::fs::Permissions::from_mode(perm & 0o7777);
        tokio::fs::set_permissions(path, p)
            .await
            .map_err(map_io_status)?;
    }
    Ok(())
}

pub(crate) async fn serve_sftp_channel(channel: Channel<Msg>, cfg: SftpServerCfg) {
    let handler = LocalFsSftpHandler::new(cfg);
    russh_sftp::server::run(channel.into_stream(), handler).await;
}

fn build_file_handle_object(
    vm: &JsVm,
    file: russh_sftp::client::fs::File,
) -> Result<JsValue, JsValue> {
    let fh_obj = vm.create_object();
    let file_arc = Arc::new(Mutex::new(Some(file)));

    let f_read = file_arc.clone();
    vm.set_method(fh_obj, "read", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let len = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as usize)
            .unwrap_or(4096);
        let offset = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as u64);
        let f = f_read.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = f.lock().await;
            let file = guard
                .as_mut()
                .ok_or_else(|| "SFTP file handle is closed".to_string())?;
            if let Some(off) = offset {
                file.seek(SeekFrom::Start(off))
                    .await
                    .map_err(|e| format!("SFTP seek failed: {e}"))?;
            }
            let mut buf = vec![0u8; len];
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| format!("SFTP read failed: {e}"))?;
            buf.truncate(n);
            Ok(move |vm: &JsVm| vm.create_uint8_array(&buf))
        })
    })?;

    let f_write = file_arc.clone();
    vm.set_method(fh_obj, "write", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let data_val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let data = vm
            .extract_bytes(data_val)
            .unwrap_or_else(|| vm.to_utf8(data_val).unwrap_or_default().into_bytes());
        let offset = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as u64);
        let f = f_write.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = f.lock().await;
            let file = guard
                .as_mut()
                .ok_or_else(|| "SFTP file handle is closed".to_string())?;
            if let Some(off) = offset {
                file.seek(SeekFrom::Start(off))
                    .await
                    .map_err(|e| format!("SFTP seek failed: {e}"))?;
            }
            file.write_all(&data)
                .await
                .map_err(|e| format!("SFTP write failed: {e}"))?;
            let written = data.len();
            Ok(move |vm: &JsVm| Ok(vm.number(written as f64)))
        })
    })?;

    let f_stat = file_arc.clone();
    vm.set_method(fh_obj, "stat", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let f = f_stat.clone();
        spawn_api_promise(vm, &host, async move {
            let guard = f.lock().await;
            let file = guard
                .as_ref()
                .ok_or_else(|| "SFTP file handle is closed".to_string())?;
            let meta = file
                .metadata()
                .await
                .map_err(|e| format!("SFTP fstat failed: {e}"))?;
            Ok(move |vm: &JsVm| attrs_to_js(vm, &meta))
        })
    })?;

    let f_flush = file_arc.clone();
    vm.set_method(fh_obj, "flush", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let f = f_flush.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = f.lock().await;
            let file = guard
                .as_mut()
                .ok_or_else(|| "SFTP file handle is closed".to_string())?;
            file.flush()
                .await
                .map_err(|e| format!("SFTP flush failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let f_close = file_arc;
    vm.set_method(fh_obj, "close", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let f = f_close.clone();
        spawn_api_promise(vm, &host, async move {
            let taken = f.lock().await.take();
            if let Some(file) = taken {
                let _ = file.close().await;
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    Ok(fh_obj)
}

pub(crate) fn build_sftp_client_object(
    vm: &JsVm,
    sftp: SftpSession,
    owned_ssh: Option<client::Handle<SshClientHandler>>,
    fingerprint: Option<String>,
) -> Result<JsValue, JsValue> {
    let cli = vm.create_object();
    let sftp_arc = Arc::new(Mutex::new(Some(Arc::new(sftp))));
    let ssh_arc = Arc::new(Mutex::new(owned_ssh));

    vm.set(
        cli,
        "hostFingerprint",
        fingerprint
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;

    let active_session = |s: &Arc<Mutex<Option<Arc<SftpSession>>>>| -> Result<Arc<SftpSession>, String> {
        // Blocking try_lock isn't needed inside async blocks; helper below locks cleanly.
        let _ = s;
        Err("unreachable".to_string())
    };
    let _ = active_session;

    macro_rules! clone_sftp {
        ($arc:expr) => {{
            $arc.lock()
                .await
                .clone()
                .ok_or_else(|| "SFTP session is closed".to_string())?
        }};
    }

    // realpath / canonicalize
    let s = sftp_arc.clone();
    vm.set_method(cli, "realpath", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let out = sess
                .canonicalize(path)
                .await
                .map_err(|e| format!("SFTP realpath failed: {e}"))?;
            let text = sftp_string_to_lossy(&out);
            Ok(move |vm: &JsVm| Ok(vm.string(&text)))
        })
    })?;
    let realpath_fn = vm.get(cli, "realpath")?;
    vm.set(cli, "canonicalize", realpath_fn)?;

    // readdir / readDir / list
    let s = sftp_arc.clone();
    vm.set_method(cli, "readdir", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = args
            .first()
            .filter(|v| !v.is_undefined())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| ".".to_string());
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let entries = sess
                .read_dir(path)
                .await
                .map_err(|e| format!("SFTP readdir failed: {e}"))?;
            let items: Vec<(String, String, FileAttributes)> = entries
                .map(|entry| {
                    (
                        sftp_string_to_lossy(&entry.file_name()),
                        sftp_string_to_lossy(&entry.path()),
                        entry.metadata(),
                    )
                })
                .collect();
            Ok(move |vm: &JsVm| {
                let mut js_items = Vec::with_capacity(items.len());
                for (name, full_path, attrs) in items {
                    let item = attrs_to_js(vm, &attrs)?;
                    vm.set_str(item, "name", &name)?;
                    vm.set_str(item, "path", &full_path)?;
                    js_items.push(item);
                }
                Ok(vm.create_array(&js_items))
            })
        })
    })?;
    let readdir_fn = vm.get(cli, "readdir")?;
    vm.set(cli, "readDir", readdir_fn)?;
    vm.set(cli, "list", readdir_fn)?;

    // stat / lstat / exists
    let s = sftp_arc.clone();
    vm.set_method(cli, "stat", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let meta = sess
                .metadata(path)
                .await
                .map_err(|e| format!("SFTP stat failed: {e}"))?;
            Ok(move |vm: &JsVm| attrs_to_js(vm, &meta))
        })
    })?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "lstat", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let meta = sess
                .symlink_metadata(path)
                .await
                .map_err(|e| format!("SFTP lstat failed: {e}"))?;
            Ok(move |vm: &JsVm| attrs_to_js(vm, &meta))
        })
    })?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "exists", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let ok = sess
                .try_exists(path)
                .await
                .map_err(|e| format!("SFTP exists failed: {e}"))?;
            Ok(move |vm: &JsVm| Ok(vm.bool(ok)))
        })
    })?;

    // readFile / readText
    let s = sftp_arc.clone();
    vm.set_method(cli, "readFile", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let encoding = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .and_then(|v| {
                if v.is_string() {
                    v.as_string()
                } else {
                    vm.get(*v, "encoding").ok().and_then(|e| e.as_string())
                }
            });
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let bytes = sess
                .read(path)
                .await
                .map_err(|e| format!("SFTP readFile failed: {e}"))?;
            Ok(move |vm: &JsVm| {
                if let Some(enc) = encoding {
                    if enc.eq_ignore_ascii_case("utf8") || enc.eq_ignore_ascii_case("utf-8") {
                        return Ok(vm.string(&String::from_utf8_lossy(&bytes)));
                    }
                }
                vm.create_uint8_array(&bytes)
            })
        })
    })?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "readText", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let bytes = sess
                .read(path)
                .await
                .map_err(|e| format!("SFTP readText failed: {e}"))?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok(move |vm: &JsVm| Ok(vm.string(&text)))
        })
    })?;

    // writeFile / writeText / appendFile
    let s = sftp_arc.clone();
    vm.set_method(cli, "writeFile", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let data_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(data_val)
            .unwrap_or_else(|| vm.to_utf8(data_val).unwrap_or_default().into_bytes());
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            sess.write(path, &bytes)
                .await
                .map_err(|e| format!("SFTP writeFile failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;
    let wf_fn = vm.get(cli, "writeFile")?;
    vm.set(cli, "writeText", wf_fn)?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "appendFile", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let data_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(data_val)
            .unwrap_or_else(|| vm.to_utf8(data_val).unwrap_or_default().into_bytes());
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let mut file = sess
                .open_with_flags(path, OpenFlags::CREATE | OpenFlags::APPEND | OpenFlags::WRITE)
                .await
                .map_err(|e| format!("SFTP append open failed: {e}"))?;
            let meta = file.metadata().await.ok();
            let start = meta.map_or(0, |m| m.len());
            let _ = file.seek(SeekFrom::Start(start)).await;
            file.write_all(&bytes)
                .await
                .map_err(|e| format!("SFTP append write failed: {e}"))?;
            file.close()
                .await
                .map_err(|e| format!("SFTP append close failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    // putFile / fastPut & getFile / fastGet
    let s = sftp_arc.clone();
    vm.set_method(cli, "putFile", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let local_path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let remote_path = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let bytes = tokio::fs::read(&local_path)
                .await
                .map_err(|e| format!("Failed reading local '{local_path}': {e}"))?;
            let len = bytes.len();
            sess.write(remote_path, &bytes)
                .await
                .map_err(|e| format!("SFTP putFile failed: {e}"))?;
            Ok(move |vm: &JsVm| Ok(vm.number(len as f64)))
        })
    })?;
    let put_fn = vm.get(cli, "putFile")?;
    vm.set(cli, "fastPut", put_fn)?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "getFile", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let remote_path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let local_path = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let bytes = sess
                .read(remote_path)
                .await
                .map_err(|e| format!("SFTP getFile failed: {e}"))?;
            let len = bytes.len();
            if let Some(parent) = Path::new(&local_path).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
            }
            tokio::fs::write(&local_path, &bytes)
                .await
                .map_err(|e| format!("Failed writing local '{local_path}': {e}"))?;
            Ok(move |vm: &JsVm| Ok(vm.number(len as f64)))
        })
    })?;
    let get_fn = vm.get(cli, "getFile")?;
    vm.set(cli, "fastGet", get_fn)?;

    // mkdir / createDir
    let s = sftp_arc.clone();
    vm.set_method(cli, "mkdir", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let recursive = args
            .get(1)
            .is_some_and(|v| v.is_object_like() && vm.get(*v, "recursive").ok().is_some_and(|b| b.to_bool()));
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            if !recursive {
                sess.create_dir(path)
                    .await
                    .map_err(|e| format!("SFTP mkdir failed: {e}"))?;
            } else {
                let mut cur = if path.starts_with('/') {
                    "/".to_string()
                } else {
                    String::new()
                };
                for seg in path.split('/').filter(|p| !p.is_empty()) {
                    if !cur.is_empty() && !cur.ends_with('/') {
                        cur.push('/');
                    }
                    cur.push_str(seg);
                    if !sess.try_exists(cur.as_str()).await.unwrap_or(false) {
                        sess.create_dir(cur.as_str())
                            .await
                            .map_err(|e| format!("SFTP mkdir -p failed: {e}"))?;
                    }
                }
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;
    let mkdir_fn = vm.get(cli, "mkdir")?;
    vm.set(cli, "createDir", mkdir_fn)?;

    // rmdir / removeDir
    let s = sftp_arc.clone();
    vm.set_method(cli, "rmdir", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            sess.remove_dir(path)
                .await
                .map_err(|e| format!("SFTP rmdir failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;
    let rmdir_fn = vm.get(cli, "rmdir")?;
    vm.set(cli, "removeDir", rmdir_fn)?;

    // unlink / rm / removeFile
    let s = sftp_arc.clone();
    vm.set_method(cli, "unlink", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            sess.remove_file(path)
                .await
                .map_err(|e| format!("SFTP unlink failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;
    let unlink_fn = vm.get(cli, "unlink")?;
    vm.set(cli, "rm", unlink_fn)?;
    vm.set(cli, "removeFile", unlink_fn)?;

    // rename
    let s = sftp_arc.clone();
    vm.set_method(cli, "rename", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let old_p = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let new_p = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            sess.rename(old_p, new_p)
                .await
                .map_err(|e| format!("SFTP rename failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    // symlink / readlink
    let s = sftp_arc.clone();
    vm.set_method(cli, "symlink", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let target = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let link = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            sess.symlink(target, link)
                .await
                .map_err(|e| format!("SFTP symlink failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let s = sftp_arc.clone();
    vm.set_method(cli, "readlink", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let target = sess
                .read_link(path)
                .await
                .map_err(|e| format!("SFTP readlink failed: {e}"))?;
            let text = sftp_string_to_lossy(&target);
            Ok(move |vm: &JsVm| Ok(vm.string(&text)))
        })
    })?;

    // chmod
    let s = sftp_arc.clone();
    vm.set_method(cli, "chmod", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let mode = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0o644 as f64) as u32;
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let mut attrs = FileAttributes::empty();
            attrs.permissions = Some(mode);
            sess.set_metadata(path, attrs)
                .await
                .map_err(|e| format!("SFTP chmod failed: {e}"))?;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    // open(path, flags?) -> Promise<SftpFileHandle>
    let s = sftp_arc.clone();
    vm.set_method(cli, "open", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let flags = match args.get(1).copied().filter(|v| !v.is_undefined()) {
            Some(v) => parse_open_flags(vm, v)?,
            None => OpenFlags::READ,
        };
        let s_ref = s.clone();
        spawn_api_promise(vm, &host, async move {
            let sess = clone_sftp!(s_ref);
            let file = sess
                .open_with_flags(path, flags)
                .await
                .map_err(|e| format!("SFTP open failed: {e}"))?;
            Ok(move |vm: &JsVm| build_file_handle_object(vm, file))
        })
    })?;

    // close() -> Promise<void>
    let s_close = sftp_arc;
    let ssh_close = ssh_arc;
    vm.set_method(cli, "close", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let s_ref = s_close.clone();
        let ssh_ref = ssh_close.clone();
        spawn_api_promise(vm, &host, async move {
            let taken = s_ref.lock().await.take();
            if let Some(sess) = taken {
                let _ = sess.close().await;
            }
            let ssh_taken = ssh_ref.lock().await.take();
            if let Some(handle) = ssh_taken {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let close_fn = vm.get(cli, "close")?;
    vm.set(cli, "end", close_fn)?;

    Ok(cli)
}

pub fn register_eno_sftp(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // connect(options) -> Promise<SftpClient>
    vm.set_method(obj, "connect", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let params = parse_ssh_connect_opts(vm, opts, "sftp.connect")?;
        let timeout_secs = params.timeout_secs;

        spawn_api_promise(vm, &host_rt, async move {
            let (session, fp) = connect_ssh_handle(params).await?;
            let chan = session
                .channel_open_session()
                .await
                .map_err(|e| format!("SSH channel_open_session failed: {e}"))?;
            chan.request_subsystem(true, "sftp")
                .await
                .map_err(|e| format!("SFTP subsystem request failed: {e}"))?;
            let sftp = SftpSession::new(chan.into_stream())
                .await
                .map_err(|e| format!("SFTP init failed: {e}"))?;
            sftp.set_timeout(timeout_secs);
            Ok(move |vm: &JsVm| build_sftp_client_object(vm, sftp, Some(session), fp))
        })
    })?;

    // createServer(options) -> SSH+SFTP server backed by russh + russh-sftp
    vm.set_method(obj, "createServer", 1, |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let default_cfg = Some(SftpServerCfg {
            root_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            read_only: false,
        });
        create_ssh_server_with_defaults(vm, opts, None, default_cfg)
    })?;

    let flags = vm.create_object();
    vm.set(flags, "READ", vm.number(f64::from(OpenFlags::READ.bits())))?;
    vm.set(flags, "WRITE", vm.number(f64::from(OpenFlags::WRITE.bits())))?;
    vm.set(flags, "APPEND", vm.number(f64::from(OpenFlags::APPEND.bits())))?;
    vm.set(flags, "CREATE", vm.number(f64::from(OpenFlags::CREATE.bits())))?;
    vm.set(flags, "TRUNCATE", vm.number(f64::from(OpenFlags::TRUNCATE.bits())))?;
    vm.set(flags, "EXCLUDE", vm.number(f64::from(OpenFlags::EXCLUDE.bits())))?;
    vm.set(obj, "OpenFlags", flags)?;

    Ok(obj)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh_api::{SftpServerCfg, generate_ed25519_keypair};
    use russh::server::{self, Server as _};
    use std::sync::Arc;
    use tokio::net::TcpListener;

    #[tokio::test(flavor = "current_thread")]
    async fn sftp_roundtrip() {
        let dir = std::env::temp_dir().join("eno_sftp_unit_test");
        let _ = std::fs::create_dir_all(&dir);
        let key = generate_ed25519_keypair().unwrap();
        let cfg = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        struct TestSrv(PathBuf, Arc<Mutex<HashMap<russh::ChannelId, Channel<Msg>>>>);
        impl server::Server for TestSrv {
            type Handler = Self;
            fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
                Self(self.0.clone(), Arc::new(Mutex::new(HashMap::new())))
            }
        }
        impl server::Handler for TestSrv {
            type Error = russh::Error;
            async fn auth_password(&mut self, _: &str, _: &str) -> Result<server::Auth, Self::Error> {
                Ok(server::Auth::Accept)
            }
            async fn channel_open_session(
                &mut self,
                channel: Channel<Msg>,
                reply: server::ChannelOpenHandle,
                _: &mut server::Session,
            ) -> Result<(), Self::Error> {
                self.1.lock().await.insert(channel.id(), channel);
                reply.accept().await;
                Ok(())
            }
            async fn subsystem_request(
                &mut self,
                channel_id: russh::ChannelId,
                name: &str,
                session: &mut server::Session,
            ) -> Result<(), Self::Error> {
                eprintln!("TESTSRV subsystem_request: {name}");
                if name == "sftp" {
                    if let Some(ch) = self.1.lock().await.remove(&channel_id) {
                        let _ = session.channel_success(channel_id);
                        serve_sftp_channel(ch, SftpServerCfg { root_dir: self.0.clone(), read_only: false }).await;
                        return Ok(());
                    }
                }
                let _ = session.channel_failure(channel_id);
                Ok(())
            }
        }

        let mut srv = TestSrv(dir.clone(), Arc::new(Mutex::new(HashMap::new())));
        tokio::spawn(async move {
            let _ = srv.run_on_socket(cfg, &listener).await;
        });

        struct TestClient;
        impl client::Handler for TestClient {
            type Error = russh::Error;
            async fn check_server_key(
                &mut self,
                _: &russh::keys::PublicKeyOrCertificate,
            ) -> Result<bool, Self::Error> {
                Ok(true)
            }
        }

        let c_cfg = Arc::new(client::Config::default());
        let mut session = client::connect(c_cfg, addr, TestClient).await.unwrap();
        assert!(session.authenticate_password("u", "p").await.unwrap().success());
        let chan = session.channel_open_session().await.unwrap();
        chan.request_subsystem(true, "sftp").await.unwrap();
        let sftp = SftpSession::new(chan.into_stream()).await.unwrap();
        sftp.write("hello.txt", b"world").await.unwrap();
        assert_eq!(sftp.read("hello.txt").await.unwrap(), b"world");

        // Also test via connect_ssh_handle (with SshClientHandler)
        let (h2, _) = connect_ssh_handle(crate::ssh_api::SshConnectOpts {
            host: addr.ip().to_string(),
            port: addr.port(),
            username: "u".to_string(),
            password: Some("p".to_string()),
            private_key: None,
            private_key_path: None,
            passphrase: None,
            expected_fp: None,
            strict: false,
            keepalive_ms: None,
            timeout_secs: 10,
        }).await.unwrap();
        let ch2 = h2.channel_open_session().await.unwrap();
        ch2.request_subsystem(true, "sftp").await.unwrap();
        let sftp2 = SftpSession::new(ch2.into_stream()).await.unwrap();
        assert_eq!(sftp2.read("hello.txt").await.unwrap(), b"world");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
