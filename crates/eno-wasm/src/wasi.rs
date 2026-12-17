use crate::mem::*;
#[cfg(feature = "libgc")]
#[cfg(feature = "libgc")]
use libwasm_engine::runtime::heap::Visitor as StoreVisitor;
use libwasm_engine::runtime::{
    ExternValue, HostFunction, HostOutcome, MarkedValues, MemoryAddress, Store, Trap,
    Value as WasmValue,
};
use libwasm_engine::types::FuncType;
use rand::RngCore;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const WASI_EXIT_TRAP_PREFIX: &str = "__ENO_WASI_EXIT__:";

const FILETYPE_UNKNOWN: u8 = 0;
const FILETYPE_CHARACTER_DEVICE: u8 = 2;
const FILETYPE_DIRECTORY: u8 = 3;
const FILETYPE_REGULAR_FILE: u8 = 4;

#[derive(Clone, Debug)]
pub struct WasiConfig {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub preopens: Vec<(String, PathBuf)>,
    pub inherit_stdio: bool,
}

impl Default for WasiConfig {
    fn default() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cwd_canon = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        Self {
            args: Vec::new(),
            env: std::env::vars().collect(),
            preopens: vec![
                ("/".to_string(), cwd_canon.clone()),
                (cwd_canon.to_string_lossy().into_owned(), cwd_canon),
                ("/tmp".to_string(), std::env::temp_dir()),
            ],
            inherit_stdio: true,
        }
    }
}

pub enum FdEntry {
    Stdin,
    Stdout,
    Stderr,
    PreopenDir {
        guest_name: String,
        host_path: PathBuf,
    },
    OpenDir {
        host_path: PathBuf,
    },
    OpenFile {
        file: File,
        host_path: PathBuf,
        fdflags: u16,
    },
}

pub struct WasiState {
    pub args: Vec<String>,
    pub env_kv: Vec<String>,
    pub fds: HashMap<u32, FdEntry>,
    pub next_fd: u32,
    pub memory: Rc<Cell<Option<MemoryAddress>>>,
    pub exit_code: Rc<Cell<Option<i32>>>,
    pub start_instant: Instant,
}

impl WasiState {
    pub fn new(cfg: WasiConfig) -> Self {
        let mut fds = HashMap::new();
        if cfg.inherit_stdio {
            fds.insert(0, FdEntry::Stdin);
            fds.insert(1, FdEntry::Stdout);
            fds.insert(2, FdEntry::Stderr);
        }
        let mut next_fd = 3u32;
        for (guest_name, host_path) in cfg.preopens {
            let canon = std::fs::canonicalize(&host_path).unwrap_or(host_path);
            fds.insert(
                next_fd,
                FdEntry::PreopenDir {
                    guest_name,
                    host_path: canon,
                },
            );
            next_fd += 1;
        }

        let env_kv = cfg
            .env
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();

        Self {
            args: cfg.args,
            env_kv,
            fds,
            next_fd,
            memory: Rc::new(Cell::new(None)),
            exit_code: Rc::new(Cell::new(None)),
            start_instant: Instant::now(),
        }
    }

    fn alloc_fd(&mut self, entry: FdEntry) -> u32 {
        let fd = self.next_fd;
        self.next_fd += 1;
        self.fds.insert(fd, entry);
        fd
    }

    fn resolve_dir_path(&self, dirfd: u32, rel_path: &str) -> Result<PathBuf, i32> {
        let (guest_name, base) = match self.fds.get(&dirfd) {
            Some(FdEntry::PreopenDir {
                guest_name,
                host_path,
            }) => (guest_name.as_str(), host_path),
            Some(FdEntry::OpenDir { host_path }) => ("", host_path),
            Some(_) => return Err(ERRNO_NOTDIR),
            None => return Err(ERRNO_BADF),
        };

        let rel = Path::new(rel_path);
        let mut resolved = base.clone();
        for comp in rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => resolved.push(seg),
                Component::ParentDir => {
                    if resolved == *base {
                        return Err(ERRNO_PERM);
                    }
                    resolved.pop();
                }
                Component::RootDir => {
                    if guest_name != "/" {
                        resolved = base.clone();
                    }
                }
                Component::Prefix(_) => return Err(ERRNO_PERM),
            }
        }
        Ok(resolved)
    }
}

struct WasiHostFn {
    state: Rc<RefCell<WasiState>>,
    name: &'static str,
}

impl HostFunction for WasiHostFn {
    #[cfg(feature = "libgc")]
    fn visit_edges(&self, _visitor: &StoreVisitor) {}

    fn user_data(&self) -> *mut c_void {
        std::ptr::null_mut()
    }

    fn call(&self, store: &mut Store, args: &[WasmValue]) -> Result<HostOutcome, Trap> {
        dispatch_wasi(&self.state, self.name, store, args)
    }
}

pub fn bind_wasi_import(
    store: &mut Store,
    state: &Rc<RefCell<WasiState>>,
    name: &str,
    ty: FuncType,
) -> Option<ExternValue> {
    let static_name: &'static str = match name {
        "args_get" => "args_get",
        "args_sizes_get" => "args_sizes_get",
        "environ_get" => "environ_get",
        "environ_sizes_get" => "environ_sizes_get",
        "clock_res_get" => "clock_res_get",
        "clock_time_get" => "clock_time_get",
        "random_get" => "random_get",
        "fd_prestat_get" => "fd_prestat_get",
        "fd_prestat_dir_name" => "fd_prestat_dir_name",
        "fd_fdstat_get" => "fd_fdstat_get",
        "fd_fdstat_set_flags" => "fd_fdstat_set_flags",
        "fd_fdstat_set_rights" => "fd_fdstat_set_rights",
        "fd_filestat_get" => "fd_filestat_get",
        "fd_filestat_set_size" => "fd_filestat_set_size",
        "fd_filestat_set_times" => "fd_filestat_set_times",
        "fd_read" => "fd_read",
        "fd_pread" => "fd_pread",
        "fd_write" => "fd_write",
        "fd_pwrite" => "fd_pwrite",
        "fd_seek" => "fd_seek",
        "fd_tell" => "fd_tell",
        "fd_sync" => "fd_sync",
        "fd_datasync" => "fd_datasync",
        "fd_close" => "fd_close",
        "fd_renumber" => "fd_renumber",
        "fd_readdir" => "fd_readdir",
        "fd_advise" => "fd_advise",
        "fd_allocate" => "fd_allocate",
        "path_open" => "path_open",
        "path_filestat_get" => "path_filestat_get",
        "path_filestat_set_times" => "path_filestat_set_times",
        "path_create_directory" => "path_create_directory",
        "path_remove_directory" => "path_remove_directory",
        "path_unlink_file" => "path_unlink_file",
        "path_rename" => "path_rename",
        "path_readlink" => "path_readlink",
        "path_symlink" => "path_symlink",
        "path_link" => "path_link",
        "poll_oneoff" => "poll_oneoff",
        "proc_exit" => "proc_exit",
        "proc_raise" => "proc_raise",
        "sched_yield" => "sched_yield",
        "sock_accept" => "sock_accept",
        "sock_recv" => "sock_recv",
        "sock_send" => "sock_send",
        "sock_shutdown" => "sock_shutdown",
        _ => return None,
    };

    let cb = Rc::new(WasiHostFn {
        state: state.clone(),
        name: static_name,
    });
    let addr = store.allocate_host_function(ty, cb);
    Some(ExternValue::Function(addr))
}

fn arg_u32(args: &[WasmValue], idx: usize) -> u32 {
    match args.get(idx) {
        Some(WasmValue::I32(v)) => *v as u32,
        Some(WasmValue::I64(v)) => *v as u32,
        _ => 0,
    }
}

fn arg_i32(args: &[WasmValue], idx: usize) -> i32 {
    match args.get(idx) {
        Some(WasmValue::I32(v)) => *v,
        Some(WasmValue::I64(v)) => *v as i32,
        _ => 0,
    }
}

fn arg_u64(args: &[WasmValue], idx: usize) -> u64 {
    match args.get(idx) {
        Some(WasmValue::I64(v)) => *v as u64,
        Some(WasmValue::I32(v)) => *v as u32 as u64,
        _ => 0,
    }
}

fn arg_i64(args: &[WasmValue], idx: usize) -> i64 {
    match args.get(idx) {
        Some(WasmValue::I64(v)) => *v,
        Some(WasmValue::I32(v)) => *v as i64,
        _ => 0,
    }
}

fn ret_errno(code: i32) -> Result<HostOutcome, Trap> {
    Ok(HostOutcome::Return(MarkedValues::without_references(&[
        WasmValue::I32(code),
    ])))
}

fn dispatch_wasi(
    state_rc: &Rc<RefCell<WasiState>>,
    name: &str,
    store: &mut Store,
    args: &[WasmValue],
) -> Result<HostOutcome, Trap> {
    if name == "proc_exit" {
        let code = arg_i32(args, 0);
        state_rc.borrow().exit_code.set(Some(code));
        return Err(Trap::Host(format!("{WASI_EXIT_TRAP_PREFIX}{code}")));
    }
    if name == "sched_yield" {
        std::thread::yield_now();
        return ret_errno(ERRNO_SUCCESS);
    }

    let mem = match get_mem(&state_rc.borrow().memory) {
        Ok(m) => m,
        Err(e) => return ret_errno(e),
    };

    let errno = match name {
        "args_sizes_get" => {
            let st = state_rc.borrow();
            let count = st.args.len() as u32;
            let buf_size: u32 = st.args.iter().map(|a| a.len() as u32 + 1).sum();
            let _ = write_u32(store, mem, arg_u32(args, 0), count);
            let _ = write_u32(store, mem, arg_u32(args, 1), buf_size);
            ERRNO_SUCCESS
        }
        "args_get" => {
            let argv_ptr = arg_u32(args, 0);
            let mut buf_ptr = arg_u32(args, 1);
            let st = state_rc.borrow();
            for (i, a) in st.args.iter().enumerate() {
                if write_u32(store, mem, argv_ptr + (i as u32) * 4, buf_ptr).is_err() {
                    return ret_errno(ERRNO_FAULT);
                }
                let mut bytes = a.as_bytes().to_vec();
                bytes.push(0);
                if write_bytes(store, mem, buf_ptr, &bytes).is_err() {
                    return ret_errno(ERRNO_FAULT);
                }
                buf_ptr += bytes.len() as u32;
            }
            ERRNO_SUCCESS
        }
        "environ_sizes_get" => {
            let st = state_rc.borrow();
            let count = st.env_kv.len() as u32;
            let buf_size: u32 = st.env_kv.iter().map(|e| e.len() as u32 + 1).sum();
            let _ = write_u32(store, mem, arg_u32(args, 0), count);
            let _ = write_u32(store, mem, arg_u32(args, 1), buf_size);
            ERRNO_SUCCESS
        }
        "environ_get" => {
            let env_ptr = arg_u32(args, 0);
            let mut buf_ptr = arg_u32(args, 1);
            let st = state_rc.borrow();
            for (i, e) in st.env_kv.iter().enumerate() {
                if write_u32(store, mem, env_ptr + (i as u32) * 4, buf_ptr).is_err() {
                    return ret_errno(ERRNO_FAULT);
                }
                let mut bytes = e.as_bytes().to_vec();
                bytes.push(0);
                if write_bytes(store, mem, buf_ptr, &bytes).is_err() {
                    return ret_errno(ERRNO_FAULT);
                }
                buf_ptr += bytes.len() as u32;
            }
            ERRNO_SUCCESS
        }
        "clock_res_get" => {
            let _id = arg_u32(args, 0);
            let out_ptr = arg_u32(args, 1);
            write_u64(store, mem, out_ptr, 1_000).err().unwrap_or(ERRNO_SUCCESS)
        }
        "clock_time_get" => {
            let id = arg_u32(args, 0);
            let _prec = arg_u64(args, 1);
            let out_ptr = arg_u32(args, 2);
            let ns = match id {
                0 => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0),
                _ => state_rc.borrow().start_instant.elapsed().as_nanos() as u64,
            };
            write_u64(store, mem, out_ptr, ns).err().unwrap_or(ERRNO_SUCCESS)
        }
        "random_get" => {
            let ptr = arg_u32(args, 0);
            let len = arg_u32(args, 1);
            let mut buf = vec![0u8; len as usize];
            rand::rng().fill_bytes(&mut buf);
            write_bytes(store, mem, ptr, &buf).err().unwrap_or(ERRNO_SUCCESS)
        }
        "fd_prestat_get" => {
            let fd = arg_u32(args, 0);
            let out_ptr = arg_u32(args, 1);
            let st = state_rc.borrow();
            match st.fds.get(&fd) {
                Some(FdEntry::PreopenDir { guest_name, .. }) => {
                    let _ = write_u8(store, mem, out_ptr, 0); // PREOPENTYPE_DIR
                    let _ = write_u32(store, mem, out_ptr + 4, guest_name.len() as u32);
                    ERRNO_SUCCESS
                }
                _ => ERRNO_BADF,
            }
        }
        "fd_prestat_dir_name" => {
            let fd = arg_u32(args, 0);
            let path_ptr = arg_u32(args, 1);
            let path_len = arg_u32(args, 2) as usize;
            let st = state_rc.borrow();
            match st.fds.get(&fd) {
                Some(FdEntry::PreopenDir { guest_name, .. }) => {
                    let bytes = guest_name.as_bytes();
                    let n = bytes.len().min(path_len);
                    write_bytes(store, mem, path_ptr, &bytes[..n])
                        .err()
                        .unwrap_or(ERRNO_SUCCESS)
                }
                _ => ERRNO_BADF,
            }
        }
        "fd_fdstat_get" => {
            let fd = arg_u32(args, 0);
            let out_ptr = arg_u32(args, 1);
            let st = state_rc.borrow();
            let (filetype, fdflags) = match st.fds.get(&fd) {
                Some(FdEntry::Stdin | FdEntry::Stdout | FdEntry::Stderr) => {
                    (FILETYPE_CHARACTER_DEVICE, 0u16)
                }
                Some(FdEntry::PreopenDir { .. } | FdEntry::OpenDir { .. }) => {
                    (FILETYPE_DIRECTORY, 0u16)
                }
                Some(FdEntry::OpenFile { fdflags, .. }) => (FILETYPE_REGULAR_FILE, *fdflags),
                None => return ret_errno(ERRNO_BADF),
            };
            let mut buf = [0u8; 24];
            buf[0] = filetype;
            buf[2..4].copy_from_slice(&fdflags.to_le_bytes());
            // Grant all base & inheriting rights for simplicity
            buf[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
            buf[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
            write_bytes(store, mem, out_ptr, &buf).err().unwrap_or(ERRNO_SUCCESS)
        }
        "fd_fdstat_set_flags" | "fd_fdstat_set_rights" | "fd_advise" | "fd_allocate" => {
            ERRNO_SUCCESS
        }
        "fd_filestat_get" => {
            let fd = arg_u32(args, 0);
            let out_ptr = arg_u32(args, 1);
            let st = state_rc.borrow();
            let meta_opt = match st.fds.get(&fd) {
                Some(FdEntry::Stdin | FdEntry::Stdout | FdEntry::Stderr) => {
                    let mut buf = [0u8; 64];
                    buf[16] = FILETYPE_CHARACTER_DEVICE;
                    return ret_errno(
                        write_bytes(store, mem, out_ptr, &buf)
                            .err()
                            .unwrap_or(ERRNO_SUCCESS),
                    );
                }
                Some(FdEntry::PreopenDir { host_path, .. } | FdEntry::OpenDir { host_path }) => {
                    std::fs::metadata(host_path)
                }
                Some(FdEntry::OpenFile { file, .. }) => file.metadata(),
                None => return ret_errno(ERRNO_BADF),
            };
            match meta_opt {
                Ok(meta) => {
                    let buf = encode_filestat(&meta);
                    write_bytes(store, mem, out_ptr, &buf).err().unwrap_or(ERRNO_SUCCESS)
                }
                Err(e) => map_io_err(&e),
            }
        }
        "fd_filestat_set_size" => {
            let fd = arg_u32(args, 0);
            let size = arg_u64(args, 1);
            let mut st = state_rc.borrow_mut();
            match st.fds.get_mut(&fd) {
                Some(FdEntry::OpenFile { file, .. }) => {
                    file.set_len(size).err().map(|e| map_io_err(&e)).unwrap_or(ERRNO_SUCCESS)
                }
                Some(_) => ERRNO_ISDIR,
                None => ERRNO_BADF,
            }
        }
        "fd_filestat_set_times" | "path_filestat_set_times" => ERRNO_SUCCESS,
        "fd_read" => {
            let fd = arg_u32(args, 0);
            let iovs_ptr = arg_u32(args, 1);
            let iovs_len = arg_u32(args, 2);
            let nread_ptr = arg_u32(args, 3);
            let mut total = 0usize;
            for i in 0..iovs_len {
                let buf_ptr = match read_u32(store, mem, iovs_ptr + i * 8) {
                    Ok(v) => v,
                    Err(e) => return ret_errno(e),
                };
                let buf_len = match read_u32(store, mem, iovs_ptr + i * 8 + 4) {
                    Ok(v) => v as usize,
                    Err(e) => return ret_errno(e),
                };
                if buf_len == 0 {
                    continue;
                }
                let mut tmp = vec![0u8; buf_len];
                let n = {
                    let mut st = state_rc.borrow_mut();
                    match st.fds.get_mut(&fd) {
                        Some(FdEntry::Stdin) => match std::io::stdin().read(&mut tmp) {
                            Ok(n) => n,
                            Err(e) => return ret_errno(map_io_err(&e)),
                        },
                        Some(FdEntry::OpenFile { file, .. }) => match file.read(&mut tmp) {
                            Ok(n) => n,
                            Err(e) => return ret_errno(map_io_err(&e)),
                        },
                        Some(_) => return ret_errno(ERRNO_ISDIR),
                        None => return ret_errno(ERRNO_BADF),
                    }
                };
                if write_bytes(store, mem, buf_ptr, &tmp[..n]).is_err() {
                    return ret_errno(ERRNO_FAULT);
                }
                total += n;
                if n < buf_len {
                    break;
                }
            }
            write_u32(store, mem, nread_ptr, total as u32)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_pread" => {
            let fd = arg_u32(args, 0);
            let iovs_ptr = arg_u32(args, 1);
            let iovs_len = arg_u32(args, 2);
            let mut offset = arg_u64(args, 3);
            let nread_ptr = arg_u32(args, 4);
            let mut total = 0usize;
            for i in 0..iovs_len {
                let buf_ptr = read_u32(store, mem, iovs_ptr + i * 8).unwrap_or(0);
                let buf_len = read_u32(store, mem, iovs_ptr + i * 8 + 4).unwrap_or(0) as usize;
                let mut tmp = vec![0u8; buf_len];
                let n = {
                    let mut st = state_rc.borrow_mut();
                    match st.fds.get_mut(&fd) {
                        Some(FdEntry::OpenFile { file, .. }) => {
                            let cur = file.stream_position().unwrap_or(0);
                            let _ = file.seek(SeekFrom::Start(offset));
                            let res = file.read(&mut tmp);
                            let _ = file.seek(SeekFrom::Start(cur));
                            match res {
                                Ok(n) => n,
                                Err(e) => return ret_errno(map_io_err(&e)),
                            }
                        }
                        _ => return ret_errno(ERRNO_BADF),
                    }
                };
                let _ = write_bytes(store, mem, buf_ptr, &tmp[..n]);
                total += n;
                offset += n as u64;
                if n < buf_len {
                    break;
                }
            }
            write_u32(store, mem, nread_ptr, total as u32)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_write" => {
            let fd = arg_u32(args, 0);
            let iovs_ptr = arg_u32(args, 1);
            let iovs_len = arg_u32(args, 2);
            let nwritten_ptr = arg_u32(args, 3);
            let mut total = 0usize;
            for i in 0..iovs_len {
                let buf_ptr = match read_u32(store, mem, iovs_ptr + i * 8) {
                    Ok(v) => v,
                    Err(e) => return ret_errno(e),
                };
                let buf_len = match read_u32(store, mem, iovs_ptr + i * 8 + 4) {
                    Ok(v) => v,
                    Err(e) => return ret_errno(e),
                };
                if buf_len == 0 {
                    continue;
                }
                let data = match read_bytes(store, mem, buf_ptr, buf_len) {
                    Ok(d) => d,
                    Err(e) => return ret_errno(e),
                };
                let n = {
                    let mut st = state_rc.borrow_mut();
                    match st.fds.get_mut(&fd) {
                        Some(FdEntry::Stdout) => {
                            let mut out = std::io::stdout().lock();
                            let n = out.write(&data).map_err(|e| map_io_err(&e));
                            let _ = out.flush();
                            match n {
                                Ok(n) => n,
                                Err(e) => return ret_errno(e),
                            }
                        }
                        Some(FdEntry::Stderr) => {
                            let mut err = std::io::stderr().lock();
                            let n = err.write(&data).map_err(|e| map_io_err(&e));
                            let _ = err.flush();
                            match n {
                                Ok(n) => n,
                                Err(e) => return ret_errno(e),
                            }
                        }
                        Some(FdEntry::OpenFile { file, .. }) => match file.write(&data) {
                            Ok(n) => n,
                            Err(e) => return ret_errno(map_io_err(&e)),
                        },
                        Some(_) => return ret_errno(ERRNO_ISDIR),
                        None => return ret_errno(ERRNO_BADF),
                    }
                };
                total += n;
            }
            write_u32(store, mem, nwritten_ptr, total as u32)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_pwrite" => {
            let fd = arg_u32(args, 0);
            let iovs_ptr = arg_u32(args, 1);
            let iovs_len = arg_u32(args, 2);
            let mut offset = arg_u64(args, 3);
            let nwritten_ptr = arg_u32(args, 4);
            let mut total = 0usize;
            for i in 0..iovs_len {
                let buf_ptr = read_u32(store, mem, iovs_ptr + i * 8).unwrap_or(0);
                let buf_len = read_u32(store, mem, iovs_ptr + i * 8 + 4).unwrap_or(0);
                let data = match read_bytes(store, mem, buf_ptr, buf_len) {
                    Ok(d) => d,
                    Err(e) => return ret_errno(e),
                };
                let n = {
                    let mut st = state_rc.borrow_mut();
                    match st.fds.get_mut(&fd) {
                        Some(FdEntry::OpenFile { file, .. }) => {
                            let cur = file.stream_position().unwrap_or(0);
                            let _ = file.seek(SeekFrom::Start(offset));
                            let res = file.write(&data);
                            let _ = file.seek(SeekFrom::Start(cur));
                            match res {
                                Ok(n) => n,
                                Err(e) => return ret_errno(map_io_err(&e)),
                            }
                        }
                        _ => return ret_errno(ERRNO_BADF),
                    }
                };
                total += n;
                offset += n as u64;
            }
            write_u32(store, mem, nwritten_ptr, total as u32)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_seek" => {
            let fd = arg_u32(args, 0);
            let offset = arg_i64(args, 1);
            let whence = arg_u32(args, 2);
            let newoff_ptr = arg_u32(args, 3);
            let pos_kind = match whence {
                0 => SeekFrom::Start(offset as u64),
                1 => SeekFrom::Current(offset),
                2 => SeekFrom::End(offset),
                _ => return ret_errno(ERRNO_INVAL),
            };
            let pos = {
                let mut st = state_rc.borrow_mut();
                match st.fds.get_mut(&fd) {
                    Some(FdEntry::OpenFile { file, .. }) => match file.seek(pos_kind) {
                        Ok(p) => p,
                        Err(e) => return ret_errno(map_io_err(&e)),
                    },
                    _ => return ret_errno(ERRNO_BADF),
                }
            };
            write_u64(store, mem, newoff_ptr, pos)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_tell" => {
            let fd = arg_u32(args, 0);
            let out_ptr = arg_u32(args, 1);
            let pos = {
                let mut st = state_rc.borrow_mut();
                match st.fds.get_mut(&fd) {
                    Some(FdEntry::OpenFile { file, .. }) => file.stream_position().unwrap_or(0),
                    _ => return ret_errno(ERRNO_BADF),
                }
            };
            write_u64(store, mem, out_ptr, pos)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "fd_sync" | "fd_datasync" => {
            let fd = arg_u32(args, 0);
            let st = state_rc.borrow();
            match st.fds.get(&fd) {
                Some(FdEntry::OpenFile { file, .. }) => {
                    let _ = file.sync_all();
                    ERRNO_SUCCESS
                }
                Some(_) => ERRNO_SUCCESS,
                None => ERRNO_BADF,
            }
        }
        "fd_close" => {
            let fd = arg_u32(args, 0);
            if state_rc.borrow_mut().fds.remove(&fd).is_some() {
                ERRNO_SUCCESS
            } else {
                ERRNO_BADF
            }
        }
        "fd_renumber" => {
            let from = arg_u32(args, 0);
            let to = arg_u32(args, 1);
            let mut st = state_rc.borrow_mut();
            if let Some(entry) = st.fds.remove(&from) {
                st.fds.insert(to, entry);
                ERRNO_SUCCESS
            } else {
                ERRNO_BADF
            }
        }
        "fd_readdir" => {
            let fd = arg_u32(args, 0);
            let buf_ptr = arg_u32(args, 1);
            let buf_len = arg_u32(args, 2) as usize;
            let cookie = arg_u64(args, 3) as usize;
            let bufused_ptr = arg_u32(args, 4);
            let dir_path = {
                let st = state_rc.borrow();
                match st.fds.get(&fd) {
                    Some(FdEntry::PreopenDir { host_path, .. } | FdEntry::OpenDir { host_path }) => {
                        host_path.clone()
                    }
                    Some(_) => return ret_errno(ERRNO_NOTDIR),
                    None => return ret_errno(ERRNO_BADF),
                }
            };
            let entries: Vec<_> = match std::fs::read_dir(&dir_path) {
                Ok(rd) => rd.flatten().collect(),
                Err(e) => return ret_errno(map_io_err(&e)),
            };
            let mut out = Vec::new();
            for (idx, ent) in entries.into_iter().enumerate().skip(cookie) {
                let name = ent.file_name().to_string_lossy().into_owned();
                let name_bytes = name.as_bytes();
                let ftype = match ent.file_type() {
                    Ok(t) if t.is_dir() => FILETYPE_DIRECTORY,
                    Ok(t) if t.is_file() => FILETYPE_REGULAR_FILE,
                    _ => FILETYPE_UNKNOWN,
                };
                let mut header = [0u8; 24];
                header[0..8].copy_from_slice(&((idx + 1) as u64).to_le_bytes()); // d_next
                header[8..16].copy_from_slice(&((idx + 1) as u64).to_le_bytes()); // d_ino
                header[16..20].copy_from_slice(&(name_bytes.len() as u32).to_le_bytes());
                header[20] = ftype;
                out.extend_from_slice(&header);
                out.extend_from_slice(name_bytes);
                if out.len() >= buf_len {
                    break;
                }
            }
            let used = out.len().min(buf_len);
            let _ = write_bytes(store, mem, buf_ptr, &out[..used]);
            write_u32(store, mem, bufused_ptr, used as u32)
                .err()
                .unwrap_or(ERRNO_SUCCESS)
        }
        "path_open" => {
            let dirfd = arg_u32(args, 0);
            let _dirflags = arg_u32(args, 1);
            let path_ptr = arg_u32(args, 2);
            let path_len = arg_u32(args, 3);
            let oflags = arg_u32(args, 4) as u16;
            let fs_rights_base = arg_u64(args, 5);
            let fdflags = arg_u32(args, 7) as u16;
            let opened_fd_ptr = arg_u32(args, 8);

            let rel = match read_str(store, mem, path_ptr, path_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let host_path = match state_rc.borrow().resolve_dir_path(dirfd, &rel) {
                Ok(p) => p,
                Err(e) => return ret_errno(e),
            };

            let wants_dir = (oflags & 0x2) != 0;
            if wants_dir || host_path.is_dir() {
                if !host_path.is_dir() {
                    return ret_errno(ERRNO_NOTDIR);
                }
                let new_fd = state_rc.borrow_mut().alloc_fd(FdEntry::OpenDir { host_path });
                return ret_errno(
                    write_u32(store, mem, opened_fd_ptr, new_fd)
                        .err()
                        .unwrap_or(ERRNO_SUCCESS),
                );
            }

            let mut opts = OpenOptions::new();
            let read_right = (fs_rights_base & (1 << 1)) != 0;
            let write_right = (fs_rights_base & (1 << 6)) != 0;
            opts.read(read_right || !write_right);
            opts.write(write_right);
            opts.create((oflags & 0x1) != 0);
            opts.create_new((oflags & 0x4) != 0);
            opts.truncate((oflags & 0x8) != 0);
            opts.append((fdflags & 0x1) != 0);

            match opts.open(&host_path) {
                Ok(file) => {
                    let new_fd = state_rc.borrow_mut().alloc_fd(FdEntry::OpenFile {
                        file,
                        host_path,
                        fdflags,
                    });
                    write_u32(store, mem, opened_fd_ptr, new_fd)
                        .err()
                        .unwrap_or(ERRNO_SUCCESS)
                }
                Err(e) => map_io_err(&e),
            }
        }
        "path_filestat_get" => {
            let dirfd = arg_u32(args, 0);
            let _flags = arg_u32(args, 1);
            let path_ptr = arg_u32(args, 2);
            let path_len = arg_u32(args, 3);
            let out_ptr = arg_u32(args, 4);
            let rel = match read_str(store, mem, path_ptr, path_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let host_path = match state_rc.borrow().resolve_dir_path(dirfd, &rel) {
                Ok(p) => p,
                Err(e) => return ret_errno(e),
            };
            match std::fs::metadata(&host_path) {
                Ok(meta) => {
                    let buf = encode_filestat(&meta);
                    write_bytes(store, mem, out_ptr, &buf).err().unwrap_or(ERRNO_SUCCESS)
                }
                Err(e) => map_io_err(&e),
            }
        }
        "path_create_directory" => {
            let dirfd = arg_u32(args, 0);
            let path_ptr = arg_u32(args, 1);
            let path_len = arg_u32(args, 2);
            let rel = match read_str(store, mem, path_ptr, path_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let host_path = match state_rc.borrow().resolve_dir_path(dirfd, &rel) {
                Ok(p) => p,
                Err(e) => return ret_errno(e),
            };
            std::fs::create_dir(&host_path)
                .err()
                .map(|e| map_io_err(&e))
                .unwrap_or(ERRNO_SUCCESS)
        }
        "path_remove_directory" => {
            let dirfd = arg_u32(args, 0);
            let path_ptr = arg_u32(args, 1);
            let path_len = arg_u32(args, 2);
            let rel = match read_str(store, mem, path_ptr, path_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let host_path = match state_rc.borrow().resolve_dir_path(dirfd, &rel) {
                Ok(p) => p,
                Err(e) => return ret_errno(e),
            };
            std::fs::remove_dir(&host_path)
                .err()
                .map(|e| map_io_err(&e))
                .unwrap_or(ERRNO_SUCCESS)
        }
        "path_unlink_file" => {
            let dirfd = arg_u32(args, 0);
            let path_ptr = arg_u32(args, 1);
            let path_len = arg_u32(args, 2);
            let rel = match read_str(store, mem, path_ptr, path_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let host_path = match state_rc.borrow().resolve_dir_path(dirfd, &rel) {
                Ok(p) => p,
                Err(e) => return ret_errno(e),
            };
            std::fs::remove_file(&host_path)
                .err()
                .map(|e| map_io_err(&e))
                .unwrap_or(ERRNO_SUCCESS)
        }
        "path_rename" => {
            let old_fd = arg_u32(args, 0);
            let old_ptr = arg_u32(args, 1);
            let old_len = arg_u32(args, 2);
            let new_fd = arg_u32(args, 3);
            let new_ptr = arg_u32(args, 4);
            let new_len = arg_u32(args, 5);
            let old_rel = match read_str(store, mem, old_ptr, old_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let new_rel = match read_str(store, mem, new_ptr, new_len) {
                Ok(s) => s,
                Err(e) => return ret_errno(e),
            };
            let (old_p, new_p) = {
                let st = state_rc.borrow();
                let o = match st.resolve_dir_path(old_fd, &old_rel) {
                    Ok(p) => p,
                    Err(e) => return ret_errno(e),
                };
                let n = match st.resolve_dir_path(new_fd, &new_rel) {
                    Ok(p) => p,
                    Err(e) => return ret_errno(e),
                };
                (o, n)
            };
            std::fs::rename(&old_p, &new_p)
                .err()
                .map(|e| map_io_err(&e))
                .unwrap_or(ERRNO_SUCCESS)
        }
        "poll_oneoff" => {
            let nsubs = arg_u32(args, 2);
            let nevents_ptr = arg_u32(args, 3);
            let _ = write_u32(store, mem, nevents_ptr, nsubs.min(1));
            ERRNO_SUCCESS
        }
        "path_readlink" | "path_symlink" | "path_link" | "proc_raise" | "sock_accept"
        | "sock_recv" | "sock_send" | "sock_shutdown" => ERRNO_NOSYS,
        _ => ERRNO_NOSYS,
    };

    ret_errno(errno)
}

fn encode_filestat(meta: &std::fs::Metadata) -> [u8; 64] {
    let mut buf = [0u8; 64];
    let ftype = if meta.is_dir() {
        FILETYPE_DIRECTORY
    } else if meta.is_file() {
        FILETYPE_REGULAR_FILE
    } else {
        FILETYPE_UNKNOWN
    };
    buf[16] = ftype;
    buf[24..32].copy_from_slice(&1u64.to_le_bytes()); // nlink
    buf[32..40].copy_from_slice(&meta.len().to_le_bytes()); // size
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    buf[48..56].copy_from_slice(&mtime.to_le_bytes());
    buf
}
