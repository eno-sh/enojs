use crate::events::{attach_emitter_methods, emit_native_event};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm, ValueKind};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::mpsc;

static NEXT_CLUSTER_ID: AtomicU64 = AtomicU64::new(1);

fn find_eno_exe() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if exe.file_name().and_then(|n| n.to_str()) == Some("eno") {
            return exe.to_string_lossy().into_owned();
        }
    }
    let debug = std::path::Path::new("target/debug/eno");
    if debug.exists() {
        return debug.to_string_lossy().into_owned();
    }
    "eno".to_string()
}

pub fn register_cluster(vm: &JsVm) -> Result<JsValue, JsValue> {
    let cluster = vm.create_object();
    attach_emitter_methods(vm, cluster)?;

    let worker_id = std::env::var("ENO_CLUSTER_ID")
        .ok()
        .and_then(|s| s.parse::<i32>().ok());
    let is_worker = std::env::var("ENO_CLUSTER_WORKER").is_ok();
    let is_primary = !is_worker;

    vm.set(cluster, "isPrimary", vm.bool(is_primary))?;
    vm.set(cluster, "isMaster", vm.bool(is_primary))?;
    vm.set(cluster, "isWorker", vm.bool(is_worker))?;
    vm.set(cluster, "SCHED_NONE", vm.int32(1))?;
    vm.set(cluster, "SCHED_RR", vm.int32(2))?;
    vm.set(cluster, "schedulingPolicy", vm.int32(2))?;

    let settings = vm.create_object();
    let default_exec = runtime_host(vm)
        .and_then(|h| h.cli_args().into_iter().next())
        .unwrap_or_default();
    vm.set_str(settings, "exec", &default_exec)?;
    vm.set(settings, "args", vm.create_array(&[]))?;
    vm.set(settings, "execArgv", vm.create_array(&[]))?;
    vm.set(settings, "silent", vm.bool(false))?;
    vm.set(cluster, "settings", settings)?;

    let workers = vm.create_object();
    vm.set(cluster, "workers", workers)?;

    let setup_fn = vm.create_function("setupPrimary", 1, |vm, this, args| {
        if let Some(&o) = args.first().filter(|v| v.is_object_like()) {
            let s = vm.get(this, "settings")?;
            for k in vm.keys(o)? {
                vm.set(s, &k, vm.get(o, &k)?)?;
            }
        }
        emit_native_event(vm, this, "setup", &[vm.get(this, "settings")?])?;
        Ok(vm.undefined())
    })?;
    vm.set(cluster, "setupPrimary", setup_fn)?;
    vm.set(cluster, "setupMaster", setup_fn)?;

    if is_worker {
        let id = worker_id.unwrap_or(1);
        let w = vm.create_object();
        attach_emitter_methods(vm, w)?;
        vm.set(w, "id", vm.int32(id))?;
        vm.set(w, "exitedAfterDisconnect", vm.bool(false))?;
        let proc_val = vm.get(vm.global(), "process").unwrap_or_else(|_| vm.create_object());
        vm.set(w, "process", proc_val)?;

        if let Ok(sock_path) = std::env::var("ENO_CLUSTER_SOCK") {
            let (tx_out, mut rx_out) = mpsc::unbounded_channel::<String>();
            let tx_w = tx_out.clone();
            vm.set_method(w, "send", 1, move |vm, _, args| {
                let msg = args.first().copied().unwrap_or_else(JsValue::undefined);
                let json = vm
                    .json_stringify(msg, JsValue::undefined(), JsValue::undefined())
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| "null".to_string());
                let _ = tx_w.send(json);
                Ok(vm.bool(true))
            })?;
            let tx_p = tx_out;
            vm.set_method(proc_val, "send", 1, move |vm, _, args| {
                let msg = args.first().copied().unwrap_or_else(JsValue::undefined);
                let json = vm
                    .json_stringify(msg, JsValue::undefined(), JsValue::undefined())
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| "null".to_string());
                let _ = tx_p.send(json);
                Ok(vm.bool(true))
            })?;

            if let Some(host) = runtime_host(vm) {
                let h_id = host.alloc_handle(false);
                let vm_c = vm.clone();
                let w_r = w.root();
                let p_r = proc_val.root();
                let host_c = host.clone();
                #[cfg(unix)]
                host.spawn_local(Box::pin(async move {
                    if let Ok(stream) = UnixStream::connect(&sock_path).await {
                        let (rd, mut wr) = tokio::io::split(stream);
                        let (wr_stop_tx, mut wr_stop_rx) = tokio::sync::oneshot::channel::<()>();
                        let writer = tokio::task::spawn_local(async move {
                            loop {
                                tokio::select! {
                                    biased;
                                    maybe = rx_out.recv() => match maybe {
                                        Some(msg) => {
                                            let line = format!("{msg}\n");
                                            if wr.write_all(line.as_bytes()).await.is_err() {
                                                break;
                                            }
                                        }
                                        None => break,
                                    },
                                    _ = &mut wr_stop_rx => {
                                        while let Ok(msg) = rx_out.try_recv() {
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
                            let _ = emit_native_event(&vm_c, p_r.value(), "message", &[parsed]);
                            let _ = emit_native_event(&vm_c, w_r.value(), "message", &[parsed]);
                            vm_c.drain_microtasks();
                        }
                        let _ = wr_stop_tx.send(());
                        let _ = writer.await;
                    }
                    host_c.release_handle(h_id);
                }));
            }
        }
        vm.set_method(w, "disconnect", 0, |vm, this, _| {
            emit_native_event(vm, this, "disconnect", &[])?;
            Ok(this)
        })?;
        vm.set_method(w, "kill", 0, |vm, _, args| {
            let _ = args;
            let _ = vm;
            std::process::exit(0);
        })?;
        vm.set(cluster, "worker", w)?;
        return Ok(cluster);
    }

    vm.set_method(cluster, "fork", 0, move |vm, this, args| {
        let s = vm.get(this, "settings")?;
        let exec = vm.get(s, "exec").ok().and_then(|v| v.as_string()).unwrap_or_default();
        if exec.is_empty() {
            return vm.throw_error("cluster.fork(): settings.exec is not set");
        }
        #[cfg(not(unix))]
        return Err(vm.create_error(ErrorKind::Error, "node:cluster IPC is only supported on Unix", None));
        #[cfg(unix)]
        {
        let wid = NEXT_CLUSTER_ID.fetch_add(1, Ordering::Relaxed);
        let sock_path = std::env::temp_dir().join(format!("eno-cluster-{}-{wid}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("cluster IPC failed: {e}"), None))?;

        let silent = vm.get(s, "silent").ok().is_some_and(|v| v.to_bool());
        let mut cmd = Command::new(find_eno_exe());
        cmd.arg(&exec);
        if let Ok(arr) = vm.get(s, "args") {
            if arr.kind() == ValueKind::Array {
                let len = vm.array_len(arr).unwrap_or(0);
                for i in 0..len {
                    if let Ok(v) = vm.get_index(arr, i as u32) {
                        if let Ok(str_arg) = vm.to_utf8(v) {
                            cmd.arg(str_arg);
                        }
                    }
                }
            }
        }
        cmd.env("ENO_CLUSTER_WORKER", "1");
        cmd.env("ENO_CLUSTER_ID", wid.to_string());
        cmd.env("ENO_CLUSTER_SOCK", sock_path.to_string_lossy().as_ref());
        if let Some(&env_obj) = args.first().filter(|v| v.is_object_like()) {
            for k in vm.keys(env_obj)? {
                if let Ok(v) = vm.get(env_obj, &k) {
                    if let Ok(sv) = vm.to_utf8(v) {
                        cmd.env(k, sv);
                    }
                }
            }
        }
        if silent {
            cmd.stdout(Stdio::piped());
            cmd.stderr(Stdio::piped());
        } else {
            cmd.stdout(Stdio::inherit());
            cmd.stderr(Stdio::inherit());
        }
        cmd.stdin(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("cluster.fork spawn failed: {e}"), None))?;

        let w = vm.create_object();
        attach_emitter_methods(vm, w)?;
        vm.set(w, "id", vm.int32(wid as i32))?;
        vm.set(w, "exitedAfterDisconnect", vm.bool(false))?;

        let dead = std::rc::Rc::new(std::cell::RefCell::new(false));
        let connected = std::rc::Rc::new(std::cell::RefCell::new(true));

        let d_c = dead.clone();
        vm.set_method(w, "isDead", 0, move |vm, _, _| Ok(vm.bool(*d_c.borrow())))?;
        let c_c = connected.clone();
        vm.set_method(w, "isConnected", 0, move |vm, _, _| Ok(vm.bool(*c_c.borrow())))?;

        let w_proc = vm.create_object();
        vm.set(w_proc, "pid", vm.int32(child.id().unwrap_or(0) as i32))?;
        vm.set(w, "process", w_proc)?;

        let (tx_out, mut rx_out) = mpsc::unbounded_channel::<Option<String>>();
        let tx_send = tx_out.clone();
        vm.set_method(w, "send", 1, move |vm, _, args| {
            let msg = args.first().copied().unwrap_or_else(JsValue::undefined);
            let json = vm
                .json_stringify(msg, JsValue::undefined(), JsValue::undefined())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_else(|| "null".to_string());
            let _ = tx_send.send(Some(json));
            Ok(vm.bool(true))
        })?;

        let workers_map = vm.get(this, "workers")?;
        vm.set(workers_map, &wid.to_string(), w)?;

        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let h_id = host.alloc_handle(true);
        let child_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(child)));
        let cc_kill = child_cell.clone();
        let dc_kill = dead.clone();
        vm.set_method(w, "kill", 0, move |vm, this, _| {
            let _ = vm.set(this, "exitedAfterDisconnect", vm.bool(true));
            if let Some(mut c) = cc_kill.borrow_mut().take() {
                let _ = c.start_kill();
            }
            *dc_kill.borrow_mut() = true;
            Ok(vm.undefined())
        })?;
        let c_disc = connected.clone();
        let tx_disc = tx_out;
        vm.set_method(w, "disconnect", 0, move |vm, this, _| {
            *c_disc.borrow_mut() = false;
            let _ = tx_disc.send(None);
            let _ = vm.set(this, "exitedAfterDisconnect", vm.bool(true));
            emit_native_event(vm, this, "disconnect", &[])?;
            Ok(this)
        })?;

        emit_native_event(vm, this, "fork", &[w])?;

        let vm_c = vm.clone();
        let host_c = host.clone();
        let cluster_r = this.root();
        let w_r = w.root();
        let dead_c = dead;
        let conn_c = connected;
        let wid_s = wid.to_string();

        host.spawn_local(Box::pin(async move {
            let accept_res = tokio::select! {
                acc = listener.accept() => Some(acc),
                _ = async {
                    loop {
                        let done = child_cell.borrow_mut().as_mut().and_then(|c| c.try_wait().ok().flatten());
                        if done.is_some() { break; }
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                } => None,
            };

            let _ = emit_native_event(&vm_c, w_r.value(), "online", &[]);
            let _ = emit_native_event(&vm_c, cluster_r.value(), "online", &[w_r.value()]);
            vm_c.drain_microtasks();

            if let Some(Ok((sock, _))) = accept_res {
                let (rd, mut wr) = tokio::io::split(sock);
                let (wr_stop_tx, mut wr_stop_rx) = tokio::sync::oneshot::channel::<()>();
                let writer = tokio::task::spawn_local(async move {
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
                    let _ = emit_native_event(
                        &vm_c,
                        cluster_r.value(),
                        "message",
                        &[w_r.value(), parsed],
                    );
                    vm_c.drain_microtasks();
                }
                let _ = wr_stop_tx.send(());
                let _ = writer.await;
            }

            let code = if let Some(mut c) = child_cell.borrow_mut().take() {
                c.wait().await.ok().and_then(|s| s.code()).unwrap_or(0)
            } else {
                0
            };
            *dead_c.borrow_mut() = true;
            *conn_c.borrow_mut() = false;
            if let Ok(wmap) = vm_c.get(cluster_r.value(), "workers") {
                let _ = vm_c.set(wmap, &wid_s, vm_c.undefined());
            }
            let _ = std::fs::remove_file(&sock_path);
            host_c.release_handle(h_id);
            let _ = emit_native_event(&vm_c, w_r.value(), "exit", &[vm_c.int32(code), vm_c.null()]);
            let _ = emit_native_event(
                &vm_c,
                cluster_r.value(),
                "exit",
                &[w_r.value(), vm_c.int32(code), vm_c.null()],
            );
            vm_c.drain_microtasks();
        }));

        Ok(w)
        }
    })?;

    vm.set_method(cluster, "disconnect", 0, |vm, this, args| {
        if let Ok(wmap) = vm.get(this, "workers") {
            for k in vm.keys(wmap).unwrap_or_default() {
                if let Ok(w) = vm.get(wmap, &k) {
                    if w.is_object_like() {
                        if let Ok(d_fn) = vm.get(w, "disconnect") {
                            let _ = vm.call(d_fn, w, &[]);
                        }
                    }
                }
            }
        }
        if let Some(cb) = args.first().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, this, &[]);
        }
        Ok(vm.undefined())
    })?;

    Ok(cluster)
}
