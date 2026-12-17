use crate::events::{attach_emitter_methods, emit_native_event};
use crate::stream_net_http::{attach_duplex_io, to_chunk_bytes};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use openssl::pkey::PKey;
use openssl::ssl::{Ssl, SslAcceptor, SslConnector, SslMethod, SslVerifyMode};
use openssl::x509::X509;
use openssl::x509::store::X509StoreBuilder;
use std::cell::RefCell;
use std::rc::Rc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_openssl::SslStream;

#[derive(Clone, Default)]
pub(crate) struct TlsConfigOpts {
    pub key_pem: Option<Vec<u8>>,
    pub cert_pem: Option<Vec<u8>>,
    pub ca_pem: Vec<Vec<u8>>,
    pub servername: Option<String>,
    pub reject_unauthorized: bool,
    pub request_cert: bool,
    pub alpn_protocols: Vec<String>,
}

fn read_pem_field(vm: &JsVm, obj: JsValue, key: &str) -> Option<Vec<u8>> {
    let v = vm.get(obj, key).ok()?;
    if v.is_undefined() || v.is_null() {
        return None;
    }
    if let Some(bytes) = vm.extract_bytes(v) {
        return Some(bytes);
    }
    to_chunk_bytes(vm, v, None).ok()
}

pub(crate) fn parse_tls_opts(vm: &JsVm, opts: JsValue) -> TlsConfigOpts {
    let mut out = TlsConfigOpts {
        reject_unauthorized: true,
        ..Default::default()
    };
    if !opts.is_object_like() {
        return out;
    }
    out.key_pem = read_pem_field(vm, opts, "key");
    out.cert_pem = read_pem_field(vm, opts, "cert");
    if let Ok(ca) = vm.get(opts, "ca") {
        if ca.kind() == eno_js::ValueKind::Array {
            let len = vm.array_len(ca).unwrap_or(0);
            for i in 0..len {
                if let Ok(elem) = vm.get_index(ca, i as u32) {
                    if let Ok(b) = to_chunk_bytes(vm, elem, None) {
                        out.ca_pem.push(b);
                    }
                }
            }
        } else if !ca.is_undefined() && !ca.is_null() {
            if let Ok(b) = to_chunk_bytes(vm, ca, None) {
                out.ca_pem.push(b);
            }
        }
    }
    out.servername = vm
        .get(opts, "servername")
        .ok()
        .and_then(|v| v.as_string());
    if let Ok(v) = vm.get(opts, "rejectUnauthorized") {
        if !v.is_undefined() {
            out.reject_unauthorized = v.to_bool();
        }
    }
    if let Ok(v) = vm.get(opts, "requestCert") {
        if !v.is_undefined() {
            out.request_cert = v.to_bool();
        }
    }
    if let Ok(arr) = vm.get(opts, "ALPNProtocols") {
        if arr.kind() == eno_js::ValueKind::Array {
            let len = vm.array_len(arr).unwrap_or(0);
            for i in 0..len {
                if let Ok(v) = vm.get_index(arr, i as u32) {
                    if let Some(s) = v.as_string() {
                        out.alpn_protocols.push(s);
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn build_ssl_acceptor(cfg: &TlsConfigOpts) -> Result<SslAcceptor, String> {
    let mut builder =
        SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server()).map_err(|e| e.to_string())?;
    if let Some(cert_bytes) = &cfg.cert_pem {
        let certs = X509::stack_from_pem(cert_bytes).map_err(|e| format!("cert PEM: {e}"))?;
        if let Some(leaf) = certs.first() {
            builder
                .set_certificate(leaf)
                .map_err(|e| format!("set_certificate: {e}"))?;
        }
        for chain_cert in certs.iter().skip(1) {
            builder
                .add_extra_chain_cert(chain_cert.clone())
                .map_err(|e| format!("add_extra_chain_cert: {e}"))?;
        }
    }
    if let Some(key_bytes) = &cfg.key_pem {
        let pkey = PKey::private_key_from_pem(key_bytes).map_err(|e| format!("key PEM: {e}"))?;
        builder
            .set_private_key(&pkey)
            .map_err(|e| format!("set_private_key: {e}"))?;
    }
    if !cfg.alpn_protocols.is_empty() {
        let protos = cfg.alpn_protocols.clone();
        builder.set_alpn_select_callback(move |_, client_protos| {
            let mut idx = 0usize;
            while idx < client_protos.len() {
                let len = usize::from(client_protos[idx]);
                idx += 1;
                if idx + len <= client_protos.len() {
                    let candidate = &client_protos[idx..idx + len];
                    if protos.iter().any(|p| p.as_bytes() == candidate) {
                        return Ok(candidate);
                    }
                }
                idx += len;
            }
            Err(openssl::ssl::AlpnError::NOACK)
        });
    }
    if cfg.request_cert {
        let mut mode = SslVerifyMode::PEER;
        if cfg.reject_unauthorized {
            mode |= SslVerifyMode::FAIL_IF_NO_PEER_CERT;
        }
        builder.set_verify(mode);
    }
    Ok(builder.build())
}

pub(crate) fn build_ssl_connector(cfg: &TlsConfigOpts) -> Result<SslConnector, String> {
    let mut builder = SslConnector::builder(SslMethod::tls_client()).map_err(|e| e.to_string())?;
    if !cfg.reject_unauthorized {
        builder.set_verify(SslVerifyMode::NONE);
    } else if !cfg.ca_pem.is_empty() {
        let mut store = X509StoreBuilder::new().map_err(|e| e.to_string())?;
        for ca_bytes in &cfg.ca_pem {
            for cert in X509::stack_from_pem(ca_bytes).map_err(|e| format!("ca PEM: {e}"))? {
                store.add_cert(cert).map_err(|e| e.to_string())?;
            }
        }
        builder.set_cert_store(store.build());
    }
    if let Some(cert_bytes) = &cfg.cert_pem {
        let certs = X509::stack_from_pem(cert_bytes).map_err(|e| format!("cert PEM: {e}"))?;
        if let Some(leaf) = certs.first() {
            builder.set_certificate(leaf).map_err(|e| e.to_string())?;
        }
    }
    if let Some(key_bytes) = &cfg.key_pem {
        let pkey = PKey::private_key_from_pem(key_bytes).map_err(|e| format!("key PEM: {e}"))?;
        builder.set_private_key(&pkey).map_err(|e| e.to_string())?;
    }
    if !cfg.alpn_protocols.is_empty() {
        let mut wire = Vec::new();
        for p in &cfg.alpn_protocols {
            if let Ok(len) = u8::try_from(p.len()) {
                wire.push(len);
                wire.extend_from_slice(p.as_bytes());
            }
        }
        if !wire.is_empty() {
            builder.set_alpn_protos(&wire).map_err(|e| e.to_string())?;
        }
    }
    Ok(builder.build())
}

fn attach_tls_metadata(
    vm: &JsVm,
    sock: JsValue,
    ssl_ref: &openssl::ssl::SslRef,
    authorized: bool,
) -> Result<(), JsValue> {
    vm.set(sock, "encrypted", vm.bool(true))?;
    vm.set(sock, "authorized", vm.bool(authorized))?;
    if let Some(proto) = ssl_ref.selected_alpn_protocol() {
        let s = String::from_utf8_lossy(proto).into_owned();
        vm.set_str(sock, "alpnProtocol", &s)?;
    } else {
        vm.set(sock, "alpnProtocol", vm.bool(false))?;
    }
    let proto_ver = ssl_ref.version_str().to_string();
    let cipher_name = ssl_ref
        .current_cipher()
        .map(|c| c.name().to_string())
        .unwrap_or_else(|| "TLS_AES_256_GCM_SHA384".to_string());
    let cipher_bits = ssl_ref.current_cipher().map_or(256, |c| c.bits().secret);

    let pv_c = proto_ver.clone();
    vm.set_method(sock, "getProtocol", 0, move |vm, _, _| Ok(vm.string(&pv_c)))?;

    let cn = cipher_name;
    let pv2 = proto_ver;
    vm.set_method(sock, "getCipher", 0, move |vm, _, _| {
        let o = vm.create_object();
        vm.set_str(o, "name", &cn)?;
        vm.set_str(o, "standardName", &cn)?;
        vm.set_str(o, "version", &pv2)?;
        vm.set(o, "bits", vm.int32(cipher_bits))?;
        Ok(o)
    })?;

    let peer_cn = ssl_ref
        .peer_certificate()
        .and_then(|c| {
            c.subject_name()
                .entries()
                .next()
                .map(|e| String::from_utf8_lossy(e.data().as_slice()).into_owned())
        });
    vm.set_method(sock, "getPeerCertificate", 0, move |vm, _, _| {
        let o = vm.create_object();
        if let Some(cn) = &peer_cn {
            let subj = vm.create_object();
            vm.set_str(subj, "CN", cn)?;
            vm.set(o, "subject", subj)?;
        }
        Ok(o)
    })?;

    Ok(())
}

fn create_tls_server(vm: &JsVm, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let opts_val = args.first().copied().unwrap_or_else(JsValue::undefined);
    let tls_cfg = parse_tls_opts(vm, opts_val);
    let listener = args
        .get(1)
        .or_else(|| args.first().filter(|v| v.is_function()))
        .filter(|v| v.is_function())
        .map(|v| v.root());

    let srv = vm.create_object();
    attach_emitter_methods(vm, srv)?;
    if let Some(cb) = listener {
        let on_fn = vm.get(srv, "on")?;
        vm.call(on_fn, srv, &[vm.string("secureConnection"), cb.value()])?;
    }

    let bound_addr_cell: Rc<RefCell<Option<std::net::SocketAddr>>> = Rc::new(RefCell::new(None));
    let shutdown_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
    let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));

    let addr_c = bound_addr_cell.clone();
    vm.set_method(srv, "address", 0, move |vm, _, _| {
        let Some(sa) = *addr_c.borrow() else {
            return Ok(vm.null());
        };
        let o = vm.create_object();
        vm.set_str(o, "address", &sa.ip().to_string())?;
        vm.set_str(o, "family", if sa.is_ipv4() { "IPv4" } else { "IPv6" })?;
        vm.set(o, "port", vm.int32(i32::from(sa.port())))?;
        Ok(o)
    })?;

    let ba = bound_addr_cell;
    let sc = shutdown_cell.clone();
    let hc = handle_cell.clone();
    vm.set_method(srv, "listen", 0, move |vm, this, args| {
        let mut port = 0u16;
        let mut host_s = "127.0.0.1".to_string();
        if let Some(&a0) = args.first() {
            if a0.is_number() {
                port = a0.as_f64().unwrap_or(0.0) as u16;
                if let Some(&h) = args.get(1).filter(|v| v.is_string()) {
                    host_s = h.as_string().unwrap_or(host_s);
                }
            } else if a0.is_object_like() {
                port = vm.get(a0, "port").ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
                if let Some(h) = vm.get(a0, "host").ok().and_then(|v| v.as_string()) {
                    host_s = h;
                }
            }
        }
        let cb = args.last().filter(|v| v.is_function()).map(|v| v.root());

        let acceptor = match build_ssl_acceptor(&tls_cfg) {
            Ok(a) => a,
            Err(msg) => return vm.throw_error(&format!("TLS server config error: {msg}")),
        };

        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let std_listener = std::net::TcpListener::bind((host_s.as_str(), port))
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("listen failed: {e}"), None))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let local_addr = std_listener.local_addr().ok();
        *ba.borrow_mut() = local_addr;
        let tcp_listener = TcpListener::from_std(std_listener)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

        let (tx_stop, mut rx_stop) = oneshot::channel::<()>();
        *sc.borrow_mut() = Some(tx_stop);
        let h_id = host.alloc_handle(true);
        *hc.borrow_mut() = Some(h_id);

        let srv_r = this.root();
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            if let Some(c) = cb {
                let _ = vm_c.call(c.value(), srv_r.value(), &[]);
            }
            let _ = emit_native_event(&vm_c, srv_r.value(), "listening", &[]);
            vm_c.drain_microtasks();

            loop {
                tokio::select! {
                    _ = &mut rx_stop => break,
                    acc = tcp_listener.accept() => {
                        match acc {
                            Ok((tcp, peer)) => {
                                let acc_c = acceptor.clone();
                                let vm_s = vm_c.clone();
                                let srv_s = srv_r.clone();
                                host_c.spawn_local(Box::pin(async move {
                                    let Ok(ssl) = Ssl::new(acc_c.context()) else { return; };
                                    let Ok(mut tls_stream) = SslStream::new(ssl, tcp) else { return; };
                                    if let Err(e) = std::pin::Pin::new(&mut tls_stream).accept().await {
                                        let err = vm_s.create_error(ErrorKind::Error, &e.to_string(), None);
                                        let _ = emit_native_event(&vm_s, srv_s.value(), "tlsClientError", &[err]);
                                        vm_s.drain_microtasks();
                                        return;
                                    }
                                    let sock = vm_s.create_object();
                                    let _ = attach_emitter_methods(&vm_s, sock);
                                    let authorized = tls_stream.ssl().verify_result() == openssl::x509::X509VerifyResult::OK;
                                    let _ = attach_tls_metadata(&vm_s, sock, tls_stream.ssl(), authorized);
                                    let local = tls_stream.get_ref().local_addr().ok();
                                    let _ = attach_duplex_io(&vm_s, sock, tls_stream, Some(peer), local);
                                    let _ = emit_native_event(&vm_s, srv_s.value(), "secureConnection", &[sock]);
                                    vm_s.drain_microtasks();
                                }));
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            host_c.release_handle(h_id);
        }));

        Ok(this)
    })?;

    let sc2 = shutdown_cell;
    let hc2 = handle_cell;
    vm.set_method(srv, "close", 0, move |vm, this, args| {
        if let Some(tx) = sc2.borrow_mut().take() {
            let _ = tx.send(());
        }
        if let (Some(id), Some(host)) = (hc2.borrow_mut().take(), runtime_host(vm)) {
            host.release_handle(id);
        }
        if let Some(cb) = args.first().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, this, &[]);
        }
        emit_native_event(vm, this, "close", &[])?;
        Ok(this)
    })?;

    Ok(srv)
}

fn tls_connect(vm: &JsVm, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let Some(&a0) = args.first() else {
        return vm.throw_type_error("tls.connect requires options or port");
    };

    let (port, host_str, mut tls_cfg, cb) = if a0.is_object_like() {
        let port = vm.get(a0, "port").ok().and_then(|v| v.as_f64()).unwrap_or(443.0) as u16;
        let host_s = vm
            .get(a0, "host")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let cfg = parse_tls_opts(vm, a0);
        let cb = args.get(1).filter(|v| v.is_function()).map(|v| v.root());
        (port, host_s, cfg, cb)
    } else {
        let port = a0.as_f64().unwrap_or(443.0) as u16;
        let mut host_s = "127.0.0.1".to_string();
        let mut opts_val = JsValue::undefined();
        let mut cb: Option<JsRoot> = None;
        for a in &args[1..] {
            if a.is_function() {
                cb = Some(a.root());
            } else if a.kind() == eno_js::ValueKind::String {
                host_s = a.as_string().unwrap_or(host_s);
            } else if a.is_object_like() {
                opts_val = *a;
            }
        }
        (port, host_s, parse_tls_opts(vm, opts_val), cb)
    };

    if tls_cfg.servername.is_none() && host_str.parse::<std::net::IpAddr>().is_err() {
        tls_cfg.servername = Some(host_str.clone());
    }

    let connector = match build_ssl_connector(&tls_cfg) {
        Ok(c) => c,
        Err(msg) => return vm.throw_error(&format!("TLS connector error: {msg}")),
    };

    let sock = vm.create_object();
    attach_emitter_methods(vm, sock)?;
    vm.set(sock, "encrypted", vm.bool(true))?;
    if let Some(c) = cb {
        let on_fn = vm.get(sock, "on")?;
        vm.call(on_fn, sock, &[vm.string("secureConnect"), c.value()])?;
    }

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h = host.alloc_handle(true);
    let addr = format!("{host_str}:{port}");
    let sni = tls_cfg.servername.clone().unwrap_or_else(|| host_str.clone());
    let verify_peer = tls_cfg.reject_unauthorized;

    let vm_c = vm.clone();
    let host_c = host.clone();
    let sock_r = sock.root();
    host.spawn_local(Box::pin(async move {
        let tcp_res = TcpStream::connect(&addr).await;
        host_c.release_handle(h);
        let tcp = match tcp_res {
            Ok(s) => s,
            Err(e) => {
                let err = vm_c.create_error(ErrorKind::Error, &format!("connect {addr}: {e}"), Some("ECONNREFUSED"));
                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
        };
        let cfg = match connector.configure() {
            Ok(c) => c,
            Err(e) => {
                let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
        };
        let ssl = match cfg.into_ssl(&sni) {
            Ok(s) => s,
            Err(e) => {
                let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
        };
        let mut tls_stream = match SslStream::new(ssl, tcp) {
            Ok(s) => s,
            Err(e) => {
                let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
        };
        if let Err(e) = std::pin::Pin::new(&mut tls_stream).connect().await {
            let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), Some("ERR_TLS_CERT_ALTNAME_INVALID"));
            let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
            vm_c.drain_microtasks();
            return;
        }

        let peer = tls_stream.get_ref().peer_addr().ok();
        let local = tls_stream.get_ref().local_addr().ok();
        let authorized =
            !verify_peer || tls_stream.ssl().verify_result() == openssl::x509::X509VerifyResult::OK;
        let _ = attach_tls_metadata(&vm_c, sock_r.value(), tls_stream.ssl(), authorized);
        let _ = attach_duplex_io(&vm_c, sock_r.value(), tls_stream, peer, local);
        let _ = emit_native_event(&vm_c, sock_r.value(), "connect", &[]);
        let _ = emit_native_event(&vm_c, sock_r.value(), "secureConnect", &[]);
        vm_c.drain_microtasks();
    }));

    Ok(sock)
}

pub fn register_tls(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_str(obj, "DEFAULT_MIN_VERSION", "TLSv1.2")?;
    vm.set_str(obj, "DEFAULT_MAX_VERSION", "TLSv1.3")?;
    vm.set_str(obj, "DEFAULT_ECDH_CURVE", "auto")?;

    vm.set_method(obj, "getCiphers", 0, |vm, _, _| {
        let ciphers = [
            "tls_aes_256_gcm_sha384",
            "tls_chacha20_poly1305_sha256",
            "tls_aes_128_gcm_sha256",
            "ecdhe-rsa-aes256-gcm-sha384",
            "ecdhe-rsa-aes128-gcm-sha256",
        ];
        let arr: Vec<JsValue> = ciphers.iter().map(|s| vm.string(s)).collect();
        Ok(vm.create_array(&arr))
    })?;

    vm.set(obj, "rootCertificates", vm.create_array(&[]))?;

    vm.set_method(obj, "createSecureContext", 0, |vm, _, args| {
        let o = args.first().copied().unwrap_or_else(JsValue::undefined);
        let ctx = vm.create_object();
        if o.is_object_like() {
            for k in vm.keys(o)? {
                vm.set(ctx, &k, vm.get(o, &k)?)?;
            }
        }
        Ok(ctx)
    })?;

    vm.set_method(obj, "createServer", 0, |vm, _, args| create_tls_server(vm, args))?;
    vm.set_method(obj, "connect", 1, |vm, _, args| tls_connect(vm, args))?;
    vm.set_method(obj, "checkServerIdentity", 2, |vm, _, _| Ok(vm.undefined()))?;

    let server_ctor = vm.create_constructor("Server", 0, |vm, _, args| create_tls_server(vm, args))?;
    vm.set(obj, "Server", server_ctor)?;

    let sock_ctor = vm.create_constructor("TLSSocket", 0, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        vm.set(this, "encrypted", vm.bool(true))?;
        Ok(this)
    })?;
    vm.set(obj, "TLSSocket", sock_ctor)?;

    Ok(obj)
}
