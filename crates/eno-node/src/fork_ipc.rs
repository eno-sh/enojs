use crate::events::emit_native_event;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use std::cell::{Cell, RefCell};
use std::os::fd::FromRawFd;
use std::rc::Rc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

pub(crate) const FD_ENV: &str = "ENO_FORK_IPC_FD";
pub(crate) const MODE_ENV: &str = "ENO_FORK_IPC_MODE";
const MAX_MESSAGE_SIZE: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Serialization {
    Json,
    Advanced,
}

impl Serialization {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Advanced => "advanced",
        }
    }
}

fn encode_message(vm: &JsVm, value: JsValue, mode: Serialization) -> Result<Vec<u8>, JsValue> {
    let (tag, payload) = match mode {
        Serialization::Json => {
            let json = vm.json_stringify(value, vm.undefined(), vm.undefined())?;
            let Some(json) = json.as_string() else {
                return vm.throw_type_error("IPC message cannot be serialized as JSON");
            };
            (b'J', json.into_bytes())
        }
        Serialization::Advanced => (b'A', crate::web_codec::encode_js_value(vm, value)?),
    };
    let len = payload.len().checked_add(1)
        .filter(|len| *len <= MAX_MESSAGE_SIZE)
        .ok_or_else(|| vm.create_error(ErrorKind::RangeError, "IPC message is too large", None))?;
    let mut frame = Vec::with_capacity(4 + len);
    frame.extend_from_slice(&(len as u32).to_be_bytes());
    frame.push(tag);
    frame.extend_from_slice(&payload);
    Ok(frame)
}

fn decode_message(vm: &JsVm, frame: &[u8]) -> Result<JsValue, JsValue> {
    match frame.split_first() {
        Some((b'J', data)) => {
            let json = std::str::from_utf8(data)
                .map_err(|_| vm.create_error(ErrorKind::Error, "Invalid IPC JSON encoding", None))?;
            vm.json_parse(json)
        }
        Some((b'A', data)) => crate::web_codec::decode_js_value(vm, data),
        _ => Err(vm.create_error(ErrorKind::Error, "Invalid IPC message format", None)),
    }
}

fn take_frames(vm: &JsVm, buffer: &mut Vec<u8>) -> Result<Vec<Vec<u8>>, JsValue> {
    let mut consumed = 0;
    let mut frames = Vec::new();
    while buffer.len().saturating_sub(consumed) >= 4 {
        let len = u32::from_be_bytes(buffer[consumed..consumed + 4].try_into().unwrap()) as usize;
        if len == 0 || len > MAX_MESSAGE_SIZE {
            return Err(vm.create_error(ErrorKind::Error, "Invalid IPC message length", None));
        }
        if buffer.len() - consumed - 4 < len {
            break;
        }
        frames.push(buffer[consumed + 4..consumed + 4 + len].to_vec());
        consumed += 4 + len;
    }
    if consumed != 0 {
        buffer.drain(..consumed);
    }
    Ok(frames)
}

fn signal_disconnect(vm: &JsVm, target: JsValue, connected: &Cell<bool>) {
    if connected.replace(false) {
        let _ = vm.set(target, "connected", vm.bool(false));
        let _ = emit_native_event(vm, target, "disconnect", &[]);
    }
}

pub(crate) fn attach_parent_channel(
    vm: &JsVm,
    child: JsValue,
    fd: u32,
    mode: Serialization,
) -> Result<(), JsValue> {
    let stdio = vm.get(child, "stdio")?;
    let channel = vm.get_index(stdio, fd)?;
    if !channel.is_object_like() {
        return vm.throw_error("Fork IPC channel could not be created");
    }
    let channel_root = channel.root();
    let child_root = child.root();
    let connected = Rc::new(Cell::new(true));
    vm.set(child, "connected", vm.bool(true))?;

    let send_channel = channel_root.clone();
    let send_connected = connected.clone();
    vm.set_method(child, "send", 1, move |vm, _, args| {
        let callback = args.last().filter(|v| v.is_function()).copied();
        if !send_connected.get() {
            if let Some(cb) = callback {
                let error = vm.create_error(ErrorKind::Error, "IPC channel is closed", Some("ERR_IPC_CHANNEL_CLOSED"));
                let _ = vm.call(cb, vm.undefined(), &[error]);
            }
            return Ok(vm.bool(false));
        }
        let value = args.first().copied().unwrap_or_else(JsValue::undefined);
        let frame = encode_message(vm, value, mode)?;
        let buffer = crate::stream_net_http::make_buffer(vm, &frame)?;
        let write = vm.get(send_channel.value(), "write")?;
        let _ = vm.call(write, send_channel.value(), &[buffer])?;
        if let Some(cb) = callback {
            let _ = vm.call(cb, vm.undefined(), &[vm.null()]);
        }
        Ok(vm.bool(true))
    })?;

    let disconnect_channel = channel_root.clone();
    let disconnect_connected = connected.clone();
    vm.set_method(child, "disconnect", 0, move |vm, this, _| {
        if disconnect_connected.get() {
            let end = vm.get(disconnect_channel.value(), "end")?;
            let _ = vm.call(end, disconnect_channel.value(), &[]);
            signal_disconnect(vm, this, &disconnect_connected);
        }
        Ok(this)
    })?;

    let pending = Rc::new(RefCell::new(Vec::<u8>::new()));
    let pending_data = pending.clone();
    let message_child = child_root.clone();
    let on_data = vm.create_function("forkIpcData", 1, move |vm, _, args| {
        if let Some(bytes) = args.first().and_then(|v| vm.extract_bytes(*v)) {
            let frames = {
                let mut buffer = pending_data.borrow_mut();
                buffer.extend_from_slice(&bytes);
                take_frames(vm, &mut buffer)?
            };
            for frame in frames {
                let message = decode_message(vm, &frame)?;
                emit_native_event(vm, message_child.value(), "message", &[message])?;
            }
        }
        Ok(vm.undefined())
    })?;
    let close_child = child_root;
    let close_connected = connected;
    let on_close = vm.create_function("forkIpcClose", 0, move |vm, _, _| {
        signal_disconnect(vm, close_child.value(), &close_connected);
        Ok(vm.undefined())
    })?;
    let on = vm.get(channel, "on")?;
    vm.call(on, channel, &[vm.string("data"), on_data])?;
    vm.call(on, channel, &[vm.string("close"), on_close])?;
    Ok(())
}

fn has_message_listeners(vm: &JsVm, process: JsValue) -> bool {
    vm.get(process, "listenerCount")
        .and_then(|f| vm.call(f, process, &[vm.string("message")]))
        .ok()
        .and_then(|v| v.as_f64())
        .is_some_and(|n| n > 0.0)
}

pub(crate) fn install_process_channel(vm: &JsVm, process: JsValue) -> Result<(), JsValue> {
    let Ok(raw_fd) = std::env::var(FD_ENV) else {
        return Ok(());
    };
    let expected_parent = std::env::var("ENO_FORK_IPC_PARENT")
        .ok()
        .and_then(|value| value.parse::<u32>().ok());
    if expected_parent != Some(unsafe { libc::getppid() } as u32) {
        return Ok(());
    }
    let fd = raw_fd.parse::<i32>()
        .ok()
        .filter(|fd| *fd >= 3)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "Invalid fork IPC descriptor", None))?;
    let mode = match std::env::var(MODE_ENV).as_deref() {
        Ok("advanced") => Serialization::Advanced,
        _ => Serialization::Json,
    };
    // SAFETY: this descriptor was handed to the child specifically for IPC.
    let socket = unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) };
    // Do not leak the IPC descriptor to processes launched by this child.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(vm.create_error(ErrorKind::Error, "Failed to protect fork IPC descriptor", None));
    }
    socket.set_nonblocking(true)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Fork IPC setup failed: {e}"), None))?;
    let socket = tokio::net::UnixStream::from_std(socket)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Fork IPC setup failed: {e}"), None))?;
    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let handle = host.alloc_handle(false);
    let connected = Rc::new(Cell::new(true));
    let pending_sends = Rc::new(Cell::new(0usize));
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    vm.set(process, "connected", vm.bool(true))?;

    let send_tx = tx.clone();
    let send_connected = connected.clone();
    let send_pending = pending_sends.clone();
    let send_host = host.clone();
    vm.set_method(process, "send", 1, move |vm, _, args| {
        let callback = args.last().filter(|v| v.is_function()).copied();
        if !send_connected.get() {
            if let Some(cb) = callback {
                let error = vm.create_error(ErrorKind::Error, "IPC channel is closed", Some("ERR_IPC_CHANNEL_CLOSED"));
                let _ = vm.call(cb, vm.undefined(), &[error]);
            }
            return Ok(vm.bool(false));
        }
        let value = args.first().copied().unwrap_or_else(JsValue::undefined);
        let frame = encode_message(vm, value, mode)?;
        send_pending.set(send_pending.get() + 1);
        send_host.set_handle_ref(handle, true);
        let _ = send_tx.send(Some(frame));
        if let Some(cb) = callback {
            let _ = vm.call(cb, vm.undefined(), &[vm.null()]);
        }
        Ok(vm.bool(true))
    })?;

    let disconnect_tx = tx.clone();
    let disconnect_connected = connected.clone();
    vm.set_method(process, "disconnect", 0, move |vm, this, _| {
        let _ = disconnect_tx.send(None);
        signal_disconnect(vm, this, &disconnect_connected);
        Ok(vm.undefined())
    })?;

    for method in ["on", "addListener", "once", "prependListener", "prependOnceListener"] {
        let original = vm.get(process, method)?.root();
        let listener_host = host.clone();
        vm.set_method(process, method, 2, move |vm, this, args| {
            let result = vm.call(original.value(), this, args)?;
            if args.first().and_then(|v| v.as_string()).as_deref() == Some("message") {
                listener_host.set_handle_ref(handle, true);
            }
            Ok(result)
        })?;
    }
    for method in ["off", "removeListener", "removeAllListeners"] {
        let original = vm.get(process, method)?.root();
        let listener_host = host.clone();
        let listener_pending = pending_sends.clone();
        vm.set_method(process, method, 2, move |vm, this, args| {
            let result = vm.call(original.value(), this, args)?;
            if listener_pending.get() == 0 && !has_message_listeners(vm, this) {
                listener_host.set_handle_ref(handle, false);
            }
            Ok(result)
        })?;
    }

    let vm_c = vm.clone();
    let process_root = process.root();
    let task_host = host.clone();
    host.spawn_local(Box::pin(async move {
        let (mut reader, mut writer) = tokio::io::split(socket);
        let read_vm = vm_c.clone();
        let read_process = process_root.clone();
        let read_host = task_host.clone();
        let read_pending = pending_sends.clone();
        let read_future = async move {
            let mut pending = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let Ok(n) = reader.read(&mut chunk).await else { break };
                if n == 0 { break; }
                pending.extend_from_slice(&chunk[..n]);
                let Ok(frames) = take_frames(&read_vm, &mut pending) else { break };
                for frame in frames {
                    let Ok(message) = decode_message(&read_vm, &frame) else { break };
                    let _ = emit_native_event(&read_vm, read_process.value(), "message", &[message]);
                    if read_pending.get() == 0 && !has_message_listeners(&read_vm, read_process.value()) {
                        read_host.set_handle_ref(handle, false);
                    }
                    read_vm.drain_microtasks();
                }
            }
        };
        let write_vm = vm_c.clone();
        let write_process = process_root.clone();
        let write_host = task_host.clone();
        let write_future = async move {
            while let Some(Some(frame)) = rx.recv().await {
                if writer.write_all(&frame).await.is_err() { break; }
                pending_sends.set(pending_sends.get().saturating_sub(1));
                if pending_sends.get() == 0 && !has_message_listeners(&write_vm, write_process.value()) {
                    write_host.set_handle_ref(handle, false);
                }
            }
            let _ = writer.shutdown().await;
        };
        tokio::select! {
            _ = read_future => {}
            _ = write_future => {}
        }
        signal_disconnect(&vm_c, process_root.value(), &connected);
        task_host.release_handle(handle);
        vm_c.drain_microtasks();
    }));
    Ok(())
}
