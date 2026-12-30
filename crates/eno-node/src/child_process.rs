use crate::events::{attach_emitter_methods, emit_native_event};
use crate::stream_net_http::{create_readable_stream, set_writable_prototype};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use std::cell::{Cell, RefCell};
#[cfg(unix)]
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::rc::Rc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

fn make_buffer(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(ctor) = vm.get(g, "Buffer") {
        if let Ok(from_fn) = vm.get(ctor, "from") {
            let arr = vm.create_uint8_array(bytes)?;
            return vm.call(from_fn, ctor, &[arr]);
        }
    }
    vm.create_uint8_array(bytes)
}

pub fn register_child_process(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "spawnSync", 1, |vm, _, args| {
        let cmd = vm.to_utf8(args[0])?;
        let cmd_args = extract_args_vec(vm, args.get(1).copied())?;
        let opt = args.get(2).copied().or_else(|| {
            if args.get(1).is_some_and(|v| v.is_object_like() && !v.is_array()) {
                args.get(1).copied()
            } else {
                None
            }
        });
        run_sync_cmd(vm, &cmd, &cmd_args, opt, false)
    })?;

    vm.set_method(obj, "execFileSync", 1, |vm, _, args| {
        let cmd = vm.to_utf8(args[0])?;
        let (cmd_args, opt) = if args.get(1).is_some_and(|v| v.is_array()) {
            (extract_args_vec(vm, args.get(1).copied())?, args.get(2).copied())
        } else {
            (Vec::new(), args.get(1).copied())
        };
        let res = run_sync_cmd(vm, &cmd, &cmd_args, opt, false)?;
        let status = vm.get(res, "status")?.as_i32().unwrap_or(-1);
        if status != 0 {
            return vm.throw_error(&format!("Command failed with exit code {status}: {cmd}"));
        }
        vm.get(res, "stdout")
    })?;

    vm.set_method(obj, "execSync", 1, |vm, _, args| {
        let cmd_line = vm.to_utf8(args[0])?;
        let opt = args.get(1).copied();
        let res = run_sync_cmd(vm, &cmd_line, &[], opt, true)?;
        let status = vm.get(res, "status")?.as_i32().unwrap_or(-1);
        if status != 0 {
            return vm.throw_error(&format!("Command failed with exit code {status}: {cmd_line}"));
        }
        vm.get(res, "stdout")
    })?;

    vm.set_method(obj, "spawn", 1, |vm, _, args| {
        let cmd = vm.to_utf8(args[0])?;
        let (cmd_args, opt) = if args.get(1).is_some_and(|v| v.is_array()) {
            (extract_args_vec(vm, args.get(1).copied())?, args.get(2).copied())
        } else {
            (Vec::new(), args.get(1).copied())
        };
        let shell = opt
            .filter(|v| v.is_object_like())
            .and_then(|v| vm.get(v, "shell").ok())
            .is_some_and(|v| v.to_bool());
        spawn_async(vm, &cmd, &cmd_args, opt, shell, None)
    })?;

    vm.set_method(obj, "exec", 1, |vm, _, args| {
        let cmd_line = vm.to_utf8(args[0])?;
        let cb = args.last().filter(|v| v.is_function()).copied().map(|v| v.root());
        let opt = args
            .get(1)
            .filter(|v| v.is_object_like() && !v.is_function())
            .copied();
        let enc = opt
            .and_then(|o| vm.get(o, "encoding").ok())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "utf8".to_string());
        let child = spawn_async(vm, &cmd_line, &[], opt, true, None)?;
        if let Some(callback) = cb {
            wire_exec_callback(vm, child, callback, enc)?;
        }
        Ok(child)
    })?;

    vm.set_method(obj, "execFile", 1, |vm, _, args| {
        let cmd = vm.to_utf8(args[0])?;
        let cmd_args = if args.get(1).is_some_and(|v| v.is_array()) {
            extract_args_vec(vm, args.get(1).copied())?
        } else {
            Vec::new()
        };
        let cb = args.last().filter(|v| v.is_function()).copied().map(|v| v.root());
        let opt = args
            .iter()
            .find(|v| v.is_object_like() && !v.is_array() && !v.is_function())
            .copied();
        let enc = opt
            .and_then(|o| vm.get(o, "encoding").ok())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "utf8".to_string());
        let child = spawn_async(vm, &cmd, &cmd_args, opt, false, None)?;
        if let Some(callback) = cb {
            wire_exec_callback(vm, child, callback, enc)?;
        }
        Ok(child)
    })?;

    vm.set_method(obj, "fork", 1, |vm, _, args| {
        #[cfg(unix)]
        {
            fork_async(vm, args)
        }
        #[cfg(not(unix))]
        {
            let _ = args;
            vm.throw_error("child_process.fork IPC is only supported on Unix")
        }
    })?;

    Ok(obj)
}

#[cfg(unix)]
fn fork_async(vm: &JsVm, args: &[JsValue]) -> Result<JsValue, JsValue> {
    use crate::fork_ipc::{self, Serialization};

    let module = args.first().copied().unwrap_or_else(JsValue::undefined);
    if !module.is_string() {
        return vm.throw_type_error("fork requires a module path");
    }
    let module = vm.to_utf8(module)?;
    let has_args = args.get(1).is_some_and(|v| v.is_array());
    let child_args = if has_args {
        extract_args_vec(vm, args.get(1).copied())?
    } else {
        Vec::new()
    };
    let options = args.get(if has_args { 2 } else { 1 })
        .copied()
        .filter(|v| v.is_object_like() && !v.is_function());
    let current_exe = std::env::current_exe()
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    let executable = options
        .and_then(|o| vm.get(o, "execPath").ok())
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| current_exe.to_string_lossy().into_owned());
    let target_exe = std::fs::canonicalize(&executable).unwrap_or_else(|_| executable.clone().into());
    let actual_exe = std::fs::canonicalize(&current_exe).unwrap_or(current_exe);
    if target_exe != actual_exe {
        return vm.throw_error("fork IPC currently requires Eno as execPath");
    }

    let mode = match options
        .and_then(|o| vm.get(o, "serialization").ok())
        .and_then(|v| v.as_string())
        .as_deref()
    {
        None | Some("json") => Serialization::Json,
        Some("advanced") => Serialization::Advanced,
        Some(_) => return vm.throw_type_error("fork serialization must be 'json' or 'advanced'"),
    };
    let silent = options
        .and_then(|o| vm.get(o, "silent").ok())
        .is_some_and(|v| v.to_bool());
    let normalized = vm.create_object();
    if let Some(o) = options {
        for key in vm.keys(o)? {
            vm.set(normalized, &key, vm.get(o, &key)?)?;
        }
    }

    let stdio = options.and_then(|o| vm.get(o, "stdio").ok()).filter(|v| !v.is_undefined());
    let mut slots = Vec::new();
    let ipc_fd;
    if let Some(value) = stdio.filter(|v| v.is_array()) {
        let len = vm.array_len(value).unwrap_or(0);
        let mut found = None;
        for i in 0..len {
            let entry = vm.get_index(value, i as u32)?;
            if entry.as_string().as_deref() == Some("ipc") {
                if i < 3 || found.is_some() {
                    return vm.throw_error("fork requires exactly one IPC stdio entry after fd 2");
                }
                found = Some(i as u32);
                slots.push(vm.string("pipe"));
            } else {
                slots.push(entry);
            }
        }
        let Some(fd) = found else {
            return vm.throw_error("fork requires an IPC stdio entry");
        };
        ipc_fd = fd;
    } else {
        let kind = stdio.and_then(|v| v.as_string())
            .unwrap_or_else(|| if silent { "pipe" } else { "inherit" }.to_string());
        if !matches!(kind.as_str(), "pipe" | "ignore" | "inherit") {
            return vm.throw_type_error("Unsupported fork stdio option");
        }
        slots.extend((0..3).map(|_| vm.string(&kind)));
        ipc_fd = 3;
        slots.push(vm.string("pipe"));
    }
    vm.set(normalized, "stdio", vm.create_array(&slots))?;

    let mut command_args = extract_args_vec(
        vm,
        options.and_then(|o| vm.get(o, "execArgv").ok()),
    )?;
    command_args.push(module);
    command_args.extend(child_args);
    let child = spawn_async(
        vm,
        &executable,
        &command_args,
        Some(normalized),
        false,
        Some((ipc_fd, mode.as_str())),
    )?;
    fork_ipc::attach_parent_channel(vm, child, ipc_fd, mode)?;
    Ok(child)
}

fn wire_exec_callback(
    vm: &JsVm,
    child: JsValue,
    cb: eno_js::JsRoot,
    enc: String,
) -> Result<(), JsValue> {
    let stdout_buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let stderr_buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let callback_called = Rc::new(Cell::new(false));

    if let Ok(stdout_em) = vm.get(child, "stdout") {
        let sb = stdout_buf.clone();
        let on_data = vm.create_function("onData", 1, move |vm, _, a| {
            if let Some(bytes) = a.first().and_then(|v| vm.extract_bytes(*v)) {
                sb.borrow_mut().extend_from_slice(&bytes);
            }
            Ok(vm.undefined())
        })?;
        let on_fn = vm.get(stdout_em, "on")?;
        vm.call(on_fn, stdout_em, &[vm.string("data"), on_data])?;
    }
    if let Ok(stderr_em) = vm.get(child, "stderr") {
        let eb = stderr_buf.clone();
        let on_data = vm.create_function("onErrData", 1, move |vm, _, a| {
            if let Some(bytes) = a.first().and_then(|v| vm.extract_bytes(*v)) {
                eb.borrow_mut().extend_from_slice(&bytes);
            }
            Ok(vm.undefined())
        })?;
        let on_fn = vm.get(stderr_em, "on")?;
        vm.call(on_fn, stderr_em, &[vm.string("data"), on_data])?;
    }

    let error_cb = cb.clone();
    let error_stdout = stdout_buf.clone();
    let error_stderr = stderr_buf.clone();
    let error_enc = enc.clone();
    let error_called = callback_called.clone();
    let on_error = vm.create_function("onError", 1, move |vm, _, a| {
        if error_called.replace(true) {
            return Ok(vm.undefined());
        }
        let error = a.first().copied().unwrap_or_else(JsValue::undefined);
        let out_val = exec_output_value(vm, &error_stdout.borrow(), &error_enc)?;
        let err_val = exec_output_value(vm, &error_stderr.borrow(), &error_enc)?;
        let _ = vm.call(error_cb.value(), vm.undefined(), &[error, out_val, err_val]);
        Ok(vm.undefined())
    })?;

    let on_close = vm.create_function("onClose", 1, move |vm, _, a| {
        if callback_called.replace(true) {
            return Ok(vm.undefined());
        }
        let code = a.first().and_then(|v| v.as_f64()).map_or(0, |n| n as i32);
        let out_val = exec_output_value(vm, &stdout_buf.borrow(), &enc)?;
        let err_val = exec_output_value(vm, &stderr_buf.borrow(), &enc)?;
        if code == 0 {
            let _ = vm.call(cb.value(), vm.undefined(), &[vm.null(), out_val, err_val]);
        } else {
            let e = vm.create_error(ErrorKind::Error, &format!("Command failed with exit code {code}"), None);
            let _ = vm.set(e, "code", vm.int32(code));
            let _ = vm.call(cb.value(), vm.undefined(), &[e, out_val, err_val]);
        }
        Ok(vm.undefined())
    })?;
    let on_fn = vm.get(child, "on")?;
    vm.call(on_fn, child, &[vm.string("error"), on_error])?;
    vm.call(on_fn, child, &[vm.string("close"), on_close])?;
    Ok(())
}

fn exec_output_value(vm: &JsVm, bytes: &[u8], enc: &str) -> Result<JsValue, JsValue> {
    if enc == "buffer" {
        make_buffer(vm, bytes)
    } else {
        Ok(vm.string(&String::from_utf8_lossy(bytes)))
    }
}

fn run_sync_cmd(
    vm: &JsVm,
    cmd: &str,
    args: &[String],
    opt: Option<JsValue>,
    shell: bool,
) -> Result<JsValue, JsValue> {
    let mut c = if shell {
        if cfg!(windows) {
            let mut cc = Command::new("cmd");
            cc.args(["/C", cmd]);
            cc
        } else {
            let mut cc = Command::new("/bin/sh");
            cc.args(["-c", cmd]);
            cc
        }
    } else {
        let mut cc = Command::new(cmd);
        cc.args(args);
        cc
    };

    apply_cmd_options(vm, &mut c, opt);
    let enc = opt
        .filter(|v| v.is_object_like())
        .and_then(|o| vm.get(o, "encoding").ok())
        .and_then(|v| v.as_string());

    let output = c
        .output()
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Failed to execute '{cmd}': {e}"), None))?;

    let out = vm.create_object();
    vm.set(out, "status", vm.int32(output.status.code().unwrap_or(-1)))?;
    vm.set(out, "signal", vm.null())?;
    vm.set(out, "error", vm.undefined())?;

    if let Some(enc_s) = enc.filter(|s| s != "buffer") {
        let _ = enc_s;
        vm.set_str(out, "stdout", &String::from_utf8_lossy(&output.stdout))?;
        vm.set_str(out, "stderr", &String::from_utf8_lossy(&output.stderr))?;
    } else {
        vm.set(out, "stdout", make_buffer(vm, &output.stdout)?)?;
        vm.set(out, "stderr", make_buffer(vm, &output.stderr)?)?;
    }
    Ok(out)
}

fn spawn_async(
    vm: &JsVm,
    cmd: &str,
    args: &[String],
    opt: Option<JsValue>,
    shell: bool,
    fork_ipc: Option<(u32, &'static str)>,
) -> Result<JsValue, JsValue> {
    let mut c = if shell {
        if cfg!(windows) {
            let mut cc = Command::new("cmd");
            cc.args(["/C", cmd]);
            cc
        } else {
            let mut cc = Command::new("/bin/sh");
            cc.args(["-c", cmd]);
            cc
        }
    } else {
        let mut cc = Command::new(cmd);
        cc.args(args);
        cc
    };

    apply_cmd_options(vm, &mut c, opt);
    c.env_remove("ENO_FORK_IPC_FD");
    c.env_remove("ENO_FORK_IPC_MODE");
    c.env_remove("ENO_FORK_IPC_PARENT");
    if let Some((fd, mode)) = fork_ipc {
        c.env("ENO_FORK_IPC_FD", fd.to_string());
        c.env("ENO_FORK_IPC_MODE", mode);
        c.env("ENO_FORK_IPC_PARENT", std::process::id().to_string());
    }
    #[cfg(unix)]
    let (in_piped, out_piped, err_piped, extra_specs) =
        configure_spawn_stdio_and_detached(vm, &mut c, opt);
    #[cfg(not(unix))]
    let (in_piped, out_piped, err_piped) = configure_spawn_stdio_and_detached(vm, &mut c, opt);

    #[cfg(unix)]
    let (extra_parent_fds, extra_child_fds, extra_dups) = setup_extra_stdio_pipes(&mut c, &extra_specs);
    let mut tokio_cmd = tokio::process::Command::from(c);

    let child_obj = vm.create_object();
    attach_emitter_methods(vm, child_obj)?;
    let stdout_stream = create_readable_stream(vm)?;
    let stderr_stream = create_readable_stream(vm)?;
    let stdin_obj = vm.create_object();
    let _ = set_writable_prototype(vm, stdin_obj);
    attach_emitter_methods(vm, stdin_obj)?;
    vm.set(stdin_obj, "writable", vm.bool(true))?;

    let stdin_val = if in_piped { stdin_obj } else { vm.null() };
    let stdout_val = if out_piped { stdout_stream } else { vm.null() };
    let stderr_val = if err_piped { stderr_stream } else { vm.null() };
    vm.set(child_obj, "stdout", stdout_val)?;
    vm.set(child_obj, "stderr", stderr_val)?;
    vm.set(child_obj, "stdin", stdin_val)?;

    let mut stdio_slots = vec![stdin_val, stdout_val, stderr_val];
    #[cfg(unix)]
    let extra_streams: Vec<(Option<OwnedFd>, Option<JsRoot>)> = {
        let mut out = Vec::with_capacity(extra_parent_fds.len());
        for pfd in extra_parent_fds {
            if let Some(fd) = pfd {
                let st = create_readable_stream(vm)?;
                vm.set(st, "writable", vm.bool(true))?;
                stdio_slots.push(st);
                out.push((Some(fd), Some(st.root())));
            } else {
                stdio_slots.push(vm.null());
                out.push((None, None));
            }
        }
        out
    };
    vm.set(child_obj, "stdio", vm.create_array(&stdio_slots))?;
    vm.set(child_obj, "killed", vm.bool(false))?;

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h = host.alloc_handle(true);
    let host_unref = host.clone();
    vm.set_method(child_obj, "unref", 0, move |_, this, _| {
        host_unref.set_handle_ref(h, false);
        Ok(this)
    })?;
    let host_ref = host.clone();
    vm.set_method(child_obj, "ref", 0, move |_, this, _| {
        host_ref.set_handle_ref(h, true);
        Ok(this)
    })?;

    #[cfg(unix)]
    let _ = &extra_dups;
    let mut spawned = match tokio_cmd.spawn() {
        Ok(ch) => {
            #[cfg(unix)]
            drop(extra_child_fds);
            ch
        }
        Err(e) => {
            #[cfg(unix)]
            drop(extra_child_fds);
            vm.set(child_obj, "pid", vm.undefined())?;
            let ch_root = child_obj.root();
            let vm_c = vm.clone();
            let host_c = host.clone();
            let cmd_s = cmd.to_string();
            let err_s = e.to_string();
            let code = match e.kind() {
                std::io::ErrorKind::NotFound => "ENOENT",
                std::io::ErrorKind::PermissionDenied => "EACCES",
                _ => "UNKNOWN",
            };
            let close_code = e.raw_os_error().map_or(-1, |errno| -errno);
            host.spawn_local(Box::pin(async move {
                tokio::task::yield_now().await;
                let err = vm_c.create_error(ErrorKind::Error, &format!("spawn {cmd_s} {code}: {err_s}"), Some(code));
                let _ = emit_native_event(&vm_c, ch_root.value(), "error", &[err]);
                let _ = emit_native_event(&vm_c, ch_root.value(), "close", &[vm_c.int32(close_code), vm_c.null()]);
                host_c.release_handle(h);
                vm_c.drain_microtasks();
            }));
            return Ok(child_obj);
        }
    };

    let pid = spawned.id().unwrap_or(0);
    vm.set(child_obj, "pid", vm.number(f64::from(pid)))?;

    let (stdin_tx, stdin_rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    let stdin_end_cbs: Rc<RefCell<Vec<JsRoot>>> = Rc::new(RefCell::new(Vec::new()));
    if in_piped {
        attach_async_writable_methods(vm, stdin_obj, stdin_tx, stdin_end_cbs.clone())?;
    } else {
        drop(stdin_tx);
    }

    #[cfg(unix)]
    let mut extra_io_tasks = Vec::new();
    #[cfg(unix)]
    for (pfd_opt, st_opt) in extra_streams {
        if let (Some(pfd), Some(st_root)) = (pfd_opt, st_opt) {
            let (tx, rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
            let end_cbs: Rc<RefCell<Vec<JsRoot>>> = Rc::new(RefCell::new(Vec::new()));
            attach_async_writable_methods(vm, st_root.value(), tx, end_cbs.clone())?;
            extra_io_tasks.push((pfd, st_root, rx, end_cbs));
        }
    }

    vm.set_method(child_obj, "kill", 0, move |vm, this, _| {
        #[cfg(unix)]
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
        vm.set(this, "killed", vm.bool(true))?;
        Ok(vm.bool(true))
    })?;

    let vm_c = vm.clone();
    let child_root = child_obj.root();
    let in_root = stdin_obj.root();
    let so_root = stdout_stream.root();
    let se_root = stderr_stream.root();

    let mut child_stdin = spawned.stdin.take();
    let mut child_stdout = spawned.stdout.take();
    let mut child_stderr = spawned.stderr.take();
    let host_c = host.clone();

    host.spawn_local(Box::pin(async move {
        if let Some(sin) = child_stdin.take() {
            let vm_i = vm_c.clone();
            let ir = in_root.clone();
            let cbs = stdin_end_cbs.clone();
            tokio::task::spawn_local(async move {
                pump_writer_to_async(vm_i, sin, stdin_rx, ir, cbs).await;
            });
        }

        let so_task = {
            let vm_s = vm_c.clone();
            let r_s = so_root.clone();
            tokio::task::spawn_local(async move {
                if let Some(out) = child_stdout.take() {
                    pump_reader_to_readable(vm_s, out, r_s).await;
                }
            })
        };

        let se_task = {
            let vm_e = vm_c.clone();
            let r_e = se_root.clone();
            tokio::task::spawn_local(async move {
                if let Some(err) = child_stderr.take() {
                    pump_reader_to_readable(vm_e, err, r_e).await;
                }
            })
        };

        #[cfg(unix)]
        let mut extra_reader_handles = Vec::new();
        #[cfg(unix)]
        for (pfd, st_root, rx, end_cbs) in extra_io_tasks {
            let std_sock = std::os::unix::net::UnixStream::from(pfd);
            if std_sock.set_nonblocking(true).is_ok() {
                if let Ok(ustream) = tokio::net::UnixStream::from_std(std_sock) {
                    let (rh, wh) = tokio::io::split(ustream);
                    let vm_r = vm_c.clone();
                    let sr_r = st_root.clone();
                    extra_reader_handles.push(tokio::task::spawn_local(async move {
                        pump_reader_to_readable(vm_r, rh, sr_r).await;
                    }));
                    let vm_w = vm_c.clone();
                    tokio::task::spawn_local(async move {
                        pump_writer_to_async(vm_w, wh, rx, st_root, end_cbs).await;
                    });
                }
            }
        }

        let status = spawned.wait().await;
        let _ = so_task.await;
        let _ = se_task.await;
        #[cfg(unix)]
        for rh in extra_reader_handles {
            let _ = rh.await;
        }
        host_c.release_handle(h);

        let code_val = match status {
            Ok(st) => st.code().map_or(vm_c.null(), |c| vm_c.int32(c)),
            Err(_) => vm_c.int32(-1),
        };
        let _ = vm_c.set(child_root.value(), "exitCode", code_val);
        let _ = emit_native_event(&vm_c, child_root.value(), "exit", &[code_val, vm_c.null()]);
        let _ = emit_native_event(&vm_c, child_root.value(), "close", &[code_val, vm_c.null()]);
        vm_c.drain_microtasks();
    }));

    Ok(child_obj)
}

/// Attaches Node-style `write` and `end` methods backed by an async byte channel.
fn attach_async_writable_methods(
    vm: &JsVm,
    target: JsValue,
    tx: mpsc::UnboundedSender<Option<Vec<u8>>>,
    end_cbs: Rc<RefCell<Vec<JsRoot>>>,
) -> Result<(), JsValue> {
    let tx_write = tx.clone();
    vm.set_method(target, "write", 1, move |vm, _, args| {
        if let Some(&v) = args.first() {
            if !v.is_nullish() && !v.is_function() {
                let data = if let Some(b) = vm.extract_bytes(v) {
                    b
                } else {
                    vm.to_utf8(v)?.into_bytes()
                };
                let _ = tx_write.send(Some(data));
            }
        }
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;
    vm.set_method(target, "end", 0, move |vm, this, args| {
        if let Some(&v) = args.first() {
            if !v.is_nullish() && !v.is_function() {
                let data = if let Some(b) = vm.extract_bytes(v) {
                    b
                } else {
                    vm.to_utf8(v)?.into_bytes()
                };
                let _ = tx.send(Some(data));
            }
        }
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            end_cbs.borrow_mut().push(cb.root());
        }
        let _ = tx.send(None);
        Ok(this)
    })?;
    Ok(())
}

/// Drains queued byte chunks into an async writer, shuts it down, and emits `"finish"`/`"close"`.
async fn pump_writer_to_async<W: AsyncWrite + Unpin>(
    vm: JsVm,
    mut writer: W,
    mut rx: mpsc::UnboundedReceiver<Option<Vec<u8>>>,
    obj_root: JsRoot,
    end_cbs: Rc<RefCell<Vec<JsRoot>>>,
) {
    while let Some(msg) = rx.recv().await {
        match msg {
            Some(bytes) => {
                if writer.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            None => break,
        }
    }
    let _ = writer.shutdown().await;
    let _ = vm.set(obj_root.value(), "writableFinished", vm.bool(true));
    let _ = emit_native_event(&vm, obj_root.value(), "finish", &[]);
    let _ = emit_native_event(&vm, obj_root.value(), "close", &[]);
    let cbs: Vec<JsRoot> = end_cbs.borrow_mut().drain(..).collect();
    for cb in cbs {
        let _ = vm.call(cb.value(), vm.undefined(), &[]);
    }
    vm.drain_microtasks();
}

/// Reads bytes from an async reader and pushes `Buffer` chunks and EOF into a `Readable` stream.
async fn pump_reader_to_readable<R: AsyncRead + Unpin>(
    vm: JsVm,
    mut reader: R,
    stream_root: JsRoot,
) {
    let mut buf = [0u8; 8192];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        if let Ok(js_buf) = make_buffer(&vm, &buf[..n]) {
            if let Ok(push_fn) = vm.get(stream_root.value(), "push") {
                let _ = vm.call(push_fn, stream_root.value(), &[js_buf]);
            }
            vm.drain_microtasks();
        }
    }
    if let Ok(push_fn) = vm.get(stream_root.value(), "push") {
        let _ = vm.call(push_fn, stream_root.value(), &[vm.null()]);
    }
    let _ = emit_native_event(&vm, stream_root.value(), "close", &[]);
    vm.drain_microtasks();
}

fn stdio_from_js(val: Option<JsValue>) -> (Stdio, bool) {
    let Some(v) = val else {
        return (Stdio::piped(), true);
    };
    if v.is_nullish() {
        return (Stdio::piped(), true);
    }
    if v.is_number() {
        if let Some(fd) = v.as_f64() {
            if let Some(s) = crate::fs::clone_stdio_for_fd(fd as i32) {
                return (s, false);
            }
        }
        return (Stdio::null(), false);
    }
    if let Some(s) = v.as_string() {
        return match s.as_str() {
            "ignore" => (Stdio::null(), false),
            "inherit" => (Stdio::inherit(), false),
            _ => (Stdio::piped(), true),
        };
    }
    (Stdio::piped(), true)
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum ExtraStdioSpec {
    Pipe,
    Null,
}

#[cfg(unix)]
fn extra_stdio_spec(val: Option<JsValue>) -> ExtraStdioSpec {
    let Some(v) = val else {
        return ExtraStdioSpec::Null;
    };
    if v.is_nullish() {
        return ExtraStdioSpec::Pipe;
    }
    if let Some(s) = v.as_string() {
        return match s.as_str() {
            "pipe" | "overlapped" => ExtraStdioSpec::Pipe,
            _ => ExtraStdioSpec::Null,
        };
    }
    ExtraStdioSpec::Null
}

#[cfg(unix)]
fn setup_extra_stdio_pipes(
    c: &mut Command,
    specs: &[ExtraStdioSpec],
) -> (Vec<Option<OwnedFd>>, Vec<OwnedFd>, Vec<(RawFd, RawFd)>) {
    let mut parent_fds: Vec<Option<OwnedFd>> = Vec::with_capacity(specs.len());
    let mut child_owned: Vec<OwnedFd> = Vec::new();
    let mut dup_pairs: Vec<(RawFd, RawFd)> = Vec::new();

    for (offset, spec) in specs.iter().enumerate() {
        let target_fd = (3 + offset) as RawFd;
        match spec {
            ExtraStdioSpec::Pipe => {
                let mut fds = [0i32; 2];
                #[cfg(target_os = "linux")]
                let sock_type = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
                #[cfg(not(target_os = "linux"))]
                let sock_type = libc::SOCK_STREAM;
                let rc = unsafe {
                    libc::socketpair(
                        libc::AF_UNIX,
                        sock_type,
                        0,
                        fds.as_mut_ptr(),
                    )
                };
                if rc == 0 {
                    #[cfg(not(target_os = "linux"))]
                    unsafe {
                        libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC);
                        libc::fcntl(fds[1], libc::F_SETFD, libc::FD_CLOEXEC);
                    }
                    let parent_owned = unsafe { OwnedFd::from_raw_fd(fds[0]) };
                    let child_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };
                    dup_pairs.push((child_fd.as_raw_fd(), target_fd));
                    child_owned.push(child_fd);
                    parent_fds.push(Some(parent_owned));
                } else {
                    parent_fds.push(None);
                }
            }
            ExtraStdioSpec::Null => parent_fds.push(None),
        }
    }

    if !dup_pairs.is_empty() {
        let pairs = dup_pairs.clone();
        unsafe {
            c.pre_exec(move || {
                let max_target = pairs.iter().map(|&(_, t)| t).max().unwrap_or(3);
                let mut staged: Vec<(RawFd, RawFd)> = Vec::with_capacity(pairs.len());
                for &(src, target) in &pairs {
                    let safe_src = if src <= max_target {
                        let duped = libc::fcntl(src, libc::F_DUPFD_CLOEXEC, max_target + 1);
                        if duped < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        duped
                    } else {
                        src
                    };
                    staged.push((safe_src, target));
                }
                for &(src, target) in &staged {
                    if src == target {
                        libc::fcntl(target, libc::F_SETFD, 0);
                    } else if libc::dup2(src, target) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }

    (parent_fds, child_owned, dup_pairs)
}

#[cfg(unix)]
fn configure_spawn_stdio_and_detached(
    vm: &JsVm,
    c: &mut Command,
    opt: Option<JsValue>,
) -> (bool, bool, bool, Vec<ExtraStdioSpec>) {
    let Some(o) = opt.filter(|v| v.is_object_like()) else {
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        return (true, true, true, Vec::new());
    };

    let mut piped = (true, true, true);
    let mut extras = Vec::new();
    if let Ok(stdio_val) = vm.get(o, "stdio") {
        if stdio_val.is_array() {
            let len = vm.array_len(stdio_val).unwrap_or(0);
            let (s0, p0) = stdio_from_js(vm.get_index(stdio_val, 0).ok());
            let (s1, p1) = stdio_from_js(vm.get_index(stdio_val, 1).ok());
            let (s2, p2) = stdio_from_js(vm.get_index(stdio_val, 2).ok());
            c.stdin(s0).stdout(s1).stderr(s2);
            piped = (p0, p1, p2);
            for i in 3..len {
                extras.push(extra_stdio_spec(vm.get_index(stdio_val, i as u32).ok()));
            }
        } else if !stdio_val.is_undefined() {
            let (s0, p0) = stdio_from_js(Some(stdio_val));
            let (s1, p1) = stdio_from_js(Some(stdio_val));
            let (s2, p2) = stdio_from_js(Some(stdio_val));
            c.stdin(s0).stdout(s1).stderr(s2);
            piped = (p0, p1, p2);
        } else {
            c.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
    } else {
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }

    if vm.get(o, "detached").ok().is_some_and(|v| v.to_bool()) {
        c.process_group(0);
    }

    (piped.0, piped.1, piped.2, extras)
}

#[cfg(not(unix))]
fn configure_spawn_stdio_and_detached(
    vm: &JsVm,
    c: &mut Command,
    opt: Option<JsValue>,
) -> (bool, bool, bool) {
    let Some(o) = opt.filter(|v| v.is_object_like()) else {
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        return (true, true, true);
    };

    let mut piped = (true, true, true);
    if let Ok(stdio_val) = vm.get(o, "stdio") {
        if stdio_val.is_array() {
            let (s0, p0) = stdio_from_js(vm.get_index(stdio_val, 0).ok());
            let (s1, p1) = stdio_from_js(vm.get_index(stdio_val, 1).ok());
            let (s2, p2) = stdio_from_js(vm.get_index(stdio_val, 2).ok());
            c.stdin(s0).stdout(s1).stderr(s2);
            piped = (p0, p1, p2);
        } else if !stdio_val.is_undefined() {
            let (s0, p0) = stdio_from_js(Some(stdio_val));
            let (s1, p1) = stdio_from_js(Some(stdio_val));
            let (s2, p2) = stdio_from_js(Some(stdio_val));
            c.stdin(s0).stdout(s1).stderr(s2);
            piped = (p0, p1, p2);
        } else {
            c.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
    } else {
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }

    piped
}

fn apply_cmd_options(vm: &JsVm, c: &mut Command, opt: Option<JsValue>) {
    if let Some(o) = opt.filter(|v| v.is_object_like()) {
        if let Ok(cwd) = vm.get(o, "cwd") {
            if let Some(s) = cwd.as_string() {
                c.current_dir(s);
            }
        }
        if let Ok(env_obj) = vm.get(o, "env") {
            if env_obj.is_object_like() {
                c.env_clear();
                for k in vm.keys(env_obj).unwrap_or_default() {
                    if let Ok(v) = vm.get(env_obj, &k) {
                        if !v.is_undefined() {
                            c.env(&k, vm.to_utf8(v).unwrap_or_default());
                        }
                    }
                }
            }
        }
        if let Ok(input_v) = vm.get(o, "input") {
            if !input_v.is_nullish() {
                c.stdin(Stdio::piped());
                let _ = input_v;
            }
        }
    }
}

fn extract_args_vec(vm: &JsVm, val: Option<JsValue>) -> Result<Vec<String>, JsValue> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    if !v.is_array() {
        return Ok(Vec::new());
    }
    let len = vm.array_len(v).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let item = vm.get_index(v, i as u32)?;
        out.push(vm.to_utf8(item)?);
    }
    Ok(out)
}
