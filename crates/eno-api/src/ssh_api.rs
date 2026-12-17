use bytes::Bytes;
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::{
    HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key,
    load_secret_key,
};
use russh::server::{Auth, Msg, Server as _, Session as ServerSession, VerifiedPublicKey};
use russh::{Channel, ChannelId, ChannelMsg, Disconnect, Pty, client, server};
use russh_sftp::client::SftpSession;
use std::cell::RefCell;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

pub(crate) fn spawn_api_promise<F, Fut>(
    vm: &JsVm,
    host: &Rc<dyn eno_ext::RuntimeHost>,
    fut: Fut,
) -> Result<JsValue, JsValue>
where
    Fut: std::future::Future<Output = Result<F, String>> + 'static,
    F: FnOnce(&JsVm) -> Result<JsValue, JsValue> + 'static,
{
    spawn_promise(vm, host, async move {
        fut.await
            .map(|f| Box::new(f) as Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>)
            .map_err(|msg| (None, msg))
    })
}

pub(crate) struct SshClientHandler {
    expected_fp: Option<String>,
    strict: bool,
    seen_fp: Arc<Mutex<Option<String>>>,
}

#[derive(Clone)]
pub(crate) struct SftpServerCfg {
    pub root_dir: PathBuf,
    pub read_only: bool,
}

#[derive(Clone)]
pub(crate) struct SshConnectOpts {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_path: Option<String>,
    pub passphrase: Option<String>,
    pub expected_fp: Option<String>,
    pub strict: bool,
    pub keepalive_ms: Option<Duration>,
    pub timeout_secs: u64,
}

pub(crate) fn parse_ssh_connect_opts(
    vm: &JsVm,
    opts: JsValue,
    ctx_name: &str,
) -> Result<SshConnectOpts, JsValue> {
    if !opts.is_object_like() {
        return vm.throw_type_error(&format!("{ctx_name}(options) requires an options object"));
    }
    let get_opt_s = |k: &str| {
        vm.get(opts, k)
            .ok()
            .filter(|v| !v.is_nullish())
            .and_then(|v| vm.to_utf8(v).ok())
    };
    let host = get_opt_s("host").unwrap_or_else(|| "127.0.0.1".to_string());
    let port = vm
        .get(opts, "port")
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(22.0) as u16;
    let username = get_opt_s("username")
        .or_else(|| get_opt_s("user"))
        .unwrap_or_else(|| "root".to_string());
    let password = get_opt_s("password");
    let private_key = get_opt_s("privateKey");
    let private_key_path = get_opt_s("privateKeyPath").or_else(|| get_opt_s("keyPath"));
    let passphrase = get_opt_s("passphrase");
    let expected_fp = get_opt_s("expectedFingerprint").or_else(|| get_opt_s("fingerprint"));
    let strict = vm
        .get(opts, "strictHostKeyChecking")
        .ok()
        .is_some_and(|v| v.to_bool());
    let keepalive_ms = vm
        .get(opts, "keepaliveIntervalMs")
        .ok()
        .and_then(|v| v.as_f64())
        .map(|ms| Duration::from_millis(ms.max(0.0) as u64));
    let timeout_secs = vm
        .get(opts, "timeoutSecs")
        .ok()
        .and_then(|v| v.as_f64())
        .map(|s| s.max(1.0) as u64)
        .unwrap_or(30);

    Ok(SshConnectOpts {
        host,
        port,
        username,
        password,
        private_key,
        private_key_path,
        passphrase,
        expected_fp,
        strict,
        keepalive_ms,
        timeout_secs,
    })
}

pub(crate) async fn connect_ssh_handle(
    params: SshConnectOpts,
) -> Result<(client::Handle<SshClientHandler>, Option<String>), String> {
    let mut cfg = client::Config::default();
    cfg.keepalive_interval = params.keepalive_ms;
    let cfg = Arc::new(cfg);
    let seen_fp = Arc::new(Mutex::new(None));
    let handler = SshClientHandler {
        expected_fp: params.expected_fp,
        strict: params.strict,
        seen_fp: seen_fp.clone(),
    };

    let addr = format!("{}:{}", params.host, params.port);
    let mut session = client::connect(cfg, addr, handler)
        .await
        .map_err(|e| format!("SSH connect failed: {e}"))?;

    if let Some(ref pem) = params.private_key {
        let kp = decode_secret_key(pem, params.passphrase.as_deref())
            .map_err(|e| format!("Failed parsing privateKey: {e}"))?;
        let hash_alg = session
            .best_supported_rsa_hash()
            .await
            .map_err(|e| e.to_string())?
            .flatten();
        let auth_res = session
            .authenticate_publickey(
                &params.username,
                PrivateKeyWithHashAlg::new(Arc::new(kp), hash_alg),
            )
            .await
            .map_err(|e| format!("SSH publickey auth failed: {e}"))?;
        if !auth_res.success() {
            return Err("SSH publickey authentication rejected".to_string());
        }
    } else if let Some(ref kp_path) = params.private_key_path {
        let kp = load_secret_key(kp_path, params.passphrase.as_deref())
            .map_err(|e| format!("Failed loading privateKeyPath '{kp_path}': {e}"))?;
        let hash_alg = session
            .best_supported_rsa_hash()
            .await
            .map_err(|e| e.to_string())?
            .flatten();
        let auth_res = session
            .authenticate_publickey(
                &params.username,
                PrivateKeyWithHashAlg::new(Arc::new(kp), hash_alg),
            )
            .await
            .map_err(|e| format!("SSH publickey auth failed: {e}"))?;
        if !auth_res.success() {
            return Err("SSH publickey authentication rejected".to_string());
        }
    } else if let Some(ref pw) = params.password {
        let auth_res = session
            .authenticate_password(&params.username, pw)
            .await
            .map_err(|e| format!("SSH password auth failed: {e}"))?;
        if !auth_res.success() {
            return Err("SSH password authentication rejected".to_string());
        }
    } else {
        return Err("SSH connect requires password, privateKey, or privateKeyPath".to_string());
    }

    let fp = seen_fp.lock().ok().and_then(|g| g.clone());
    Ok((session, fp))
}

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fp = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                key.fingerprint(HashAlg::Sha256).to_string()
            }
            PublicKeyOrCertificate::Certificate(cert) => {
                cert.public_key().fingerprint(HashAlg::Sha256).to_string()
            }
        };
        if let Ok(mut guard) = self.seen_fp.lock() {
            *guard = Some(fp.clone());
        }
        if let Some(ref exp) = self.expected_fp {
            return Ok(exp == &fp);
        }
        if self.strict && self.expected_fp.is_none() {
            // Strict checking without expectedFingerprint rejects unknown host keys
            return Ok(false);
        }
        Ok(true)
    }
}

enum ChannelWriteCmd {
    Data(Vec<u8>),
    Exec(String, oneshot::Sender<Result<(), String>>),
    Shell(oneshot::Sender<Result<(), String>>),
    Pty(u32, u32, String, oneshot::Sender<Result<(), String>>),
    Resize(u32, u32, oneshot::Sender<Result<(), String>>),
    Eof(oneshot::Sender<Result<(), String>>),
    Close(oneshot::Sender<Result<(), String>>),
}

fn attach_simple_emitter(vm: &JsVm, obj: JsValue) -> Result<(), JsValue> {
    let listeners: Rc<RefCell<HashMap<String, Vec<JsRoot>>>> =
        Rc::new(RefCell::new(HashMap::new()));

    let l_on = listeners.clone();
    vm.set_method(obj, "on", 2, move |vm, this, args| {
        let ev = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let cb = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if cb.is_function() {
            l_on.borrow_mut().entry(ev).or_default().push(cb.root());
        }
        Ok(this)
    })?;

    let l_emit = listeners;
    vm.set_method(obj, "__emit", 1, move |vm, this, args| {
        let ev = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let cbs = l_emit
            .borrow()
            .get(&ev)
            .cloned()
            .unwrap_or_default();
        let rest = if args.len() > 1 { &args[1..] } else { &[] };
        for cb in cbs {
            let _ = vm.call(cb.value(), this, rest);
        }
        Ok(vm.bool(true))
    })?;
    Ok(())
}

fn emit_channel_event(vm: &JsVm, obj: JsValue, ev: &str, args: &[JsValue]) {
    if let Ok(f) = vm.get(obj, "__emit") {
        let mut full = Vec::with_capacity(args.len() + 1);
        full.push(vm.string(ev));
        full.extend_from_slice(args);
        let _ = vm.call(f, obj, &full);
    }
}

fn wrap_js_channel(
    vm: &JsVm,
    host: &Rc<dyn eno_ext::RuntimeHost>,
    mut chan: Channel<client::Msg>,
) -> Result<JsValue, JsValue> {
    let ch_obj = vm.create_object();
    attach_simple_emitter(vm, ch_obj)?;

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ChannelWriteCmd>();

    let tx_write = cmd_tx.clone();
    vm.set_method(ch_obj, "write", 1, move |vm, _, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::undefined);
        let bytes = if let Some(b) = vm.extract_bytes(val) {
            b
        } else {
            vm.to_utf8(val)?.into_bytes()
        };
        let _ = tx_write.send(ChannelWriteCmd::Data(bytes));
        Ok(vm.bool(true))
    })?;

    let tx_exec = cmd_tx.clone();
    let host_ex = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    vm.set_method(ch_obj, "exec", 1, move |vm, _, args| {
        let cmd = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_exec.send(ChannelWriteCmd::Exec(cmd, done_tx));
        spawn_api_promise(vm, &host_ex, async move {
            done_rx
                .await
                .map_err(|_| "SSH channel closed".to_string())??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let tx_shell = cmd_tx.clone();
    let host_sh = host.clone();
    vm.set_method(ch_obj, "requestShell", 0, move |vm, _, _| {
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_shell.send(ChannelWriteCmd::Shell(done_tx));
        spawn_api_promise(vm, &host_sh, async move {
            done_rx
                .await
                .map_err(|_| "SSH channel closed".to_string())??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let tx_pty = cmd_tx.clone();
    let host_pty = host.clone();
    vm.set_method(ch_obj, "requestPty", 0, move |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let cols = opts
            .is_object_like()
            .then(|| vm.get(opts, "cols").ok().and_then(|v| v.as_f64()))
            .flatten()
            .unwrap_or(80.0) as u32;
        let rows = opts
            .is_object_like()
            .then(|| vm.get(opts, "rows").ok().and_then(|v| v.as_f64()))
            .flatten()
            .unwrap_or(24.0) as u32;
        let term = opts
            .is_object_like()
            .then(|| vm.get(opts, "term").ok().and_then(|v| v.as_string()))
            .flatten()
            .unwrap_or_else(|| "xterm-256color".to_string());
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_pty.send(ChannelWriteCmd::Pty(cols, rows, term, done_tx));
        spawn_api_promise(vm, &host_pty, async move {
            done_rx
                .await
                .map_err(|_| "SSH channel closed".to_string())??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let tx_res = cmd_tx.clone();
    let host_res = host.clone();
    vm.set_method(ch_obj, "resize", 2, move |vm, _, args| {
        let cols = args.first().and_then(|v| v.as_f64()).unwrap_or(80.0) as u32;
        let rows = args.get(1).and_then(|v| v.as_f64()).unwrap_or(24.0) as u32;
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_res.send(ChannelWriteCmd::Resize(cols, rows, done_tx));
        spawn_api_promise(vm, &host_res, async move {
            done_rx
                .await
                .map_err(|_| "SSH channel closed".to_string())??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let tx_eof = cmd_tx.clone();
    let host_eof = host.clone();
    vm.set_method(ch_obj, "eof", 0, move |vm, _, _| {
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_eof.send(ChannelWriteCmd::Eof(done_tx));
        spawn_api_promise(vm, &host_eof, async move {
            done_rx
                .await
                .map_err(|_| "SSH channel closed".to_string())??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let tx_close = cmd_tx;
    let host_cl = host.clone();
    vm.set_method(ch_obj, "close", 0, move |vm, _, _| {
        let (done_tx, done_rx) = oneshot::channel();
        let _ = tx_close.send(ChannelWriteCmd::Close(done_tx));
        spawn_api_promise(vm, &host_cl, async move {
            let _ = done_rx.await;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let vm_c = vm.clone();
    let ch_r = ch_obj.root();
    let host_c = host.clone();
    let h_id = host.alloc_handle(false);
    host.spawn_local(Box::pin(async move {
        loop {
            tokio::select! {
                maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                    Some(ChannelWriteCmd::Data(d)) => {
                        let _ = chan.data_bytes(Bytes::from(d)).await;
                    }
                    Some(ChannelWriteCmd::Exec(c, tx)) => {
                        let r = chan.exec(true, c).await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                    }
                    Some(ChannelWriteCmd::Shell(tx)) => {
                        let r = chan.request_shell(true).await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                    }
                    Some(ChannelWriteCmd::Pty(cols, rows, term, tx)) => {
                        let r = chan.request_pty(true, &term, cols, rows, 0, 0, &[] as &[(Pty, u32)]).await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                    }
                    Some(ChannelWriteCmd::Resize(cols, rows, tx)) => {
                        let r = chan.window_change(cols, rows, 0, 0).await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                    }
                    Some(ChannelWriteCmd::Eof(tx)) => {
                        let r = chan.eof().await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                    }
                    Some(ChannelWriteCmd::Close(tx)) => {
                        let r = chan.close().await.map_err(|e| e.to_string());
                        let _ = tx.send(r);
                        break;
                    }
                    None => break,
                },
                msg_opt = chan.wait() => match msg_opt {
                    Some(ChannelMsg::Data { data }) => {
                        if let Ok(arr) = vm_c.create_uint8_array(&data) {
                            emit_channel_event(&vm_c, ch_r.value(), "data", &[arr]);
                            vm_c.drain_microtasks();
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        if let Ok(arr) = vm_c.create_uint8_array(&data) {
                            let ev = if ext == 1 { "stderr" } else { "extendedData" };
                            emit_channel_event(&vm_c, ch_r.value(), ev, &[arr]);
                            vm_c.drain_microtasks();
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        emit_channel_event(&vm_c, ch_r.value(), "exit", &[vm_c.number(f64::from(exit_status))]);
                        vm_c.drain_microtasks();
                    }
                    Some(ChannelMsg::Eof) => {
                        emit_channel_event(&vm_c, ch_r.value(), "eof", &[]);
                        vm_c.drain_microtasks();
                    }
                    Some(ChannelMsg::Close) | None => {
                        emit_channel_event(&vm_c, ch_r.value(), "close", &[]);
                        vm_c.drain_microtasks();
                        break;
                    }
                    _ => {}
                }
            }
        }
        host_c.release_handle(h_id);
    }));

    Ok(ch_obj)
}

fn build_client_object(
    vm: &JsVm,
    session: client::Handle<SshClientHandler>,
    fingerprint: Option<String>,
) -> Result<JsValue, JsValue> {
    let cli = vm.create_object();
    let sess = Rc::new(RefCell::new(Some(session)));

    vm.set(
        cli,
        "hostFingerprint",
        fingerprint
            .as_deref()
            .map_or_else(|| vm.null(), |s| vm.string(s)),
    )?;

    // client.exec(command, opts?) -> Promise<{ stdout, stderr, stdoutBytes, stderrBytes, code, signal }>
    let s_exec = sess.clone();
    vm.set_method(cli, "exec", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let command = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let stdin_bytes: Option<Vec<u8>> = opts
            .is_object_like()
            .then(|| vm.get(opts, "input").ok())
            .flatten()
            .filter(|v| !v.is_nullish())
            .and_then(|v| {
                vm.extract_bytes(v)
                    .or_else(|| vm.to_utf8(v).ok().map(String::into_bytes))
            });

        let sess_ref = s_exec.clone();
        spawn_api_promise(vm, &host, async move {
            let mut channel = {
                let borrow = sess_ref.borrow();
                let handle = borrow
                    .as_ref()
                    .ok_or_else(|| "SSH session is closed".to_string())?;
                handle
                    .channel_open_session()
                    .await
                    .map_err(|e| format!("SSH open channel failed: {e}"))?
            };

            channel
                .exec(true, command)
                .await
                .map_err(|e| format!("SSH exec failed: {e}"))?;

            if let Some(input) = stdin_bytes {
                channel
                    .data_bytes(Bytes::from(input))
                    .await
                    .map_err(|e| format!("SSH write stdin failed: {e}"))?;
                let _ = channel.eof().await;
            }

            let mut stdout_buf = Vec::new();
            let mut stderr_buf = Vec::new();
            let mut exit_code: Option<u32> = None;
            let mut signal_name: Option<String> = None;

            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => stdout_buf.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, ext } => {
                        if ext == 1 {
                            stderr_buf.extend_from_slice(&data);
                        }
                    }
                    ChannelMsg::ExitStatus { exit_status } => exit_code = Some(exit_status),
                    ChannelMsg::ExitSignal { signal_name: sig, .. } => {
                        signal_name = Some(format!("{sig:?}"));
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }

            let stdout_str = String::from_utf8_lossy(&stdout_buf).into_owned();
            let stderr_str = String::from_utf8_lossy(&stderr_buf).into_owned();
            let code_val = exit_code.unwrap_or(0);

            Ok(move |vm: &JsVm| {
                let res = vm.create_object();
                vm.set_str(res, "stdout", &stdout_str)?;
                vm.set_str(res, "stderr", &stderr_str)?;
                vm.set(res, "stdoutBytes", vm.create_uint8_array(&stdout_buf)?)?;
                vm.set(res, "stderrBytes", vm.create_uint8_array(&stderr_buf)?)?;
                vm.set(res, "code", vm.number(f64::from(code_val)))?;
                vm.set(
                    res,
                    "signal",
                    signal_name
                        .as_deref()
                        .map_or_else(|| vm.null(), |s| vm.string(s)),
                )?;
                Ok(res)
            })
        })
    })?;

    // client.openChannel() / client.shell(opts?) -> Promise<SshChannel>
    let s_ch = sess.clone();
    vm.set_method(cli, "openChannel", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sess_ref = s_ch.clone();
        let host_ch = host.clone();
        spawn_api_promise(vm, &host, async move {
            let chan = {
                let borrow = sess_ref.borrow();
                let handle = borrow
                    .as_ref()
                    .ok_or_else(|| "SSH session is closed".to_string())?;
                handle
                    .channel_open_session()
                    .await
                    .map_err(|e| format!("SSH channel_open_session failed: {e}"))?
            };
            Ok(move |vm: &JsVm| wrap_js_channel(vm, &host_ch, chan))
        })
    })?;

    let s_fwd = sess.clone();
    vm.set_method(cli, "forwardOut", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let remote_host = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let remote_port = args.get(1).and_then(|v| v.as_f64()).unwrap_or(80.0) as u32;
        let orig_host = args
            .get(2)
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let orig_port = args.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;

        let sess_ref = s_fwd.clone();
        let host_fwd = host.clone();
        spawn_api_promise(vm, &host, async move {
            let chan = {
                let borrow = sess_ref.borrow();
                let handle = borrow
                    .as_ref()
                    .ok_or_else(|| "SSH session is closed".to_string())?;
                handle
                    .channel_open_direct_tcpip(remote_host, remote_port, orig_host, orig_port)
                    .await
                    .map_err(|e| format!("SSH direct-tcpip failed: {e}"))?
            };
            Ok(move |vm: &JsVm| wrap_js_channel(vm, &host_fwd, chan))
        })
    })?;

    let s_sftp = sess.clone();
    vm.set_method(cli, "sftp", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let sess_ref = s_sftp.clone();
        let host_fp_val = fingerprint.clone();
        spawn_api_promise(vm, &host, async move {
            let chan = {
                let borrow = sess_ref.borrow();
                let handle = borrow
                    .as_ref()
                    .ok_or_else(|| "SSH session is closed".to_string())?;
                handle
                    .channel_open_session()
                    .await
                    .map_err(|e| format!("SSH open channel for sftp failed: {e}"))?
            };
            chan.request_subsystem(true, "sftp")
                .await
                .map_err(|e| format!("SFTP subsystem request failed: {e}"))?;
            let sftp = SftpSession::new(chan.into_stream())
                .await
                .map_err(|e| format!("SFTP init failed: {e}"))?;
            Ok(move |vm: &JsVm| {
                crate::sftp_api::build_sftp_client_object(vm, sftp, None, host_fp_val)
            })
        })
    })?;

    let s_close = sess;
    vm.set_method(cli, "close", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let taken = s_close.borrow_mut().take();
        spawn_api_promise(vm, &host, async move {
            if let Some(handle) = taken {
                let _ = handle
                    .disconnect(Disconnect::ByApplication, "", "en")
                    .await;
            }
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let disconnect_fn = vm.get(cli, "close")?;
    vm.set(cli, "disconnect", disconnect_fn)?;

    Ok(cli)
}

// ---- Programmable SSH server backed by russh::server ----

struct ServerExecReq {
    command: String,
    reply: oneshot::Sender<(Vec<u8>, Vec<u8>, u32)>,
}

#[derive(Clone)]
struct ServerAuthCfg {
    username: Option<String>,
    password: Option<String>,
    authorized_keys: Vec<String>,
    allow_all_keys: bool,
}

#[derive(Clone)]
struct EnoSshServer {
    auth: ServerAuthCfg,
    exec_tx: mpsc::UnboundedSender<ServerExecReq>,
    sftp_cfg: Option<SftpServerCfg>,
    pending_channels: Arc<AsyncMutex<HashMap<ChannelId, Channel<Msg>>>>,
    sftp_channels: Arc<AsyncMutex<std::collections::HashSet<ChannelId>>>,
}

impl server::Server for EnoSshServer {
    type Handler = Self;

    fn new_client(&mut self, _peer_addr: Option<SocketAddr>) -> Self {
        Self {
            auth: self.auth.clone(),
            exec_tx: self.exec_tx.clone(),
            sftp_cfg: self.sftp_cfg.clone(),
            pending_channels: Arc::new(AsyncMutex::new(HashMap::new())),
            sftp_channels: Arc::new(AsyncMutex::new(std::collections::HashSet::new())),
        }
    }

    fn handle_session_error(&mut self, _error: <Self::Handler as server::Handler>::Error) {}
}

impl server::Handler for EnoSshServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let user_ok = self.auth.username.as_deref().is_none_or(|u| u == user);
        let pass_ok = self.auth.password.as_deref().is_some_and(|p| p == password);
        if user_ok && pass_ok {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let user_ok = self.auth.username.as_deref().is_none_or(|u| u == user);
        if !user_ok {
            return Ok(Auth::reject());
        }
        if self.auth.allow_all_keys {
            return Ok(Auth::Accept);
        }
        let fp = key.public_key.fingerprint(HashAlg::Sha256).to_string();
        if let Ok(openssh) = key.public_key.to_openssh() {
            if self
                .auth
                .authorized_keys
                .iter()
                .any(|k| k.trim() == openssh.trim() || k.trim() == fp)
            {
                return Ok(Auth::Accept);
            }
        }
        Ok(Auth::reject())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        if self.sftp_cfg.is_some() {
            self.pending_channels.lock().await.insert(channel.id(), channel);
        }
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        if name == "sftp" {
            if let Some(cfg) = self.sftp_cfg.clone() {
                let channel = self.pending_channels.lock().await.remove(&channel_id);
                if let Some(ch) = channel {
                    self.sftp_channels.lock().await.insert(channel_id);
                    let _ = session.channel_success(channel_id);
                    tokio::spawn(crate::sftp_api::serve_sftp_channel(ch, cfg));
                    return Ok(());
                }
            }
        }
        let _ = session.channel_failure(channel_id);
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.pending_channels.lock().await.remove(&channel);
        self.sftp_channels.lock().await.remove(&channel);
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.pending_channels.lock().await.remove(&channel);
        let command = String::from_utf8_lossy(data).into_owned();
        let (tx, rx) = oneshot::channel();
        if self.exec_tx.send(ServerExecReq { command, reply: tx }).is_err() {
            let _ = session.channel_failure(channel);
            return Ok(());
        }
        let (stdout, stderr, code) = rx.await.unwrap_or_else(|_| (Vec::new(), Vec::new(), 1));
        let _ = session.channel_success(channel);
        if !stdout.is_empty() {
            let _ = session.data(channel, Bytes::from(stdout));
        }
        if !stderr.is_empty() {
            let _ = session.extended_data(channel, 1, Bytes::from(stderr));
        }
        let _ = session.exit_status_request(channel, code);
        let _ = session.eof(channel);
        let _ = session.close(channel);
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        if self.sftp_channels.lock().await.contains(&channel) {
            return Ok(());
        }
        let _ = session.data(channel, Bytes::copy_from_slice(data));
        Ok(())
    }
}

pub(crate) fn generate_ed25519_keypair() -> Result<PrivateKey, String> {
    let mut seed = [0u8; 32];
    openssl::rand::rand_bytes(&mut seed).map_err(|e| format!("rand_bytes failed: {e}"))?;
    let kp = Ed25519Keypair::from_seed(&seed);
    Ok(PrivateKey::from(kp))
}

pub(crate) fn create_ssh_server_with_defaults(
    vm: &JsVm,
    opts: JsValue,
    on_exec_arg: Option<JsValue>,
    default_sftp_cfg: Option<SftpServerCfg>,
) -> Result<JsValue, JsValue> {
    let host_rt = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let mut on_exec_cb: Option<JsRoot> = on_exec_arg.filter(|v| v.is_function()).map(|v| v.root());
    if on_exec_cb.is_none() && opts.is_object_like() {
        if let Ok(f) = vm.get(opts, "onExec") {
            if f.is_function() {
                on_exec_cb = Some(f.root());
            }
        }
    }

    let get_opt_s = |k: &str| {
        opts.is_object_like()
            .then(|| vm.get(opts, k).ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok())
    };
    let username = get_opt_s("username");
    let password = get_opt_s("password");
    let allow_all_keys = opts
        .is_object_like()
        .then(|| vm.get(opts, "allowAllKeys").ok().is_some_and(|v| v.to_bool()))
        .unwrap_or(false);
    let mut authorized_keys = Vec::new();
    if opts.is_object_like() {
        if let Ok(arr) = vm.get(opts, "authorizedKeys") {
            if arr.kind() == eno_js::ValueKind::Array {
                for i in 0..vm.array_len(arr).unwrap_or(0) {
                    if let Ok(s) = vm.to_utf8(vm.get_index(arr, i as u32)?) {
                        authorized_keys.push(s);
                    }
                }
            }
        }
    }

    let mut sftp_cfg = default_sftp_cfg;
    if let Some(root_str) = get_opt_s("sftpRoot").or_else(|| get_opt_s("rootDir")) {
        let ro = opts
            .is_object_like()
            .then(|| vm.get(opts, "readOnly").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        sftp_cfg = Some(SftpServerCfg {
            root_dir: PathBuf::from(root_str),
            read_only: ro,
        });
    } else if opts.is_object_like() {
        if let Ok(sftp_val) = vm.get(opts, "sftp") {
            if sftp_val.is_object_like() {
                let root_str = vm
                    .get(sftp_val, "rootDir")
                    .ok()
                    .filter(|v| !v.is_nullish())
                    .and_then(|v| vm.to_utf8(v).ok())
                    .unwrap_or_else(|| ".".to_string());
                let ro = vm
                    .get(sftp_val, "readOnly")
                    .ok()
                    .is_some_and(|v| v.to_bool());
                sftp_cfg = Some(SftpServerCfg {
                    root_dir: PathBuf::from(root_str),
                    read_only: ro,
                });
            } else if sftp_val.to_bool() {
                sftp_cfg = Some(SftpServerCfg {
                    root_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                    read_only: false,
                });
            }
        }
    }
    if let Some(ref mut cfg) = sftp_cfg {
        std::fs::create_dir_all(&cfg.root_dir).map_err(|e| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Failed preparing SFTP root '{}': {e}", cfg.root_dir.display()),
                None,
            )
        })?;
        if let Ok(canon) = std::fs::canonicalize(&cfg.root_dir) {
            cfg.root_dir = canon;
        }
    }

    let host_key = if let Some(pem) = get_opt_s("hostKey") {
        decode_secret_key(&pem, None)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Invalid hostKey: {e}"), None))?
    } else {
        generate_ed25519_keypair()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?
    };
    let host_fp = host_key.fingerprint(HashAlg::Sha256).to_string();

    let srv_obj = vm.create_object();
    vm.set_str(srv_obj, "fingerprint", &host_fp)?;

    let shutdown_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
    let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    let addr_cell: Rc<RefCell<Option<(String, u16)>>> = Rc::new(RefCell::new(None));

    let sc_l = shutdown_cell.clone();
    let hc_l = handle_cell.clone();
    let ac_l = addr_cell.clone();
    let auth_cfg = ServerAuthCfg {
        username,
        password,
        authorized_keys,
        allow_all_keys,
    };
    let host_listen = host_rt.clone();

    vm.set_method(srv_obj, "listen", 0, move |vm, _, args| {
        let port = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as u16;
        let bind_host = args
            .get(1)
            .filter(|v| !v.is_undefined())
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_else(|| "127.0.0.1".to_string());

        let std_listener = std::net::TcpListener::bind((bind_host.as_str(), port))
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("SSH bind failed: {e}"), None))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let local = std_listener
            .local_addr()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let bound_ip = local.ip().to_string();
        let bound_port = local.port();
        *ac_l.borrow_mut() = Some((bound_ip.clone(), bound_port));

        let listener = TcpListener::from_std(std_listener)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

        let (exec_tx, mut exec_rx) = mpsc::unbounded_channel::<ServerExecReq>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        *sc_l.borrow_mut() = Some(stop_tx);
        let h_id = host_listen.alloc_handle(true);
        *hc_l.borrow_mut() = Some(h_id);

        let cfg = Arc::new(server::Config {
            inactivity_timeout: Some(Duration::from_secs(300)),
            auth_rejection_time: Duration::from_millis(50),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            keys: vec![host_key.clone()],
            ..Default::default()
        });
        let mut srv_handler = EnoSshServer {
            auth: auth_cfg.clone(),
            exec_tx,
            sftp_cfg: sftp_cfg.clone(),
            pending_channels: Arc::new(AsyncMutex::new(HashMap::new())),
            sftp_channels: Arc::new(AsyncMutex::new(std::collections::HashSet::new())),
        };

        let vm_c = vm.clone();
        let host_c = host_listen.clone();
        let cb_opt = on_exec_cb.clone();
        let hc_done = hc_l.clone();
        host_listen.spawn_local(Box::pin(async move {
            let server_fut = srv_handler.run_on_socket(cfg, &listener);
            let srv_handle = server_fut.handle();
            tokio::pin!(server_fut);

            loop {
                tokio::select! {
                    biased;
                    _ = &mut stop_rx => {
                        srv_handle.shutdown("Server closing".to_string());
                        break;
                    }
                    Some(req) = exec_rx.recv() => {
                        let (out_bytes, err_bytes, code) = if let Some(ref cb) = cb_opt {
                            let cmd_js = vm_c.string(&req.command);
                            match vm_c.call(cb.value(), vm_c.undefined(), &[cmd_js]) {
                                Ok(res_val) if res_val.is_object_like() => {
                                    let o = vm_c.get(res_val, "stdout").ok().and_then(|v| vm_c.to_utf8(v).ok()).unwrap_or_default();
                                    let e = vm_c.get(res_val, "stderr").ok().and_then(|v| vm_c.to_utf8(v).ok()).unwrap_or_default();
                                    let c = vm_c.get(res_val, "code").ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
                                    (o.into_bytes(), e.into_bytes(), c)
                                }
                                Ok(res_val) => {
                                    let o = vm_c.to_utf8(res_val).unwrap_or_default();
                                    (o.into_bytes(), Vec::new(), 0)
                                }
                                Err(err_val) => {
                                    let msg = vm_c.format_error(err_val);
                                    (Vec::new(), msg.into_bytes(), 1)
                                }
                            }
                        } else {
                            (format!("exec: {}\n", req.command).into_bytes(), Vec::new(), 0)
                        };
                        vm_c.drain_microtasks();
                        let _ = req.reply.send((out_bytes, err_bytes, code));
                    }
                    _ = &mut server_fut => break,
                }
            }
            if let Some(id) = hc_done.borrow_mut().take() {
                host_c.release_handle(id);
            }
        }));

        let out = vm.create_object();
        vm.set_str(out, "host", &bound_ip)?;
        vm.set(out, "port", vm.number(f64::from(bound_port)))?;
        vm.set_str(out, "fingerprint", &host_fp)?;
        Ok(out)
    })?;

    let ac_addr = addr_cell;
    vm.set_method(srv_obj, "address", 0, move |vm, _, _| {
        let borrow = ac_addr.borrow();
        let Some((ref h, p)) = *borrow else {
            return Ok(vm.null());
        };
        let o = vm.create_object();
        vm.set_str(o, "address", h)?;
        vm.set(o, "port", vm.number(f64::from(p)))?;
        Ok(o)
    })?;

    let sc_close = shutdown_cell;
    let hc_close = handle_cell;
    vm.set_method(srv_obj, "close", 0, move |vm, _, _| {
        if let Some(tx) = sc_close.borrow_mut().take() {
            let _ = tx.send(());
        }
        if let (Some(id), Some(host)) = (hc_close.borrow_mut().take(), runtime_host(vm)) {
            host.release_handle(id);
        }
        Ok(vm.undefined())
    })?;

    Ok(srv_obj)
}

pub fn register_eno_ssh(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // keygen() -> { algorithm, publicKey, privateKey, fingerprint }
    vm.set_method(obj, "keygen", 0, |vm, _, _| {
        let key = generate_ed25519_keypair()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?;
        let priv_openssh = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let pub_openssh = key
            .public_key()
            .to_openssh()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let fp = key.fingerprint(HashAlg::Sha256).to_string();

        let res = vm.create_object();
        vm.set_str(res, "algorithm", "ssh-ed25519")?;
        vm.set_str(res, "publicKey", &pub_openssh)?;
        vm.set_str(res, "privateKey", &priv_openssh)?;
        vm.set_str(res, "fingerprint", &fp)?;
        Ok(res)
    })?;

    // connect(options) -> Promise<SshClient>
    vm.set_method(obj, "connect", 1, |vm, _, args| {
        let host_rt = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let params = parse_ssh_connect_opts(vm, opts, "ssh.connect")?;

        spawn_api_promise(vm, &host_rt, async move {
            let (session, fp) = connect_ssh_handle(params).await?;
            Ok(move |vm: &JsVm| build_client_object(vm, session, fp))
        })
    })?;

    // createServer(options, onExec) -> SSH server backed by russh::server
    vm.set_method(obj, "createServer", 1, |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let on_exec = args.get(1).copied();
        create_ssh_server_with_defaults(vm, opts, on_exec, None)
    })?;

    Ok(obj)
}
