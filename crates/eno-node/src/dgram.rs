use crate::events::{attach_emitter_methods, emit_native_event};
use crate::stream_net_http::{make_buffer, to_chunk_bytes};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, ValueKind};
use std::cell::RefCell;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::rc::Rc;
use tokio::net::UdpSocket;
use tokio::sync::oneshot;

struct DgramState {
    is_ipv6: bool,
    socket: Option<Rc<UdpSocket>>,
    bound_addr: Option<SocketAddr>,
    remote_addr: Option<SocketAddr>,
    closed: bool,
    recv_stop: Option<oneshot::Sender<()>>,
    handle_id: Option<u64>,
}

fn build_addr_obj(vm: &JsVm, sa: SocketAddr) -> Result<JsValue, JsValue> {
    let o = vm.create_object();
    vm.set_str(o, "address", &sa.ip().to_string())?;
    vm.set_str(
        o,
        "family",
        if sa.is_ipv4() { "IPv4" } else { "IPv6" },
    )?;
    vm.set(o, "port", vm.int32(i32::from(sa.port())))?;
    Ok(o)
}

fn spawn_recv_loop(
    vm: &JsVm,
    sock_js: JsValue,
    udp: Rc<UdpSocket>,
    state: Rc<RefCell<DgramState>>,
) -> Result<(), JsValue> {
    let Some(host) = runtime_host(vm) else {
        return Ok(());
    };
    let handle_id = host.alloc_handle(true);
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    {
        let mut st = state.borrow_mut();
        st.recv_stop = Some(stop_tx);
        st.handle_id = Some(handle_id);
    }

    let vm_c = vm.clone();
    let host_c = host.clone();
    let sock_r = sock_js.root();
    let state_c = state.clone();
    host.spawn_local(Box::pin(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                res = udp.recv_from(&mut buf) => {
                    match res {
                        Ok((n, peer)) => {
                            let msg_buf = make_buffer(&vm_c, &buf[..n])
                                .unwrap_or_else(|_| vm_c.undefined());
                            let rinfo = vm_c.create_object();
                            let _ = vm_c.set_str(rinfo, "address", &peer.ip().to_string());
                            let _ = vm_c.set_str(rinfo, "family", if peer.is_ipv4() { "IPv4" } else { "IPv6" });
                            let _ = vm_c.set(rinfo, "port", vm_c.int32(i32::from(peer.port())));
                            let _ = vm_c.set(rinfo, "size", vm_c.int32(n as i32));
                            let _ = emit_native_event(&vm_c, sock_r.value(), "message", &[msg_buf, rinfo]);
                            vm_c.drain_microtasks();
                        }
                        Err(e) => {
                            if !state_c.borrow().closed {
                                let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                                vm_c.drain_microtasks();
                            }
                            break;
                        }
                    }
                }
            }
        }
        host_c.release_handle(handle_id);
        state_c.borrow_mut().handle_id = None;
    }));
    Ok(())
}

fn ensure_bound(
    vm: &JsVm,
    sock_js: JsValue,
    state: Rc<RefCell<DgramState>>,
) -> Result<(), JsValue> {
    let already = state.borrow().socket.is_some();
    if already {
        return Ok(());
    }
    let is_ipv6 = state.borrow().is_ipv6;
    let bind_addr = if is_ipv6 { "[::]:0" } else { "0.0.0.0:0" };
    let std_sock = std::net::UdpSocket::bind(bind_addr)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("dgram bind failed: {e}"), None))?;
    std_sock
        .set_nonblocking(true)
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    let local = std_sock.local_addr().ok();
    let udp = Rc::new(
        UdpSocket::from_std(std_sock)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?,
    );
    {
        let mut st = state.borrow_mut();
        st.socket = Some(Rc::clone(&udp));
        st.bound_addr = local;
    }
    spawn_recv_loop(vm, sock_js, udp, state)?;
    emit_native_event(vm, sock_js, "listening", &[])?;
    Ok(())
}

fn create_socket_instance(
    vm: &JsVm,
    this_obj: Option<JsValue>,
    args: &[JsValue],
) -> Result<JsValue, JsValue> {
    let first = args.first().copied().unwrap_or_else(JsValue::undefined);
    let sock_type = if first.kind() == ValueKind::String {
        first.as_string().unwrap_or_else(|| "udp4".to_string())
    } else if first.is_object_like() {
        vm.get(first, "type")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "udp4".to_string())
    } else {
        "udp4".to_string()
    };

    let is_ipv6 = match sock_type.as_str() {
        "udp4" => false,
        "udp6" => true,
        _ => {
            return vm.throw_code_error(
                "ERR_SOCKET_BAD_TYPE",
                &format!("Bad socket type specified. Valid types are: udp4, udp6 (got '{sock_type}')"),
            );
        }
    };

    let sock = this_obj.unwrap_or_else(|| vm.create_object());
    attach_emitter_methods(vm, sock)?;

    if let Some(&cb) = args.get(1) {
        if cb.is_function() {
            let on_fn = vm.get(sock, "on")?;
            vm.call(on_fn, sock, &[vm.string("message"), cb])?;
        }
    } else if first.is_object_like() {
        if let Some(&cb) = args.get(1) {
            if cb.is_function() {
                let on_fn = vm.get(sock, "on")?;
                vm.call(on_fn, sock, &[vm.string("message"), cb])?;
            }
        }
    }

    let state = Rc::new(RefCell::new(DgramState {
        is_ipv6,
        socket: None,
        bound_addr: None,
        remote_addr: None,
        closed: false,
        recv_stop: None,
        handle_id: None,
    }));

    let st_bind = state.clone();
    vm.set_method(sock, "bind", 0, move |vm, this, args| {
        if st_bind.borrow().closed {
            return vm.throw_code_error("ERR_SOCKET_DGRAM_NOT_RUNNING", "Socket is closed");
        }
        let mut port = 0u16;
        let mut address = if st_bind.borrow().is_ipv6 {
            "::".to_string()
        } else {
            "0.0.0.0".to_string()
        };
        let mut cb: Option<JsRoot> = None;

        if let Some(&a0) = args.first() {
            if a0.is_function() {
                cb = Some(a0.root());
            } else if a0.is_object_like() {
                if let Ok(p) = vm.get(a0, "port") {
                    if let Some(n) = p.as_f64() {
                        port = n.clamp(0.0, 65535.0) as u16;
                    }
                }
                if let Ok(a) = vm.get(a0, "address") {
                    if let Some(s) = a.as_string() {
                        address = s;
                    }
                }
                if let Some(&c) = args.get(1).filter(|v| v.is_function()) {
                    cb = Some(c.root());
                }
            } else if a0.is_number() {
                port = a0.as_f64().unwrap_or(0.0).clamp(0.0, 65535.0) as u16;
                if let Some(&a1) = args.get(1) {
                    if a1.is_function() {
                        cb = Some(a1.root());
                    } else if a1.kind() == ValueKind::String {
                        address = a1.as_string().unwrap_or(address);
                        if let Some(&a2) = args.get(2).filter(|v| v.is_function()) {
                            cb = Some(a2.root());
                        }
                    }
                }
            }
        }

        let target_str = if address.contains(':') && !address.starts_with('[') {
            format!("[{address}]:{port}")
        } else {
            format!("{address}:{port}")
        };

        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let boot_handle = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        let sock_r = this.root();
        let st_c = st_bind.clone();

        host.spawn_local(Box::pin(async move {
            let bound = UdpSocket::bind(&target_str).await;
            host_c.release_handle(boot_handle);
            match bound {
                Ok(udp) => {
                    let udp_rc = Rc::new(udp);
                    let local = udp_rc.local_addr().ok();
                    {
                        let mut st = st_c.borrow_mut();
                        st.socket = Some(Rc::clone(&udp_rc));
                        st.bound_addr = local;
                    }
                    let _ = spawn_recv_loop(&vm_c, sock_r.value(), udp_rc, st_c);
                    if let Some(c) = cb {
                        let _ = vm_c.call(c.value(), sock_r.value(), &[]);
                    }
                    let _ = emit_native_event(&vm_c, sock_r.value(), "listening", &[]);
                }
                Err(e) => {
                    let err = vm_c.create_error(
                        ErrorKind::Error,
                        &format!("bind EADDRNOTAVAIL {target_str}: {e}"),
                        Some("EADDRNOTAVAIL"),
                    );
                    let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                }
            }
            vm_c.drain_microtasks();
        }));

        Ok(this)
    })?;

    let st_send = state.clone();
    vm.set_method(sock, "send", 1, move |vm, this, args| {
        if st_send.borrow().closed {
            return vm.throw_code_error("ERR_SOCKET_DGRAM_NOT_RUNNING", "Socket is closed");
        }
        let Some(&msg_val) = args.first() else {
            return vm.throw_type_error("dgram.send requires msg argument");
        };

        let mut raw_bytes = if msg_val.kind() == ValueKind::Array {
            let len = vm.array_len(msg_val).unwrap_or(0);
            let mut acc = Vec::new();
            for i in 0..len {
                let item = vm.get_index(msg_val, i as u32)?;
                acc.extend_from_slice(&to_chunk_bytes(vm, item, None)?);
            }
            acc
        } else {
            to_chunk_bytes(vm, msg_val, None)?
        };

        let rest = &args[1..];
        let mut port: Option<u16> = None;
        let mut address: Option<String> = None;
        let mut cb: Option<JsRoot> = None;

        if rest.len() >= 3 && rest[0].is_number() && rest[1].is_number() && rest[2].is_number() {
            let offset = rest[0].as_f64().unwrap_or(0.0).max(0.0) as usize;
            let len = rest[1].as_f64().unwrap_or(0.0).max(0.0) as usize;
            if offset + len > raw_bytes.len() {
                return vm.throw_range_error("Offset + length out of bounds");
            }
            raw_bytes = raw_bytes[offset..offset + len].to_vec();
            port = Some(rest[2].as_f64().unwrap_or(0.0) as u16);
            for arg in &rest[3..] {
                if arg.is_function() {
                    cb = Some(arg.root());
                } else if arg.kind() == ValueKind::String {
                    address = arg.as_string();
                }
            }
        } else {
            for arg in rest {
                if arg.is_function() {
                    cb = Some(arg.root());
                } else if arg.is_number() && port.is_none() {
                    port = Some(arg.as_f64().unwrap_or(0.0) as u16);
                } else if arg.kind() == ValueKind::String && address.is_none() {
                    address = arg.as_string();
                }
            }
        }

        ensure_bound(vm, this, st_send.clone())?;
        let udp = st_send
            .borrow()
            .socket
            .clone()
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "Socket not initialized", None))?;
        let connected = st_send.borrow().remote_addr;
        let is_ipv6 = st_send.borrow().is_ipv6;

        let target_addr = match (port, address, connected) {
            (Some(p), Some(a), _) => {
                if a.contains(':') && !a.starts_with('[') {
                    Some(format!("[{a}]:{p}"))
                } else {
                    Some(format!("{a}:{p}"))
                }
            }
            (Some(p), None, _) => Some(if is_ipv6 {
                format!("[::1]:{p}")
            } else {
                format!("127.0.0.1:{p}")
            }),
            (None, _, Some(_)) => None,
            (None, _, None) => {
                return vm.throw_type_error("Port must be specified on unconnected UDP socket");
            }
        };

        let Some(host) = runtime_host(vm) else {
            return Ok(vm.undefined());
        };
        let send_h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        let sock_r = this.root();

        host.spawn_local(Box::pin(async move {
            let res = match target_addr {
                Some(addr) => udp.send_to(&raw_bytes, &addr).await,
                None => udp.send(&raw_bytes).await,
            };
            host_c.release_handle(send_h);
            match res {
                Ok(sent) => {
                    if let Some(c) = cb {
                        let _ = vm_c.call(c.value(), sock_r.value(), &[vm_c.null(), vm_c.int32(sent as i32)]);
                    }
                }
                Err(e) => {
                    let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                    if let Some(c) = cb {
                        let _ = vm_c.call(c.value(), sock_r.value(), &[err]);
                    } else {
                        let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                    }
                }
            }
            vm_c.drain_microtasks();
        }));
        Ok(vm.undefined())
    })?;

    let st_conn = state.clone();
    vm.set_method(sock, "connect", 1, move |vm, this, args| {
        let port = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
        let mut addr = if st_conn.borrow().is_ipv6 {
            "::1".to_string()
        } else {
            "127.0.0.1".to_string()
        };
        let mut cb: Option<JsRoot> = None;
        for a in &args[1..] {
            if a.is_function() {
                cb = Some(a.root());
            } else if a.kind() == ValueKind::String {
                if let Some(s) = a.as_string() {
                    addr = s;
                }
            }
        }
        ensure_bound(vm, this, st_conn.clone())?;
        let sa_str = if addr.contains(':') && !addr.starts_with('[') {
            format!("[{addr}]:{port}")
        } else {
            format!("{addr}:{port}")
        };
        let parsed: SocketAddr = sa_str
            .parse()
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Invalid address {sa_str}: {e}"), None))?;
        let udp = st_conn.borrow().socket.clone();
        if let Some(u) = udp {
            let st_c = st_conn.clone();
            let vm_c = vm.clone();
            let sock_r = this.root();
            if let Some(host) = runtime_host(vm) {
                let h = host.alloc_handle(true);
                let host_c = host.clone();
                host.spawn_local(Box::pin(async move {
                    let res = u.connect(parsed).await;
                    host_c.release_handle(h);
                    match res {
                        Ok(()) => {
                            st_c.borrow_mut().remote_addr = Some(parsed);
                            if let Some(c) = cb {
                                let _ = vm_c.call(c.value(), sock_r.value(), &[]);
                            }
                            let _ = emit_native_event(&vm_c, sock_r.value(), "connect", &[]);
                        }
                        Err(e) => {
                            let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                            let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                        }
                    }
                    vm_c.drain_microtasks();
                }));
            }
        }
        Ok(vm.undefined())
    })?;

    let st_disc = state.clone();
    vm.set_method(sock, "disconnect", 0, move |vm, _, _| {
        if st_disc.borrow().remote_addr.is_none() {
            return vm.throw_code_error("ERR_SOCKET_DGRAM_NOT_CONNECTED", "Not connected");
        }
        st_disc.borrow_mut().remote_addr = None;
        Ok(vm.undefined())
    })?;

    let st_raddr = state.clone();
    vm.set_method(sock, "remoteAddress", 0, move |vm, _, _| {
        let Some(sa) = st_raddr.borrow().remote_addr else {
            return vm.throw_code_error("ERR_SOCKET_DGRAM_NOT_CONNECTED", "Not connected");
        };
        build_addr_obj(vm, sa)
    })?;

    let st_addr = state.clone();
    vm.set_method(sock, "address", 0, move |vm, _, _| {
        let Some(sa) = st_addr.borrow().bound_addr else {
            return vm.throw_code_error("ERR_SOCKET_DGRAM_NOT_RUNNING", "Not running");
        };
        build_addr_obj(vm, sa)
    })?;

    let st_close = state.clone();
    vm.set_method(sock, "close", 0, move |vm, this, args| {
        let cb = args.first().filter(|v| v.is_function()).map(|v| v.root());
        let (stop_tx, h_id) = {
            let mut st = st_close.borrow_mut();
            st.closed = true;
            st.socket = None;
            (st.recv_stop.take(), st.handle_id.take())
        };
        if let Some(tx) = stop_tx {
            let _ = tx.send(());
        }
        if let (Some(id), Some(host)) = (h_id, runtime_host(vm)) {
            host.release_handle(id);
        }
        if let Some(c) = cb {
            let _ = vm.call(c.value(), this, &[]);
        }
        emit_native_event(vm, this, "close", &[])?;
        Ok(this)
    })?;

    let st_ref = state.clone();
    vm.set_method(sock, "ref", 0, move |vm, this, _| {
        if let (Some(id), Some(host)) = (st_ref.borrow().handle_id, runtime_host(vm)) {
            host.set_handle_ref(id, true);
        }
        Ok(this)
    })?;

    let st_unref = state.clone();
    vm.set_method(sock, "unref", 0, move |vm, this, _| {
        if let (Some(id), Some(host)) = (st_unref.borrow().handle_id, runtime_host(vm)) {
            host.set_handle_ref(id, false);
        }
        Ok(this)
    })?;

    let st_bcast = state.clone();
    vm.set_method(sock, "setBroadcast", 1, move |vm, _, args| {
        let flag = args.first().is_some_and(|v| v.to_bool());
        if let Some(u) = &st_bcast.borrow().socket {
            u.set_broadcast(flag)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        }
        Ok(vm.undefined())
    })?;

    let st_ttl = state.clone();
    vm.set_method(sock, "setTTL", 1, move |vm, _, args| {
        let ttl = args.first().and_then(|v| v.as_f64()).unwrap_or(64.0).clamp(1.0, 255.0) as u32;
        if let Some(u) = &st_ttl.borrow().socket {
            u.set_ttl(ttl)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        }
        Ok(vm.int32(ttl as i32))
    })?;

    let st_mttl = state.clone();
    vm.set_method(sock, "setMulticastTTL", 1, move |vm, _, args| {
        let ttl = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0).clamp(0.0, 255.0) as u32;
        if let Some(u) = &st_mttl.borrow().socket {
            u.set_multicast_ttl_v4(ttl)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        }
        Ok(vm.int32(ttl as i32))
    })?;

    let st_mloop = state.clone();
    vm.set_method(sock, "setMulticastLoopback", 1, move |vm, _, args| {
        let flag = args.first().is_some_and(|v| v.to_bool());
        if let Some(u) = &st_mloop.borrow().socket {
            let _ = u.set_multicast_loop_v4(flag);
        }
        Ok(vm.bool(flag))
    })?;

    let st_mjoin = state.clone();
    vm.set_method(sock, "addMembership", 1, move |vm, _, args| {
        let maddr = args.first().and_then(|v| v.as_string()).unwrap_or_default();
        let iface = args.get(1).and_then(|v| v.as_string());
        if let Some(u) = &st_mjoin.borrow().socket {
            if let Ok(ip4) = maddr.parse::<Ipv4Addr>() {
                let if4 = iface
                    .as_deref()
                    .and_then(|s| s.parse::<Ipv4Addr>().ok())
                    .unwrap_or(Ipv4Addr::UNSPECIFIED);
                u.join_multicast_v4(ip4, if4)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            } else if let Ok(ip6) = maddr.parse::<Ipv6Addr>() {
                u.join_multicast_v6(&ip6, 0)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            }
        }
        Ok(vm.undefined())
    })?;

    let st_mdrop = state.clone();
    vm.set_method(sock, "dropMembership", 1, move |vm, _, args| {
        let maddr = args.first().and_then(|v| v.as_string()).unwrap_or_default();
        let iface = args.get(1).and_then(|v| v.as_string());
        if let Some(u) = &st_mdrop.borrow().socket {
            if let Ok(ip4) = maddr.parse::<Ipv4Addr>() {
                let if4 = iface
                    .as_deref()
                    .and_then(|s| s.parse::<Ipv4Addr>().ok())
                    .unwrap_or(Ipv4Addr::UNSPECIFIED);
                u.leave_multicast_v4(ip4, if4)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            } else if let Ok(ip6) = maddr.parse::<Ipv6Addr>() {
                u.leave_multicast_v6(&ip6, 0)
                    .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
            }
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(sock, "setMulticastInterface", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(sock, "getRecvBufferSize", 0, |vm, _, _| Ok(vm.int32(65536)))?;
    vm.set_method(sock, "setRecvBufferSize", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(sock, "getSendBufferSize", 0, |vm, _, _| Ok(vm.int32(65536)))?;
    vm.set_method(sock, "setSendBufferSize", 1, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(sock, "getSendQueueSize", 0, |vm, _, _| Ok(vm.int32(0)))?;
    vm.set_method(sock, "getSendQueueCount", 0, |vm, _, _| Ok(vm.int32(0)))?;

    Ok(sock)
}

pub fn register_dgram(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let ctor = vm.create_constructor("Socket", 1, |vm, this, args| {
        create_socket_instance(vm, Some(this), args)
    })?;
    vm.set(obj, "Socket", ctor)?;
    vm.set_method(obj, "createSocket", 1, |vm, _, args| {
        create_socket_instance(vm, None, args)
    })?;
    Ok(obj)
}
