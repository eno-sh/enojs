use crate::ssh_api::spawn_api_promise;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, oneshot};

#[cfg(unix)]
use tokio::net::{UnixDatagram, UnixListener, UnixStream};

#[cfg(windows)]
use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

trait AsyncSocket: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncSocket for T {}

#[cfg(windows)]
fn normalize_windows_pipe_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with(r"\\.\pipe\") || trimmed.starts_with("//./pipe/") {
        return trimmed.replace('/', r"\");
    }
    let sanitized: String = trimmed
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\eno-uds-{sanitized}")
}

fn wrap_stream_socket(
    vm: &JsVm,
    stream: Box<dyn AsyncSocket>,
    path_label: Option<&str>,
    peer_cred: Option<(Option<u32>, u32, u32)>,
) -> Result<JsValue, JsValue> {
    let sock = vm.create_object();
    if let Some(p) = path_label {
        vm.set_str(sock, "path", p)?;
        vm.set_str(sock, "remoteAddress", p)?;
    }
    if let Some((pid, uid, gid)) = peer_cred {
        let cred = vm.create_object();
        vm.set(
            cred,
            "pid",
            pid.map_or_else(|| vm.null(), |v| vm.number(f64::from(v))),
        )?;
        vm.set(cred, "uid", vm.number(f64::from(uid)))?;
        vm.set(cred, "gid", vm.number(f64::from(gid)))?;
        vm.set(sock, "peerCred", cred)?;
    } else {
        vm.set(sock, "peerCred", vm.null())?;
    }

    let io_arc: Arc<Mutex<Option<Box<dyn AsyncSocket>>>> = Arc::new(Mutex::new(Some(stream)));

    let io_read = io_arc.clone();
    vm.set_method(sock, "read", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let max_bytes = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.clamp(1.0, 16_777_216.0) as usize)
            .unwrap_or(65_536);
        let io = io_read.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let chunk = if let Some(s) = guard.as_mut() {
                let mut buf = vec![0u8; max_bytes];
                let n = s
                    .read(&mut buf)
                    .await
                    .map_err(|e| format!("UDS read failed: {e}"))?;
                if n == 0 {
                    None
                } else {
                    buf.truncate(n);
                    Some(buf)
                }
            } else {
                None
            };
            Ok(move |vm: &JsVm| match chunk {
                Some(b) => vm.create_uint8_array(&b),
                None => Ok(vm.null()),
            })
        })
    })?;

    let io_text = io_arc.clone();
    vm.set_method(sock, "readText", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let max_bytes = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.clamp(1.0, 16_777_216.0) as usize)
            .unwrap_or(65_536);
        let io = io_text.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let text_opt = if let Some(s) = guard.as_mut() {
                let mut buf = vec![0u8; max_bytes];
                let n = s
                    .read(&mut buf)
                    .await
                    .map_err(|e| format!("UDS readText failed: {e}"))?;
                if n == 0 {
                    None
                } else {
                    buf.truncate(n);
                    Some(String::from_utf8_lossy(&buf).into_owned())
                }
            } else {
                None
            };
            Ok(move |vm: &JsVm| {
                Ok(text_opt
                    .as_deref()
                    .map_or_else(|| vm.null(), |s| vm.string(s)))
            })
        })
    })?;

    let io_exact = io_arc.clone();
    vm.set_method(sock, "readExact", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let len = args
            .first()
            .and_then(|v| v.as_f64())
            .map(|n| n.max(0.0) as usize)
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "readExact requires byte length", None))?;
        let io = io_exact.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "UDS socket is closed".to_string())?;
            let mut buf = vec![0u8; len];
            s.read_exact(&mut buf)
                .await
                .map_err(|e| format!("UDS readExact failed: {e}"))?;
            Ok(move |vm: &JsVm| vm.create_uint8_array(&buf))
        })
    })?;

    let io_write = io_arc.clone();
    vm.set_method(sock, "write", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(val)
            .unwrap_or_else(|| vm.to_utf8(val).unwrap_or_default().into_bytes());
        let io = io_write.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "UDS socket is closed".to_string())?;
            s.write_all(&bytes)
                .await
                .map_err(|e| format!("UDS write failed: {e}"))?;
            let _ = s.flush().await;
            let n = bytes.len();
            Ok(move |vm: &JsVm| Ok(vm.number(n as f64)))
        })
    })?;

    let io_wall = io_arc.clone();
    vm.set_method(sock, "writeAll", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(val)
            .unwrap_or_else(|| vm.to_utf8(val).unwrap_or_default().into_bytes());
        let io = io_wall.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            let s = guard
                .as_mut()
                .ok_or_else(|| "UDS socket is closed".to_string())?;
            s.write_all(&bytes)
                .await
                .map_err(|e| format!("UDS writeAll failed: {e}"))?;
            let _ = s.flush().await;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let io_flush = io_arc.clone();
    vm.set_method(sock, "flush", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let io = io_flush.clone();
        spawn_api_promise(vm, &host, async move {
            let mut guard = io.lock().await;
            if let Some(s) = guard.as_mut() {
                s.flush()
                    .await
                    .map_err(|e| format!("UDS flush failed: {e}"))?;
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    for m_name in ["close", "end", "shutdown"] {
        let io_close = io_arc.clone();
        vm.set_method(sock, m_name, 0, move |vm, _, _| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let io = io_close.clone();
            spawn_api_promise(vm, &host, async move {
                if let Some(mut s) = io.lock().await.take() {
                    let _ = s.shutdown().await;
                }
                Ok(|vm: &JsVm| Ok(vm.undefined()))
            })
        })?;
    }

    Ok(sock)
}

#[cfg(unix)]
fn extract_peer_cred(stream: &UnixStream) -> Option<(Option<u32>, u32, u32)> {
    stream
        .peer_cred()
        .ok()
        .map(|c| (c.pid().map(|p| p as u32), c.uid(), c.gid()))
}

#[cfg(unix)]
fn wrap_datagram_socket(vm: &JsVm, sock: UnixDatagram) -> Result<JsValue, JsValue> {
    let dg = vm.create_object();
    let dg_arc = Arc::new(sock);

    let d_la = dg_arc.clone();
    vm.set_method(dg, "localAddress", 0, move |vm, _, _| {
        let addr = d_la
            .local_addr()
            .ok()
            .and_then(|a| a.as_pathname().map(|p| p.to_string_lossy().into_owned()));
        Ok(addr.as_deref().map_or_else(|| vm.null(), |s| vm.string(s)))
    })?;

    let d_pa = dg_arc.clone();
    vm.set_method(dg, "peerAddress", 0, move |vm, _, _| {
        let addr = d_pa
            .peer_addr()
            .ok()
            .and_then(|a| a.as_pathname().map(|p| p.to_string_lossy().into_owned()));
        Ok(addr.as_deref().map_or_else(|| vm.null(), |s| vm.string(s)))
    })?;

    let d_conn = dg_arc.clone();
    vm.set_method(dg, "connect", 1, move |vm, _, args| {
        let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        d_conn
            .connect(&path)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS datagram connect failed: {e}"), None))?;
        Ok(vm.undefined())
    })?;

    let d_send = dg_arc.clone();
    vm.set_method(dg, "send", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = vm
            .extract_bytes(val)
            .unwrap_or_else(|| vm.to_utf8(val).unwrap_or_default().into_bytes());
        let target_path = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let d = d_send.clone();
        spawn_api_promise(vm, &host, async move {
            let n = match target_path {
                Some(ref p) => d
                    .send_to(&bytes, p)
                    .await
                    .map_err(|e| format!("UDS datagram sendTo failed: {e}"))?,
                None => d
                    .send(&bytes)
                    .await
                    .map_err(|e| format!("UDS datagram send failed: {e}"))?,
            };
            Ok(move |vm: &JsVm| Ok(vm.number(n as f64)))
        })
    })?;

    for m_name in ["recv", "recvFrom"] {
        let d_recv = dg_arc.clone();
        vm.set_method(dg, m_name, 0, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let max_bytes = args
                .first()
                .and_then(|v| v.as_f64())
                .map(|n| n.clamp(1.0, 16_777_216.0) as usize)
                .unwrap_or(65_536);
            let d = d_recv.clone();
            spawn_api_promise(vm, &host, async move {
                let mut buf = vec![0u8; max_bytes];
                let (n, addr) = d
                    .recv_from(&mut buf)
                    .await
                    .map_err(|e| format!("UDS datagram recv failed: {e}"))?;
                buf.truncate(n);
                let from_path = addr
                    .as_pathname()
                    .map(|p| p.to_string_lossy().into_owned());
                let text = String::from_utf8_lossy(&buf).into_owned();
                Ok(move |vm: &JsVm| {
                    let o = vm.create_object();
                    let arr = vm.create_uint8_array(&buf)?;
                    vm.set(o, "data", arr)?;
                    vm.set_str(o, "text", &text)?;
                    vm.set(
                        o,
                        "from",
                        from_path
                            .as_deref()
                            .map_or_else(|| vm.null(), |s| vm.string(s)),
                    )?;
                    Ok(o)
                })
            })
        })?;
    }

    vm.set_method(dg, "close", 0, |vm, _, _| Ok(vm.undefined()))?;
    Ok(dg)
}

fn build_uds_server(
    vm: &JsVm,
    default_path: Option<String>,
    default_unlink: bool,
    default_mode: Option<u32>,
    cb_val: JsValue,
) -> Result<JsValue, JsValue> {
    if !cb_val.is_function() {
        return vm.throw_type_error("UDS createServer requires a connection handler callback");
    }
    let cb_root = cb_val.root();
    let srv = vm.create_object();
    let path_cell: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let stop_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
    let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let cleanup_cell: Rc<RefCell<Option<PathBuf>>> = Rc::new(RefCell::new(None));

    let pc_listen = path_cell.clone();
    let sc_listen = stop_cell.clone();
    let hc_listen = handle_cell.clone();
    let cl_listen = cleanup_cell.clone();

    let start_listening = move |vm: &JsVm,
                                sock_path: String,
                                unlink_existing: bool,
                                mode: Option<u32>|
          -> Result<JsValue, JsValue> {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;

        #[cfg(unix)]
        let listener = {
            let pb = PathBuf::from(&sock_path);
            if let Some(parent) = pb.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            if unlink_existing && pb.exists() {
                let _ = std::fs::remove_file(&pb);
            }
            let l = UnixListener::bind(&pb).map_err(|e| {
                vm.create_error(
                    ErrorKind::Error,
                    &format!("UDS bind '{}' failed: {e}", pb.display()),
                    None,
                )
            })?;
            if let Some(m) = mode {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&pb, std::fs::Permissions::from_mode(m));
            }
            *cl_listen.borrow_mut() = Some(pb);
            l
        };

        #[cfg(windows)]
        let pipe_name = {
            let _ = (unlink_existing, mode);
            normalize_windows_pipe_name(&sock_path)
        };

        #[cfg(unix)]
        let display_path = sock_path;
        #[cfg(windows)]
        let display_path = pipe_name.clone();

        *pc_listen.borrow_mut() = Some(display_path.clone());
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        *sc_listen.borrow_mut() = Some(stop_tx);
        let h_id = host.alloc_handle(true);
        *hc_listen.borrow_mut() = Some(h_id);

        let vm_c = vm.clone();
        let cb_c = cb_root.clone();
        let host_c = host.clone();
        let hc_done = hc_listen.clone();
        let path_c = display_path.clone();

        host.spawn_local(Box::pin(async move {
            #[cfg(unix)]
            {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stop_rx => break,
                        res = listener.accept() => {
                            let Ok((stream, _)) = res else { break; };
                            let cred = extract_peer_cred(&stream);
                            if let Ok(sock_js) = wrap_stream_socket(&vm_c, Box::new(stream), Some(&path_c), cred) {
                                let _ = vm_c.call(cb_c.value(), vm_c.undefined(), &[sock_js]);
                                vm_c.drain_microtasks();
                            }
                        }
                    }
                }
            }
            #[cfg(windows)]
            {
                let mut server = match ServerOptions::new().first_pipe_instance(true).create(&pipe_name) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut stop_rx => break,
                        res = server.connect() => {
                            if res.is_err() {
                                break;
                            }
                            let connected = server;
                            server = match ServerOptions::new().create(&pipe_name) {
                                Ok(next) => next,
                                Err(_) => {
                                    if let Ok(sock_js) = wrap_stream_socket(&vm_c, Box::new(connected), Some(&path_c), None) {
                                        let _ = vm_c.call(cb_c.value(), vm_c.undefined(), &[sock_js]);
                                        vm_c.drain_microtasks();
                                    }
                                    break;
                                }
                            };
                            if let Ok(sock_js) = wrap_stream_socket(&vm_c, Box::new(connected), Some(&path_c), None) {
                                let _ = vm_c.call(cb_c.value(), vm_c.undefined(), &[sock_js]);
                                vm_c.drain_microtasks();
                            }
                        }
                    }
                }
            }

            if let Some(id) = hc_done.borrow_mut().take() {
                host_c.release_handle(id);
            }
        }));

        let out = vm.create_object();
        vm.set_str(out, "path", &display_path)?;
        Ok(out)
    };

    if let Some(p) = default_path {
        let info = start_listening(vm, p, default_unlink, default_mode)?;
        let bound_p = vm.to_utf8(vm.get(info, "path")?)?;
        vm.set_str(srv, "path", &bound_p)?;
    }

    let sl = start_listening;
    vm.set_method(srv, "listen", 1, move |vm, _, args| {
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let (sock_path, unlink_ex, mode) = if arg.is_string() {
            (vm.to_utf8(arg)?, true, None)
        } else if arg.is_object_like() {
            let p = vm.to_utf8(vm.get(arg, "path")?)?;
            let ul = vm
                .get(arg, "unlinkExisting")
                .ok()
                .filter(|v| !v.is_undefined())
                .map(|v| v.to_bool())
                .unwrap_or(true);
            let m = vm
                .get(arg, "mode")
                .ok()
                .and_then(|v| v.as_f64())
                .map(|n| n as u32);
            (p, ul, m)
        } else {
            return vm.throw_type_error("listen requires a socket path or { path, unlinkExisting?, mode? }");
        };
        sl(vm, sock_path, unlink_ex, mode)
    })?;

    let pc_addr = path_cell;
    vm.set_method(srv, "address", 0, move |vm, _, _| {
        let b = pc_addr.borrow();
        let Some(ref p) = *b else {
            return Ok(vm.null());
        };
        let o = vm.create_object();
        vm.set_str(o, "path", p)?;
        Ok(o)
    })?;

    let sc_close = stop_cell;
    let hc_close = handle_cell;
    let cl_close = cleanup_cell;
    vm.set_method(srv, "close", 0, move |vm, _, _| {
        if let Some(tx) = sc_close.borrow_mut().take() {
            let _ = tx.send(());
        }
        if let (Some(id), Some(host)) = (hc_close.borrow_mut().take(), runtime_host(vm)) {
            host.release_handle(id);
        }
        if let Some(pb) = cl_close.borrow_mut().take() {
            let _ = std::fs::remove_file(pb);
        }
        Ok(vm.undefined())
    })?;

    Ok(srv)
}

pub fn register_eno_uds(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    #[cfg(unix)]
    vm.set_str(obj, "platform", "unix")?;
    #[cfg(windows)]
    vm.set_str(obj, "platform", "windows")?;

    // createServer(handler) or createServer(pathOrOpts, handler)
    vm.set_method(obj, "createServer", 1, |vm, _, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        if first.is_function() {
            return build_uds_server(vm, None, true, None, first);
        }
        let cb = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if first.is_string() {
            let p = vm.to_utf8(first)?;
            return build_uds_server(vm, Some(p), true, None, cb);
        }
        if first.is_object_like() {
            let p = vm
                .get(first, "path")
                .ok()
                .filter(|v| !v.is_nullish())
                .map(|v| vm.to_utf8(v))
                .transpose()?;
            let ul = vm
                .get(first, "unlinkExisting")
                .ok()
                .filter(|v| !v.is_undefined())
                .map(|v| v.to_bool())
                .unwrap_or(true);
            let m = vm
                .get(first, "mode")
                .ok()
                .and_then(|v| v.as_f64())
                .map(|n| n as u32);
            return build_uds_server(vm, p, ul, m, cb);
        }
        vm.throw_type_error("createServer expects (handler) or (pathOrOpts, handler)")
    })?;

    // listen(pathOrOpts, handler)
    vm.set_method(obj, "listen", 2, |vm, _, args| {
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let cb = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let (p, ul, m) = if first.is_string() {
            (vm.to_utf8(first)?, true, None)
        } else if first.is_object_like() {
            let p = vm.to_utf8(vm.get(first, "path")?)?;
            let ul = vm
                .get(first, "unlinkExisting")
                .ok()
                .filter(|v| !v.is_undefined())
                .map(|v| v.to_bool())
                .unwrap_or(true);
            let m = vm
                .get(first, "mode")
                .ok()
                .and_then(|v| v.as_f64())
                .map(|n| n as u32);
            (p, ul, m)
        } else {
            return vm.throw_type_error("listen requires a socket path or options object");
        };
        build_uds_server(vm, Some(p), ul, m, cb)
    })?;

    // connect(pathOrOpts) -> Promise<UdsSocket>
    vm.set_method(obj, "connect", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let raw_path = if arg.is_string() {
            vm.to_utf8(arg)?
        } else if arg.is_object_like() {
            vm.to_utf8(vm.get(arg, "path")?)?
        } else {
            return vm.throw_type_error("connect requires a socket path or { path }");
        };

        spawn_api_promise(vm, &host, async move {
            #[cfg(unix)]
            {
                let stream = UnixStream::connect(&raw_path)
                    .await
                    .map_err(|e| format!("UDS connect '{}' failed: {e}", raw_path))?;
                let cred = extract_peer_cred(&stream);
                let boxed: Box<dyn AsyncSocket> = Box::new(stream);
                Ok(move |vm: &JsVm| wrap_stream_socket(vm, boxed, Some(&raw_path), cred))
            }
            #[cfg(windows)]
            {
                let pipe_name = normalize_windows_pipe_name(&raw_path);
                let client = ClientOptions::new()
                    .open(&pipe_name)
                    .map_err(|e| format!("Windows IPC connect '{}' failed: {e}", pipe_name))?;
                let boxed: Box<dyn AsyncSocket> = Box::new(client);
                Ok(move |vm: &JsVm| wrap_stream_socket(vm, boxed, Some(&pipe_name), None))
            }
        })
    })?;

    // pair() -> [UdsSocket, UdsSocket]
    vm.set_method(obj, "pair", 0, |vm, _, _| {
        #[cfg(unix)]
        {
            let (a, b) = UnixStream::pair()
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS pair failed: {e}"), None))?;
            let ca = extract_peer_cred(&a);
            let cb = extract_peer_cred(&b);
            let sa = wrap_stream_socket(vm, Box::new(a), None, ca)?;
            let sb = wrap_stream_socket(vm, Box::new(b), None, cb)?;
            Ok(vm.create_array(&[sa, sb]))
        }
        #[cfg(windows)]
        {
            vm.throw_error("UdsStream pair() is only supported on Unix")
        }
    })?;

    // Datagram API
    let dg_ns = vm.create_object();
    vm.set_method(dg_ns, "bind", 1, |vm, _, args| {
        #[cfg(unix)]
        {
            let path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let pb = PathBuf::from(&path);
            if pb.exists() {
                let _ = std::fs::remove_file(&pb);
            }
            let d = UnixDatagram::bind(&pb)
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS datagram bind failed: {e}"), None))?;
            wrap_datagram_socket(vm, d)
        }
        #[cfg(windows)]
        {
            let _ = args;
            vm.throw_error("UnixDatagram is only supported on Unix")
        }
    })?;
    vm.set_method(dg_ns, "unbound", 0, |vm, _, _| {
        #[cfg(unix)]
        {
            let d = UnixDatagram::unbound()
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS datagram unbound failed: {e}"), None))?;
            wrap_datagram_socket(vm, d)
        }
        #[cfg(windows)]
        {
            vm.throw_error("UnixDatagram is only supported on Unix")
        }
    })?;
    vm.set_method(dg_ns, "pair", 0, |vm, _, _| {
        #[cfg(unix)]
        {
            let (a, b) = UnixDatagram::pair()
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS datagram pair failed: {e}"), None))?;
            let wa = wrap_datagram_socket(vm, a)?;
            let wb = wrap_datagram_socket(vm, b)?;
            Ok(vm.create_array(&[wa, wb]))
        }
        #[cfg(windows)]
        {
            vm.throw_error("UnixDatagram is only supported on Unix")
        }
    })?;
    vm.set(obj, "datagram", dg_ns)?;

    vm.set_method(obj, "exists", 1, |vm, _, args| {
        let p = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        Ok(vm.bool(PathBuf::from(p).exists()))
    })?;

    vm.set_method(obj, "unlink", 1, |vm, _, args| {
        let p = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let pb = PathBuf::from(p);
        if pb.exists() {
            std::fs::remove_file(&pb)
                .map_err(|e| vm.create_error(ErrorKind::Error, &format!("UDS unlink failed: {e}"), None))?;
        }
        Ok(vm.undefined())
    })?;

    Ok(obj)
}
