use eno_ext::http_wire::{
    WireHttpRequest, WireHttpResponse, read_http_request_buffered, send_http_request,
    wants_keep_alive, write_http_response_with_keepalive,
};
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm, PromiseState};
use std::cell::RefCell;
use std::rc::Rc;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub fn register_eno_http(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    // eno:http serve(portOrOpts, handler)
    vm.set_method(obj, "serve", 1, |vm, _this, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;

        let mut port: u16 = 0;
        let mut hostname = "127.0.0.1".to_string();
        let handler_val: JsValue;

        if args.len() >= 2 && args[1].is_function() {
            if args[0].is_number() {
                port = args[0].as_f64().unwrap_or(0.0) as u16;
            } else if args[0].is_object_like() {
                if let Ok(p) = vm.get(args[0], "port") {
                    if p.is_number() {
                        port = p.as_f64().unwrap_or(0.0) as u16;
                    }
                }
                if let Ok(h) = vm.get(args[0], "hostname") {
                    if let Some(hs) = h.as_string() {
                        hostname = hs;
                    }
                }
            }
            handler_val = args[1];
        } else if args.len() == 1 && args[0].is_object_like() {
            if let Ok(p) = vm.get(args[0], "port") {
                if p.is_number() {
                    port = p.as_f64().unwrap_or(0.0) as u16;
                }
            }
            if let Ok(h) = vm.get(args[0], "hostname") {
                if let Some(hs) = h.as_string() {
                    hostname = hs;
                }
            }
            let fetch_fn = vm.get(args[0], "fetch")?;
            if !fetch_fn.is_function() {
                return vm.throw_type_error("serve options require a fetch(req) handler");
            }
            handler_val = fetch_fn;
        } else {
            return vm.throw_type_error("serve(portOrOptions, handler) requires a handler function");
        }

        if !handler_val.is_function() {
            return vm.throw_type_error("Handler must be a function");
        }

        let handler_root = Rc::new(handler_val.root());
        let bind_addr = format!("{hostname}:{port}");
        let std_listener = std::net::TcpListener::bind(&bind_addr)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Failed to bind {bind_addr}: {e}"), None))?;
        std_listener
            .set_nonblocking(true)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let local_addr = std_listener
            .local_addr()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let bound_port = local_addr.port();
        let bound_host = local_addr.ip().to_string();

        let listener = TcpListener::from_std(std_listener)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let shutdown_cell = Rc::new(RefCell::new(Some(shutdown_tx)));
        let handle_id = host.alloc_handle(true);
        let vm_loop = vm.clone();
        let host_loop = host.clone();
        let handler_loop = handler_root.clone();

        host.spawn_local(Box::pin(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((mut stream, _peer)) => {
                                let _ = stream.set_nodelay(true);
                                let vm_c = vm_loop.clone();
                                let handler_c = handler_loop.clone();
                                let host_c = host_loop.clone();
                                let host_str = bound_host.clone();
                                host_loop.spawn_local(Box::pin(async move {
                                    let mut read_buf = Vec::with_capacity(4096);
                                    while let Ok(Some(req)) =
                                        read_http_request_buffered(&mut stream, &mut read_buf).await
                                    {
                                        let ka = wants_keep_alive(&req);
                                        let resp = dispatch_js_http_handler(
                                            &vm_c,
                                            &host_c,
                                            &handler_c,
                                            &host_str,
                                            bound_port,
                                            req,
                                        )
                                        .await;
                                        let resp_closes = resp.headers.iter().any(|(k, v)| {
                                            k.eq_ignore_ascii_case("connection")
                                                && v.eq_ignore_ascii_case("close")
                                        });
                                        let keep = ka && !resp_closes;
                                        if write_http_response_with_keepalive(&mut stream, &resp, keep)
                                            .await
                                            .is_err()
                                            || !keep
                                        {
                                            break;
                                        }
                                    }
                                }));
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            host_loop.release_handle(handle_id);
        }));

        let server_obj = vm.create_object();
        vm.set(server_obj, "port", vm.int32(i32::from(bound_port)))?;
        vm.set_str(server_obj, "hostname", &local_addr.ip().to_string())?;
        vm.set_str(server_obj, "url", &format!("http://{}:{bound_port}", local_addr.ip()))?;

        let shut_close = shutdown_cell.clone();
        let host_close = host.clone();
        vm.set_method(server_obj, "close", 0, move |vm, _this, _args| {
            let _kept = &handler_root;
            if let Some(tx) = shut_close.borrow_mut().take() {
                let _ = tx.send(());
                host_close.release_handle(handle_id);
            }
            Ok(vm.undefined())
        })?;
        let shut_stop = shutdown_cell;
        let host_stop = host.clone();
        vm.set_method(server_obj, "stop", 0, move |vm, _this, _args| {
            if let Some(tx) = shut_stop.borrow_mut().take() {
                let _ = tx.send(());
                host_stop.release_handle(handle_id);
            }
            Ok(vm.undefined())
        })?;

        let host_ref = host.clone();
        vm.set_method(server_obj, "ref", 0, move |_vm, this, _args| {
            host_ref.set_handle_ref(handle_id, true);
            Ok(this)
        })?;
        let host_unref = host;
        vm.set_method(server_obj, "unref", 0, move |_vm, this, _args| {
            host_unref.set_handle_ref(handle_id, false);
            Ok(this)
        })?;

        Ok(server_obj)
    })?;

    // eno:http request(url, init?)
    vm.set_method(obj, "request", 1, |vm, _this, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let url_val = args.first().copied().ok_or_else(|| {
            vm.create_error(ErrorKind::TypeError, "request(url, init?) requires url", None)
        })?;
        let url = vm.to_utf8(url_val)?;

        let mut method = "GET".to_string();
        let mut headers = Vec::new();
        let mut body = Vec::new();

        if let Some(&init) = args.get(1) {
            if init.is_object_like() {
                if let Ok(m) = vm.get(init, "method") {
                    if let Some(ms) = m.as_string() {
                        method = ms.to_ascii_uppercase();
                    }
                }
                if let Ok(h) = vm.get(init, "headers") {
                    if h.is_object_like() {
                        for k in vm.keys(h)? {
                            if let Ok(v) = vm.get(h, &k) {
                                if !v.is_undefined() {
                                    headers.push((k, vm.to_utf8(v)?));
                                }
                            }
                        }
                    }
                }
                if let Ok(b) = vm.get(init, "body") {
                    if !b.is_nullish() {
                        if let Some(raw) = vm.extract_bytes(b) {
                            body = raw;
                        } else {
                            body = vm.to_utf8(b)?.into_bytes();
                        }
                    }
                }
            }
        }

        spawn_promise(vm, &host, async move {
            let resp = send_http_request(&url, &method, &headers, &body)
                .await
                .map_err(|msg| (Some("ERR_HTTP_REQUEST".to_string()), msg))?;
            Ok(Box::new(move |vm: &JsVm| build_http_client_response(vm, resp)) as _)
        })
    })?;

    Ok(obj)
}

async fn dispatch_js_http_handler(
    vm: &JsVm,
    host: &Rc<dyn eno_ext::RuntimeHost>,
    handler: &JsRoot,
    host_name: &str,
    port: u16,
    req: WireHttpRequest,
) -> WireHttpResponse {
    let Ok(req_obj) = build_server_req_obj(vm, host_name, port, req) else {
        return WireHttpResponse::text(500, "Failed to build request object");
    };
    let call_res = vm.call(handler.value(), vm.undefined(), &[req_obj]);
    let returned = match call_res {
        Ok(v) => v,
        Err(err) => {
            return WireHttpResponse::text(500, vm.format_error(err));
        }
    };

    let resolved = if let Some(PromiseState::Pending) = vm.promise_state(returned) {
        await_js_promise(vm, host, returned).await
    } else if let Some(PromiseState::Fulfilled(v)) = vm.promise_state(returned) {
        Ok(v)
    } else if let Some(PromiseState::Rejected(e)) = vm.promise_state(returned) {
        Err(e)
    } else {
        Ok(returned)
    };

    match resolved {
        Ok(val) => extract_server_response(vm, val),
        Err(err) => WireHttpResponse::text(500, vm.format_error(err)),
    }
}

async fn await_js_promise(
    vm: &JsVm,
    _host: &Rc<dyn eno_ext::RuntimeHost>,
    promise: JsValue,
) -> Result<JsValue, JsValue> {
    let p_root = promise.root();
    loop {
        vm.drain_microtasks();
        match vm.promise_state(p_root.value()) {
            Some(PromiseState::Fulfilled(v)) => return Ok(v),
            Some(PromiseState::Rejected(e)) => return Err(e),
            Some(PromiseState::Pending) => {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            None => return Ok(p_root.value()),
        }
    }
}

fn build_server_req_obj(
    vm: &JsVm,
    host_name: &str,
    port: u16,
    req: WireHttpRequest,
) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let full_url = if req.path.starts_with("http://") || req.path.starts_with("https://") {
        req.path.clone()
    } else {
        format!("http://{host_name}:{port}{}", req.path)
    };
    vm.set_str(obj, "method", &req.method)?;
    vm.set_str(obj, "url", &full_url)?;
    let path_only = req.path.split('?').next().unwrap_or(&req.path);
    vm.set_str(obj, "path", path_only)?;

    let headers_obj = vm.create_object();
    for (k, v) in &req.headers {
        vm.set_str(headers_obj, k, v)?;
    }
    vm.set(obj, "headers", headers_obj)?;

    let body_bytes = Rc::new(req.body);
    let arr = vm.create_uint8_array(&body_bytes)?;
    vm.set(obj, "body", arr)?;

    let b1 = body_bytes.clone();
    vm.set_method(obj, "text", 0, move |vm, _this, _args| {
        let s = String::from_utf8_lossy(&b1);
        Ok(vm.string(&s))
    })?;
    let b2 = body_bytes;
    vm.set_method(obj, "json", 0, move |vm, _this, _args| {
        let s = String::from_utf8_lossy(&b2);
        vm.json_parse(&s)
    })?;
    Ok(obj)
}

fn extract_server_response(vm: &JsVm, val: JsValue) -> WireHttpResponse {
    if val.is_string() {
        return WireHttpResponse::text(200, val.as_string().unwrap_or_default().into_bytes());
    }
    if val.is_object_like() {
        let status = vm
            .get(val, "status")
            .ok()
            .and_then(|v| v.as_f64())
            .map_or(200, |n| n as u16);
        let mut headers = Vec::new();
        if let Ok(h) = vm.get(val, "headers") {
            if h.is_object_like() {
                if let Ok(fe) = vm.get(h, "forEach") {
                    if fe.is_function() {
                        let list = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
                        let lr = list.clone();
                        if let Ok(cb) = vm.create_function("hdrEach", 2, move |vm, _, a| {
                            let v = vm.to_utf8(a.first().copied().unwrap_or_else(JsValue::undefined))?;
                            let k = vm.to_utf8(a.get(1).copied().unwrap_or_else(JsValue::undefined))?;
                            lr.borrow_mut().push((k, v));
                            Ok(JsValue::undefined())
                        }) {
                            let _ = vm.call(fe, h, &[cb]);
                            headers.extend(list.borrow_mut().drain(..));
                        }
                    } else if let Ok(keys) = vm.keys(h) {
                        for k in keys {
                            if let Ok(v) = vm.get(h, &k) {
                                if let Ok(s) = vm.to_utf8(v) {
                                    headers.push((k, s));
                                }
                            }
                        }
                    }
                } else if let Ok(keys) = vm.keys(h) {
                    for k in keys {
                        if let Ok(v) = vm.get(h, &k) {
                            if let Ok(s) = vm.to_utf8(v) {
                                headers.push((k, s));
                            }
                        }
                    }
                }
            }
        }
        let body = if let Some(bytes) = vm.get(val, "_rawBody").ok().and_then(|v| vm.extract_bytes(v)) {
            bytes
        } else if let Ok(b) = vm.get(val, "body") {
            if b.is_nullish() {
                Vec::new()
            } else if let Some(bytes) = vm.extract_bytes(b) {
                bytes
            } else {
                vm.to_utf8(b).map(String::into_bytes).unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            headers.push(("content-type".to_string(), "text/plain; charset=utf-8".to_string()));
        }
        return WireHttpResponse {
            status,
            reason: eno_ext::http_wire::default_reason(status).to_string(),
            headers,
            body,
        };
    }
    let s = vm.to_utf8(val).unwrap_or_default();
    WireHttpResponse::text(200, s.into_bytes())
}

fn build_http_client_response(vm: &JsVm, resp: WireHttpResponse) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set(obj, "status", vm.int32(i32::from(resp.status)))?;
    vm.set(obj, "ok", vm.bool((200..300).contains(&resp.status)))?;
    vm.set_str(obj, "statusText", &resp.reason)?;

    let headers_obj = vm.create_object();
    for (k, v) in &resp.headers {
        vm.set_str(headers_obj, k, v)?;
    }
    vm.set(obj, "headers", headers_obj)?;

    let body_rc = Rc::new(resp.body);
    let b1 = body_rc.clone();
    vm.set_method(obj, "text", 0, move |vm, _this, _args| {
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let text = String::from_utf8_lossy(&b1);
        let _ = cap.resolve(vm, vm.string(&text));
        Ok(p)
    })?;
    let b2 = body_rc.clone();
    vm.set_method(obj, "json", 0, move |vm, _this, _args| {
        let cap = vm.create_promise()?;
        let p = cap.promise();
        let text = String::from_utf8_lossy(&b2);
        match vm.json_parse(&text) {
            Ok(v) => {
                let _ = cap.resolve(vm, v);
            }
            Err(e) => {
                let _ = cap.reject(vm, e);
            }
        }
        Ok(p)
    })?;
    let b3 = body_rc;
    vm.set_method(obj, "bytes", 0, move |vm, _this, _args| {
        let cap = vm.create_promise()?;
        let p = cap.promise();
        match vm.create_uint8_array(&b3) {
            Ok(arr) => {
                let _ = cap.resolve(vm, arr);
            }
            Err(e) => {
                let _ = cap.reject(vm, e);
            }
        }
        Ok(p)
    })?;
    Ok(obj)
}
