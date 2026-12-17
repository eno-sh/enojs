use crate::events::{attach_emitter_methods, emit_native_event};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::mpsc;

static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static ENV_DATA: RefCell<HashMap<String, String>> = RefCell::new({
        if let Ok(raw) = std::env::var("ENO_WORKER_ENV_DATA") {
            serde_json::from_str::<HashMap<String, String>>(&raw).unwrap_or_default()
        } else {
            HashMap::new()
        }
    });
    static BROADCAST_SUBS: RefCell<HashMap<String, Vec<(u64, JsRoot)>>> = RefCell::new(HashMap::new());
}

static NEXT_BC_ID: AtomicU64 = AtomicU64::new(1);

struct LocalPortQueue {
    queue: VecDeque<String>,
    closed: bool,
    peer_port: Option<JsRoot>,
    self_port: Option<JsRoot>,
}

fn find_eno_executable() -> String {
    if let Ok(exe) = std::env::current_exe() {
        let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "eno" {
            return exe.to_string_lossy().into_owned();
        }
    }
    let debug_bin = std::path::Path::new("target/debug/eno");
    if debug_bin.exists() {
        return debug_bin.to_string_lossy().into_owned();
    }
    "eno".to_string()
}

fn ensure_worker_constructors(vm: &JsVm) -> Result<(JsValue, JsValue, JsValue), JsValue> {
    let g = vm.global();
    if let (Ok(mc), Ok(mp), Ok(bc)) = (
        vm.get(g, "MessageChannel"),
        vm.get(g, "MessagePort"),
        vm.get(g, "BroadcastChannel"),
    ) {
        if mc.is_function() && mp.is_function() && bc.is_function() {
            return Ok((mc, mp, bc));
        }
    }

    let mc_ctor = vm.create_constructor("MessageChannel", 0, |vm, this, _| {
        create_message_channel(vm, Some(this))
    })?;
    let mp_ctor = vm.create_constructor("MessagePort", 0, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        Ok(this)
    })?;
    if let (Ok(mp_proto), Ok(et_ctor)) = (vm.get(mp_ctor, "prototype"), vm.get(g, "EventTarget")) {
        if let Ok(et_proto) = vm.get(et_ctor, "prototype") {
            let _ = vm.set_prototype(mp_proto, et_proto);
        }
    }
    let bc_ctor = vm.create_constructor("BroadcastChannel", 1, |vm, this, args| {
        create_broadcast_channel(vm, this, args)
    })?;

    vm.set(g, "MessageChannel", mc_ctor)?;
    vm.set(g, "MessagePort", mp_ctor)?;
    vm.set(g, "BroadcastChannel", bc_ctor)?;

    Ok((mc_ctor, mp_ctor, bc_ctor))
}

/// Installs Web/Node messaging globals (`MessageChannel`, `MessagePort`, `BroadcastChannel`,
/// `MessageEvent`, `CloseEvent`, `ErrorEvent`) on `globalThis`.
pub fn install_worker_globals(vm: &JsVm) -> Result<(), JsValue> {
    ensure_worker_constructors(vm)?;
    vm.eval_script(
        r#"
(function(g) {
  const BaseEvent = typeof g.Event === "function" ? g.Event : class Event {
    constructor(type, init = {}) {
      this.type = String(type);
      this.bubbles = Boolean(init?.bubbles);
      this.cancelable = Boolean(init?.cancelable);
      this.composed = Boolean(init?.composed);
      this.defaultPrevented = false;
    }
    preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
    stopPropagation() {}
    stopImmediatePropagation() {}
  };
  if (typeof g.MessageEvent !== "function") {
    g.MessageEvent = class MessageEvent extends BaseEvent {
      constructor(type, init = {}) {
        super(type, init);
        this.data = init?.data ?? null;
        this.origin = init?.origin != null ? String(init.origin) : "";
        this.lastEventId = init?.lastEventId != null ? String(init.lastEventId) : "";
        this.source = init?.source ?? null;
        this.ports = Array.isArray(init?.ports) ? init.ports : [];
      }
    };
  }
  if (typeof g.CloseEvent !== "function") {
    g.CloseEvent = class CloseEvent extends BaseEvent {
      constructor(type, init = {}) {
        super(type, init);
        this.wasClean = Boolean(init?.wasClean);
        this.code = Number(init?.code ?? 0);
        this.reason = init?.reason != null ? String(init.reason) : "";
      }
    };
  }
  if (typeof g.ErrorEvent !== "function") {
    g.ErrorEvent = class ErrorEvent extends BaseEvent {
      constructor(type, init = {}) {
        super(type, init);
        this.message = init?.message != null ? String(init.message) : "";
        this.filename = init?.filename != null ? String(init.filename) : "";
        this.lineno = Number(init?.lineno ?? 0);
        this.colno = Number(init?.colno ?? 0);
        this.error = init?.error ?? null;
      }
    };
  }
})(globalThis)
"#,
        "<worker_events>",
    )?;
    Ok(())
}

fn build_local_port(
    vm: &JsVm,
    my_queue: Rc<RefCell<LocalPortQueue>>,
    other_queue: Rc<RefCell<LocalPortQueue>>,
) -> Result<JsValue, JsValue> {
    let port = vm.create_object();
    if let Ok((_, mp_ctor, _)) = ensure_worker_constructors(vm) {
        if let Ok(proto) = vm.get(mp_ctor, "prototype") {
            let _ = vm.set_prototype(port, proto);
        }
    }
    attach_emitter_methods(vm, port)?;
    my_queue.borrow_mut().self_port = Some(port.root());

    let oq_post = other_queue.clone();
    let mq_self = my_queue.clone();
    vm.set_method(port, "postMessage", 1, move |vm, _, args| {
        if mq_self.borrow().closed || oq_post.borrow().closed {
            return Ok(vm.undefined());
        }
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let json = vm
            .json_stringify(val, JsValue::undefined(), JsValue::undefined())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "null".to_string());
        oq_post.borrow_mut().queue.push_back(json);

        let peer_root = oq_post.borrow().self_port.clone();
        let oq_deliver = oq_post.clone();
        if let (Some(peer_r), Some(host)) = (peer_root, runtime_host(vm)) {
            host.post_task(Box::new(move |vm| {
                let next_msg = {
                    let mut q = oq_deliver.borrow_mut();
                    if q.closed {
                        None
                    } else {
                        q.queue.pop_front()
                    }
                };
                if let Some(payload) = next_msg {
                    let has_listeners = vm
                        .get(peer_r.value(), "listenerCount")
                        .ok()
                        .and_then(|f| vm.call(f, peer_r.value(), &[vm.string("message")]).ok())
                        .and_then(|n| n.as_f64())
                        .unwrap_or(0.0)
                        > 0.0;
                    if has_listeners {
                        let parsed = vm.json_parse(&payload).unwrap_or_else(|_| vm.string(&payload));
                        let _ = emit_native_event(vm, peer_r.value(), "message", &[parsed]);
                        vm.drain_microtasks();
                    } else {
                        // Keep queued for receiveMessageOnPort if no listener attached
                        oq_deliver.borrow_mut().queue.push_front(payload);
                    }
                }
            }));
        }
        Ok(vm.undefined())
    })?;

    let mq_rx = my_queue.clone();
    vm.set_method(port, "__enoTakeQueued", 0, move |vm, _, _| {
        let item = mq_rx.borrow_mut().queue.pop_front();
        match item {
            Some(payload) => {
                let msg = vm.json_parse(&payload).unwrap_or_else(|_| vm.string(&payload));
                let wrap = vm.create_object();
                vm.set(wrap, "message", msg)?;
                Ok(wrap)
            }
            None => Ok(vm.undefined()),
        }
    })?;

    let mq_close = my_queue.clone();
    let oq_close = other_queue;
    vm.set_method(port, "close", 0, move |vm, this, args| {
        mq_close.borrow_mut().closed = true;
        if let Some(peer) = mq_close.borrow().peer_port.clone() {
            let _ = emit_native_event(vm, peer.value(), "close", &[]);
        }
        let _ = oq_close;
        if let Some(cb) = args.first().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, this, &[]);
        }
        emit_native_event(vm, this, "close", &[])?;
        Ok(vm.undefined())
    })?;

    vm.set_method(port, "start", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(port, "ref", 0, |_, this, _| Ok(this))?;
    vm.set_method(port, "unref", 0, |_, this, _| Ok(this))?;

    Ok(port)
}

fn create_message_channel(vm: &JsVm, this_opt: Option<JsValue>) -> Result<JsValue, JsValue> {
    let q1 = Rc::new(RefCell::new(LocalPortQueue {
        queue: VecDeque::new(),
        closed: false,
        peer_port: None,
        self_port: None,
    }));
    let q2 = Rc::new(RefCell::new(LocalPortQueue {
        queue: VecDeque::new(),
        closed: false,
        peer_port: None,
        self_port: None,
    }));

    let p1 = build_local_port(vm, q1.clone(), q2.clone())?;
    let p2 = build_local_port(vm, q2.clone(), q1.clone())?;
    q1.borrow_mut().peer_port = Some(p2.root());
    q2.borrow_mut().peer_port = Some(p1.root());

    let ch = this_opt.unwrap_or_else(|| vm.create_object());
    vm.set(ch, "port1", p1)?;
    vm.set(ch, "port2", p2)?;
    Ok(ch)
}

fn create_broadcast_channel(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let name = args
        .first()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "default".to_string());
    let id = NEXT_BC_ID.fetch_add(1, Ordering::Relaxed);
    vm.set_str(this, "name", &name)?;
    attach_emitter_methods(vm, this)?;

    BROADCAST_SUBS.with(|map| {
        map.borrow_mut().entry(name.clone()).or_default().push((id, this.root()));
    });

    let name_post = name.clone();
    vm.set_method(this, "postMessage", 1, move |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let json = vm
            .json_stringify(val, JsValue::undefined(), JsValue::undefined())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "null".to_string());
        let peers: Vec<JsRoot> = BROADCAST_SUBS.with(|map| {
            map.borrow()
                .get(&name_post)
                .map(|v| {
                    v.iter()
                        .filter(|(pid, _)| *pid != id)
                        .map(|(_, r)| r.clone())
                        .collect()
                })
                .unwrap_or_default()
        });
        if let Some(host) = runtime_host(vm) {
            host.post_task(Box::new(move |vm| {
                for peer in peers {
                    let parsed = vm.json_parse(&json).unwrap_or_else(|_| vm.undefined());
                    let ev = vm.create_object();
                    let _ = vm.set(ev, "data", parsed);
                    let _ = emit_native_event(vm, peer.value(), "message", &[ev.clone()]);
                    if let Ok(handler) = vm.get(peer.value(), "onmessage") {
                        if handler.is_function() {
                            let _ = vm.call(handler, peer.value(), &[ev]);
                        }
                    }
                }
                vm.drain_microtasks();
            }));
        }
        Ok(vm.undefined())
    })?;

    let name_close = name;
    vm.set_method(this, "close", 0, move |vm, _, _| {
        BROADCAST_SUBS.with(|map| {
            if let Some(list) = map.borrow_mut().get_mut(&name_close) {
                list.retain(|(pid, _)| *pid != id);
            }
        });
        Ok(vm.undefined())
    })?;

    Ok(this)
}

fn looks_like_esm(code: &str) -> bool {
    code.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with("import ") || t.starts_with("import{") || t.starts_with("export ")
    })
}

fn spawn_worker(vm: &JsVm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let Some(target) = args.first().and_then(|v| v.as_string()) else {
        return vm.throw_type_error("Worker requires a filename or script string");
    };
    let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
    let eval_mode = opts.is_object_like()
        && vm
            .get(opts, "eval")
            .ok()
            .is_some_and(|v| v.to_bool());
    let capture_stdout = opts.is_object_like()
        && vm
            .get(opts, "stdout")
            .ok()
            .is_some_and(|v| v.to_bool());
    let capture_stderr = opts.is_object_like()
        && vm
            .get(opts, "stderr")
            .ok()
            .is_some_and(|v| v.to_bool());

    let worker_data_json = if opts.is_object_like() {
        vm.get(opts, "workerData")
            .ok()
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.json_stringify(v, JsValue::undefined(), JsValue::undefined()).ok())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "undefined".to_string())
    } else {
        "undefined".to_string()
    };

    #[cfg(not(unix))]
    return Err(vm.create_error(ErrorKind::Error, "worker_threads IPC is only supported on Unix", None));
    #[cfg(unix)]
    {
    let worker_id = NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed);
    let sock_path = std::env::temp_dir().join(format!("eno-wt-{}-{worker_id}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Worker IPC bind failed: {e}"), None))?;

    attach_emitter_methods(vm, this)?;
    vm.set(this, "threadId", vm.int32(worker_id as i32))?;

    let exe = find_eno_executable();
    let mut cmd = Command::new(&exe);
    if eval_mode {
        if looks_like_esm(&target) {
            cmd.arg("-m");
        }
        cmd.arg("-e").arg(&target);
    } else {
        cmd.arg(&target);
        if opts.is_object_like() {
            if let Ok(argv_val) = vm.get(opts, "argv") {
                if argv_val.kind() == ValueKind::Array {
                    let len = vm.array_len(argv_val).unwrap_or(0);
                    for i in 0..len {
                        if let Ok(item) = vm.get_index(argv_val, i as u32) {
                            if let Ok(s) = vm.to_utf8(item) {
                                cmd.arg(s);
                            }
                        }
                    }
                }
            }
        }
    }

    cmd.env("ENO_WORKER_ID", worker_id.to_string());
    cmd.env("ENO_WORKER_SOCK", sock_path.to_string_lossy().as_ref());
    cmd.env("ENO_WORKER_DATA", &worker_data_json);
    let env_data_json = ENV_DATA.with(|m| serde_json::to_string(&*m.borrow()).unwrap_or_default());
    cmd.env("ENO_WORKER_ENV_DATA", &env_data_json);

    if opts.is_object_like() {
        if let Ok(env_val) = vm.get(opts, "env") {
            if env_val.is_object_like() {
                for k in vm.keys(env_val).unwrap_or_default() {
                    if let Ok(v) = vm.get(env_val, &k) {
                        if let Ok(s) = vm.to_utf8(v) {
                            cmd.env(k, s);
                        }
                    }
                }
            }
        }
    }

    cmd.stdin(Stdio::null());
    cmd.stdout(if capture_stdout { Stdio::piped() } else { Stdio::inherit() });
    cmd.stderr(if capture_stderr { Stdio::piped() } else { Stdio::inherit() });

    let mut child = cmd
        .spawn()
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Worker spawn failed: {e}"), None))?;

    if capture_stdout {
        if let Some(c_out) = child.stdout.take() {
            let s = crate::stream_net_http::create_readable_stream(vm)?;
            vm.set(this, "stdout", s)?;
            let sr = s.root();
            let vm_c = vm.clone();
            if let Some(host) = runtime_host(vm) {
                host.spawn_local(Box::pin(async move {
                    use tokio::io::AsyncReadExt;
                    let mut r = c_out;
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = r.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if let Ok(b) = crate::stream_net_http::make_buffer(&vm_c, &buf[..n]) {
                            if let Ok(push_fn) = vm_c.get(sr.value(), "push") {
                                let _ = vm_c.call(push_fn, sr.value(), &[b]);
                            }
                        }
                        vm_c.drain_microtasks();
                    }
                    if let Ok(push_fn) = vm_c.get(sr.value(), "push") {
                        let _ = vm_c.call(push_fn, sr.value(), &[vm_c.null()]);
                    }
                }));
            }
        }
    } else {
        vm.set(this, "stdout", vm.null())?;
    }

    if capture_stderr {
        if let Some(c_err) = child.stderr.take() {
            let s = crate::stream_net_http::create_readable_stream(vm)?;
            vm.set(this, "stderr", s)?;
            let sr = s.root();
            let vm_c = vm.clone();
            if let Some(host) = runtime_host(vm) {
                host.spawn_local(Box::pin(async move {
                    use tokio::io::AsyncReadExt;
                    let mut r = c_err;
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = r.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if let Ok(b) = crate::stream_net_http::make_buffer(&vm_c, &buf[..n]) {
                            if let Ok(push_fn) = vm_c.get(sr.value(), "push") {
                                let _ = vm_c.call(push_fn, sr.value(), &[b]);
                            }
                        }
                        vm_c.drain_microtasks();
                    }
                    if let Ok(push_fn) = vm_c.get(sr.value(), "push") {
                        let _ = vm_c.call(push_fn, sr.value(), &[vm_c.null()]);
                    }
                }));
            }
        }
    } else {
        vm.set(this, "stderr", vm.null())?;
    }

    let (tx_out, mut rx_out) = mpsc::unbounded_channel::<Option<String>>();
    let tx_post = tx_out.clone();
    vm.set_method(this, "postMessage", 1, move |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let json = vm
            .json_stringify(val, JsValue::undefined(), JsValue::undefined())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "null".to_string());
        let _ = tx_post.send(Some(json));
        Ok(vm.undefined())
    })?;

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let handle_id = host.alloc_handle(true);

    let child_cell = Rc::new(RefCell::new(Some(child)));
    let cc_term = child_cell.clone();
    let tx_term = tx_out;
    vm.set_method(this, "terminate", 0, move |vm, _, _| {
        let _ = tx_term.send(None);
        let cap = vm.create_promise()?;
        let promise = cap.promise();
        if let Some(mut c) = cc_term.borrow_mut().take() {
            let vm_c = vm.clone();
            if let Some(host) = runtime_host(vm) {
                host.spawn_local(Box::pin(async move {
                    let _ = c.kill().await;
                    let code = c.wait().await.ok().and_then(|s| s.code()).unwrap_or(1);
                    let _ = cap.resolve(&vm_c, vm_c.int32(code));
                    vm_c.drain_microtasks();
                }));
            }
        } else {
            let _ = cap.resolve(vm, vm.int32(0));
        }
        Ok(promise)
    })?;

    let h_ref = host.clone();
    vm.set_method(this, "ref", 0, move |_, this, _| {
        h_ref.set_handle_ref(handle_id, true);
        Ok(this)
    })?;
    let h_unref = host.clone();
    vm.set_method(this, "unref", 0, move |_, this, _| {
        h_unref.set_handle_ref(handle_id, false);
        Ok(this)
    })?;

    let vm_c = vm.clone();
    let host_c = host.clone();
    let w_r = this.root();
    let sp_cleanup = sock_path.clone();

    host.spawn_local(Box::pin(async move {
        // Race worker IPC accept with process exit in case worker never uses parentPort
        let accept_res = tokio::select! {
            acc = listener.accept() => Some(acc),
            _ = async {
                loop {
                    let done = child_cell.borrow_mut().as_mut().and_then(|c| c.try_wait().ok().flatten());
                    if done.is_some() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            } => None,
        };

        if let Some(Ok((sock, _))) = accept_res {
            let _ = emit_native_event(&vm_c, w_r.value(), "online", &[]);
            vm_c.drain_microtasks();

            let (rd, mut wr) = tokio::io::split(sock);
            let (wr_stop_tx, mut wr_stop_rx) = tokio::sync::oneshot::channel::<()>();
            let writer_task = tokio::task::spawn_local(async move {
                loop {
                    tokio::select! {
                        biased;
                        maybe = rx_out.recv() => match maybe {
                            Some(Some(msg)) => {
                                let line = format!("{msg}\n");
                                if wr.write_all(line.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            Some(None) | None => break,
                        },
                        _ = &mut wr_stop_rx => {
                            while let Ok(Some(msg)) = rx_out.try_recv() {
                                let line = format!("{msg}\n");
                                if wr.write_all(line.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            break;
                        }
                    }
                }
                let _ = wr.shutdown().await;
            });

            let mut lines = BufReader::new(rd).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.is_empty() {
                    continue;
                }
                let parsed = vm_c.json_parse(&line).unwrap_or_else(|_| vm_c.string(&line));
                let _ = emit_native_event(&vm_c, w_r.value(), "message", &[parsed]);
                vm_c.drain_microtasks();
            }
            let _ = wr_stop_tx.send(());
            let _ = writer_task.await;
        }

        let code = if let Some(mut c) = child_cell.borrow_mut().take() {
            c.wait().await.ok().and_then(|s| s.code()).unwrap_or(0)
        } else {
            0
        };
        let _ = std::fs::remove_file(&sp_cleanup);
        host_c.release_handle(handle_id);
        let _ = emit_native_event(&vm_c, w_r.value(), "exit", &[vm_c.int32(code)]);
        vm_c.drain_microtasks();
    }));

    Ok(this)
    }
}

fn listener_count_msg(vm: &JsVm, target: JsValue) -> usize {
    vm.get(target, "listenerCount")
        .ok()
        .and_then(|f| vm.call(f, target, &[vm.string("message")]).ok())
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as usize
}

fn setup_worker_parent_port(vm: &JsVm, sock_path: &str) -> Result<JsValue, JsValue> {
    let port = vm.create_object();
    attach_emitter_methods(vm, port)?;

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let handle_id = host.alloc_handle(false);
    let closed_flag = Rc::new(RefCell::new(false));
    let pending_sends = Rc::new(std::cell::Cell::new(0usize));
    let (close_tx, mut close_rx) = tokio::sync::watch::channel(false);

    let (tx_out, mut rx_out) = mpsc::unbounded_channel::<Option<String>>();
    let tx_post = tx_out.clone();
    let cf_post = closed_flag.clone();
    let ps_post = pending_sends.clone();
    let h_post = host.clone();
    vm.set_method(port, "postMessage", 1, move |vm, _, args| {
        if *cf_post.borrow() {
            return Ok(vm.undefined());
        }
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let json = vm
            .json_stringify(val, JsValue::undefined(), JsValue::undefined())
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "null".to_string());
        ps_post.set(ps_post.get() + 1);
        h_post.set_handle_ref(handle_id, true);
        let _ = tx_post.send(Some(json));
        Ok(vm.undefined())
    })?;

    let cf_close = closed_flag.clone();
    let tx_close = tx_out.clone();
    let ps_close = pending_sends.clone();
    let h_close = host.clone();
    vm.set_method(port, "close", 0, move |vm, this, _| {
        if !*cf_close.borrow() {
            *cf_close.borrow_mut() = true;
            let _ = tx_close.send(None);
            let _ = close_tx.send(true);
            if ps_close.get() == 0 {
                h_close.set_handle_ref(handle_id, false);
            }
            emit_native_event(vm, this, "close", &[])?;
        }
        Ok(vm.undefined())
    })?;

    let h_ref = host.clone();
    vm.set_method(port, "ref", 0, move |_, this, _| {
        h_ref.set_handle_ref(handle_id, true);
        Ok(this)
    })?;
    let h_unref = host.clone();
    vm.set_method(port, "unref", 0, move |_, this, _| {
        h_unref.set_handle_ref(handle_id, false);
        Ok(this)
    })?;

    // Ref only when 'message' listener is registered
    let orig_on = vm.get(port, "on")?.root();
    let h_on = host.clone();
    vm.set_method(port, "on", 2, move |vm, this, args| {
        if args.first().and_then(|v| v.as_string()).as_deref() == Some("message") {
            h_on.set_handle_ref(handle_id, true);
        }
        vm.call(orig_on.value(), this, args)
    })?;

    let path = sock_path.to_string();
    let vm_c = vm.clone();
    let host_c = host.clone();
    let port_r = port.root();
    let ps_w = pending_sends.clone();
    let cf_w = closed_flag.clone();
    let h_w = host.clone();
    let vm_w = vm.clone();
    let port_w = port_r.clone();
    #[cfg(unix)]
    host.spawn_local(Box::pin(async move {
        let Ok(stream) = UnixStream::connect(&path).await else {
            host_c.release_handle(handle_id);
            return;
        };
        let (rd, mut wr) = tokio::io::split(stream);
        let writer = tokio::task::spawn_local(async move {
            while let Some(item) = rx_out.recv().await {
                match item {
                    Some(msg) => {
                        let line = format!("{msg}\n");
                        if wr.write_all(line.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = wr.flush().await;
                        let rem = ps_w.get().saturating_sub(1);
                        ps_w.set(rem);
                        if rem == 0 && !*cf_w.borrow() {
                            let has_l = listener_count_msg(&vm_w, port_w.value()) > 0;
                            h_w.set_handle_ref(handle_id, has_l);
                        }
                    }
                    None => break,
                }
            }
            let _ = wr.shutdown().await;
        });

        let mut lines = BufReader::new(rd).lines();
        loop {
            if *closed_flag.borrow() {
                break;
            }
            tokio::select! {
                _ = close_rx.changed() => {
                    if *close_rx.borrow() {
                        break;
                    }
                }
                res = lines.next_line() => match res {
                    Ok(Some(line)) if !line.is_empty() => {
                        let parsed = vm_c.json_parse(&line).unwrap_or_else(|_| vm_c.string(&line));
                        let _ = emit_native_event(&vm_c, port_r.value(), "message", &[parsed]);
                        if !*closed_flag.borrow() && pending_sends.get() == 0 {
                            let has_l = listener_count_msg(&vm_c, port_r.value()) > 0;
                            host_c.set_handle_ref(handle_id, has_l);
                        }
                        vm_c.drain_microtasks();
                    }
                    Ok(Some(_)) => continue,
                    _ => break,
                }
            }
        }
        let _ = tx_out.send(None);
        drop(tx_out);
        let _ = writer.await;
        host_c.release_handle(handle_id);
    }));

    Ok(port)
}

pub fn register_worker_threads(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let worker_id = std::env::var("ENO_WORKER_ID")
        .ok()
        .and_then(|s| s.parse::<i32>().ok());
    let sock_path = std::env::var("ENO_WORKER_SOCK").ok();

    let is_main = worker_id.is_none();
    vm.set(obj, "isMainThread", vm.bool(is_main))?;
    vm.set(obj, "threadId", vm.int32(worker_id.unwrap_or(0)))?;

    if let Some(path) = sock_path {
        let wd = std::env::var("ENO_WORKER_DATA").unwrap_or_else(|_| "undefined".to_string());
        let wd_val = if wd == "undefined" {
            vm.undefined()
        } else {
            vm.json_parse(&wd).unwrap_or_else(|_| vm.string(&wd))
        };
        vm.set(obj, "workerData", wd_val)?;
        let pp = setup_worker_parent_port(vm, &path)?;
        vm.set(obj, "parentPort", pp)?;
    } else {
        vm.set(obj, "workerData", vm.null())?;
        vm.set(obj, "parentPort", vm.null())?;
    }

    let share_env = vm.eval_script("Symbol.for('nodejs.worker_threads.SHARE_ENV')", "<wt_sym>")?;
    vm.set(obj, "SHARE_ENV", share_env)?;
    vm.set(obj, "resourceLimits", vm.create_object())?;

    let worker_ctor = vm.create_constructor("Worker", 1, |vm, this, args| spawn_worker(vm, this, args))?;
    vm.set(obj, "Worker", worker_ctor)?;

    let (mc_ctor, mp_ctor, bc_ctor) = ensure_worker_constructors(vm)?;
    vm.set(obj, "MessageChannel", mc_ctor)?;
    vm.set(obj, "MessagePort", mp_ctor)?;
    vm.set(obj, "BroadcastChannel", bc_ctor)?;

    vm.set_method(obj, "receiveMessageOnPort", 1, |vm, _, args| {
        let Some(&port) = args.first() else {
            return Ok(vm.undefined());
        };
        if let Ok(take_fn) = vm.get(port, "__enoTakeQueued") {
            if take_fn.is_function() {
                return vm.call(take_fn, port, &[]);
            }
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "setEnvironmentData", 2, |vm, _, args| {
        let k = vm.to_utf8(args[0])?;
        let val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if val.is_undefined() {
            ENV_DATA.with(|m| m.borrow_mut().remove(&k));
        } else {
            let json = vm
                .json_stringify(val, JsValue::undefined(), JsValue::undefined())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| "null".to_string());
            ENV_DATA.with(|m| m.borrow_mut().insert(k, json));
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "getEnvironmentData", 1, |vm, _, args| {
        let k = vm.to_utf8(args[0])?;
        let found = ENV_DATA.with(|m| m.borrow().get(&k).cloned());
        match found {
            Some(json) => vm.json_parse(&json),
            None => Ok(vm.undefined()),
        }
    })?;

    vm.set_method(obj, "markAsUntransferable", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "markAsUncloneable", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(obj, "moveMessagePortToContext", 2, |_, _, args| {
        Ok(args.first().copied().unwrap_or_else(JsValue::undefined))
    })?;

    Ok(obj)
}
