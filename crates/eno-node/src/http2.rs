use crate::events::{attach_emitter_methods, emit_native_event};
use crate::stream_net_http::{make_buffer, to_chunk_bytes};
use crate::tls::{build_ssl_acceptor, build_ssl_connector, parse_tls_opts};
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsRoot, JsValue, JsVm};
use openssl::ssl::Ssl;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_openssl::SslStream;

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const FRAME_DATA: u8 = 0x0;
const FRAME_HEADERS: u8 = 0x1;
const FRAME_RST_STREAM: u8 = 0x3;
const FRAME_SETTINGS: u8 = 0x4;
const FRAME_PING: u8 = 0x6;
const FRAME_GOAWAY: u8 = 0x7;
const FRAME_WINDOW_UPDATE: u8 = 0x8;

const FLAG_END_STREAM: u8 = 0x1;
const FLAG_ACK: u8 = 0x1;
const FLAG_END_HEADERS: u8 = 0x4;
const FLAG_PADDED: u8 = 0x8;
const FLAG_PRIORITY: u8 = 0x20;

const STATIC_TABLE: &[(&str, &str)] = &[
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

fn encode_hpack_int(buf: &mut Vec<u8>, prefix_bits: u8, prefix_mask: u8, mut val: usize) {
    let max_prefix = (1usize << prefix_bits) - 1;
    if val < max_prefix {
        buf.push(prefix_mask | (val as u8));
        return;
    }
    buf.push(prefix_mask | (max_prefix as u8));
    val -= max_prefix;
    while val >= 128 {
        buf.push(((val & 0x7f) as u8) | 0x80);
        val >>= 7;
    }
    buf.push(val as u8);
}

fn encode_hpack_str(buf: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    encode_hpack_int(buf, 7, 0x00, b.len());
    buf.extend_from_slice(b);
}

fn encode_headers(headers: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, val) in headers {
        let lower = name.to_ascii_lowercase();
        if let Some(pos) = STATIC_TABLE
            .iter()
            .position(|&(n, v)| n == lower && !v.is_empty() && v == val)
        {
            encode_hpack_int(&mut out, 7, 0x80, pos + 1);
            continue;
        }
        if let Some(pos) = STATIC_TABLE.iter().position(|&(n, _)| n == lower) {
            encode_hpack_int(&mut out, 4, 0x00, pos + 1);
            encode_hpack_str(&mut out, val);
        } else {
            out.push(0x00);
            encode_hpack_str(&mut out, &lower);
            encode_hpack_str(&mut out, val);
        }
    }
    out
}

fn decode_hpack_int(data: &[u8], pos: &mut usize, prefix_bits: u8) -> Option<usize> {
    if *pos >= data.len() {
        return None;
    }
    let mask = ((1u16 << prefix_bits) - 1) as u8;
    let first = (data[*pos] & mask) as usize;
    *pos += 1;
    if first < usize::from(mask) {
        return Some(first);
    }
    let mut val = first;
    let mut shift = 0u32;
    while *pos < data.len() {
        let b = data[*pos];
        *pos += 1;
        val = val.checked_add(((b & 0x7f) as usize).checked_shl(shift)?)?;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift > 28 {
            return None;
        }
    }
    None
}

fn decode_hpack_str(data: &[u8], pos: &mut usize) -> Option<String> {
    if *pos >= data.len() {
        return None;
    }
    let huffman = (data[*pos] & 0x80) != 0;
    let len = decode_hpack_int(data, pos, 7)?;
    if *pos + len > data.len() {
        return None;
    }
    let slice = &data[*pos..*pos + len];
    *pos += len;
    if huffman {
        // Fallback ASCII lossy representation if an external peer uses Huffman
        Some(String::from_utf8_lossy(slice).into_owned())
    } else {
        Some(String::from_utf8_lossy(slice).into_owned())
    }
}

fn lookup_hpack(dyn_table: &[(String, String)], idx: usize) -> Option<(String, String)> {
    if idx == 0 {
        return None;
    }
    if idx <= STATIC_TABLE.len() {
        let (k, v) = STATIC_TABLE[idx - 1];
        return Some((k.to_string(), v.to_string()));
    }
    let d_idx = idx - 1 - STATIC_TABLE.len();
    dyn_table.get(d_idx).cloned()
}

fn decode_headers(data: &[u8], dyn_table: &mut Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let b = data[pos];
        if (b & 0x80) != 0 {
            let Some(idx) = decode_hpack_int(data, &mut pos, 7) else { break };
            if let Some(pair) = lookup_hpack(dyn_table, idx) {
                out.push(pair);
            }
        } else if (b & 0x40) != 0 {
            let Some(name_idx) = decode_hpack_int(data, &mut pos, 6) else { break };
            let name = if name_idx == 0 {
                let Some(n) = decode_hpack_str(data, &mut pos) else { break };
                n
            } else {
                lookup_hpack(dyn_table, name_idx).map_or_else(String::new, |p| p.0)
            };
            let Some(val) = decode_hpack_str(data, &mut pos) else { break };
            dyn_table.insert(0, (name.clone(), val.clone()));
            if dyn_table.len() > 128 {
                dyn_table.pop();
            }
            out.push((name, val));
        } else if (b & 0xe0) == 0x20 {
            if decode_hpack_int(data, &mut pos, 5).is_none() {
                break;
            }
        } else {
            let Some(name_idx) = decode_hpack_int(data, &mut pos, 4) else { break };
            let name = if name_idx == 0 {
                let Some(n) = decode_hpack_str(data, &mut pos) else { break };
                n
            } else {
                lookup_hpack(dyn_table, name_idx).map_or_else(String::new, |p| p.0)
            };
            let Some(val) = decode_hpack_str(data, &mut pos) else { break };
            out.push((name, val));
        }
    }
    out
}

fn encode_frame(frame_type: u8, flags: u8, stream_id: u32, payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut out = Vec::with_capacity(9 + len);
    out.push(((len >> 16) & 0xff) as u8);
    out.push(((len >> 8) & 0xff) as u8);
    out.push((len & 0xff) as u8);
    out.push(frame_type);
    out.push(flags);
    let sid = stream_id & 0x7fff_ffff;
    out.extend_from_slice(&sid.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

async fn read_frame<R: AsyncRead + Unpin>(rd: &mut R) -> std::io::Result<(u8, u8, u32, Vec<u8>)> {
    let mut hdr = [0u8; 9];
    rd.read_exact(&mut hdr).await?;
    let len = (usize::from(hdr[0]) << 16) | (usize::from(hdr[1]) << 8) | usize::from(hdr[2]);
    let ftype = hdr[3];
    let flags = hdr[4];
    let sid = u32::from_be_bytes([hdr[5] & 0x7f, hdr[6], hdr[7], hdr[8]]);
    let mut payload = vec![0u8; len.min(16 * 1024 * 1024)];
    if len > payload.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "HTTP/2 frame exceeds 16MiB",
        ));
    }
    if len > 0 {
        rd.read_exact(&mut payload).await?;
    }
    Ok((ftype, flags, sid, payload))
}

fn strip_headers_padding_and_priority(flags: u8, payload: &[u8]) -> &[u8] {
    let mut start = 0usize;
    let mut end = payload.len();
    if (flags & FLAG_PADDED) != 0 && !payload.is_empty() {
        let pad_len = usize::from(payload[0]);
        start += 1;
        end = end.saturating_sub(pad_len);
    }
    if (flags & FLAG_PRIORITY) != 0 {
        start = start.saturating_add(5);
    }
    if start > end || end > payload.len() {
        &[]
    } else {
        &payload[start..end]
    }
}

fn pairs_to_js_headers(vm: &JsVm, pairs: &[(String, String)]) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    for (k, v) in pairs {
        vm.set_str(obj, k, v)?;
    }
    Ok(obj)
}

fn js_headers_to_pairs(vm: &JsVm, val: JsValue, defaults: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if val.is_object_like() {
        for k in vm.keys(val).unwrap_or_default() {
            let lower = k.to_ascii_lowercase();
            if let Ok(v) = vm.get(val, &k) {
                if !v.is_undefined() && !v.is_null() {
                    if let Ok(s) = vm.to_utf8(v) {
                        seen.insert(lower.clone());
                        pairs.push((lower, s));
                    }
                }
            }
        }
    }
    for &(dk, dv) in defaults {
        if !seen.contains(dk) {
            pairs.insert(0, (dk.to_string(), dv.to_string()));
        }
    }
    // RFC 7540 requires pseudo-headers (starting with ':') BEFORE regular headers.
    pairs.sort_by_key(|(k, _)| !k.starts_with(':'));
    pairs
}

fn create_h2_stream_object(
    vm: &JsVm,
    stream_id: u32,
    send_frame: Rc<dyn Fn(Vec<u8>)>,
    is_server: bool,
) -> Result<JsValue, JsValue> {
    let stream = vm.create_object();
    attach_emitter_methods(vm, stream)?;
    vm.set(stream, "id", vm.int32(stream_id as i32))?;
    vm.set(stream, "closed", vm.bool(false))?;
    vm.set(stream, "destroyed", vm.bool(false))?;

    if is_server {
        let tx_resp = send_frame.clone();
        vm.set_method(stream, "respond", 0, move |vm, this, args| {
            let h_arg = args.first().copied().unwrap_or_else(JsValue::undefined);
            let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            let end_stream = opts
                .is_object_like()
                .then(|| vm.get(opts, "endStream").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let pairs = js_headers_to_pairs(vm, h_arg, &[(":status", "200")]);
            let block = encode_headers(&pairs);
            let mut flags = FLAG_END_HEADERS;
            if end_stream {
                flags |= FLAG_END_STREAM;
            }
            tx_resp(encode_frame(FRAME_HEADERS, flags, stream_id, &block));
            if end_stream {
                let _ = vm.set(this, "closed", vm.bool(true));
            }
            Ok(vm.undefined())
        })?;
    }

    let tx_w = send_frame.clone();
    vm.set_method(stream, "write", 1, move |vm, _, args| {
        if let Some(&chunk) = args.first() {
            let bytes = to_chunk_bytes(vm, chunk, None)?;
            tx_w(encode_frame(FRAME_DATA, 0, stream_id, &bytes));
        }
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    let tx_e = send_frame.clone();
    vm.set_method(stream, "end", 0, move |vm, this, args| {
        let bytes = if let Some(&chunk) = args.first().filter(|v| !v.is_nullish() && !v.is_function())
        {
            to_chunk_bytes(vm, chunk, None)?
        } else {
            Vec::new()
        };
        tx_e(encode_frame(FRAME_DATA, FLAG_END_STREAM, stream_id, &bytes));
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, this, &[]);
        }
        Ok(this)
    })?;

    let tx_c = send_frame;
    vm.set_method(stream, "close", 0, move |vm, this, args| {
        let code = args
            .first()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as u32;
        tx_c(encode_frame(FRAME_RST_STREAM, 0, stream_id, &code.to_be_bytes()));
        vm.set(this, "closed", vm.bool(true))?;
        emit_native_event(vm, this, "close", &[])?;
        Ok(vm.undefined())
    })?;

    Ok(stream)
}

fn spawn_h2_server_session<S>(
    vm: &JsVm,
    srv_r: JsRoot,
    stream: S,
    host: std::rc::Rc<dyn eno_ext::RuntimeHost>,
) where
    S: AsyncRead + AsyncWrite + Unpin + 'static,
{
    let vm_c = vm.clone();
    host.spawn_local(Box::pin(async move {
        let (mut rd, mut wr) = tokio::io::split(stream);
        let mut preface = [0u8; H2_PREFACE.len()];
        if rd.read_exact(&mut preface).await.is_err() || preface != H2_PREFACE {
            return;
        }
        if wr.write_all(&encode_frame(FRAME_SETTINGS, 0, 0, &[])).await.is_err() {
            return;
        }

        let (tx_out, mut rx_out) = mpsc::unbounded_channel::<Vec<u8>>();
        let (wr_stop_tx, mut wr_stop_rx) = tokio::sync::oneshot::channel::<()>();
        let writer_task = tokio::task::spawn_local(async move {
            loop {
                tokio::select! {
                    biased;
                    maybe_frame = rx_out.recv() => {
                        match maybe_frame {
                            Some(frame_bytes) => {
                                if wr.write_all(&frame_bytes).await.is_err() {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    _ = &mut wr_stop_rx => {
                        while let Ok(frame_bytes) = rx_out.try_recv() {
                            if wr.write_all(&frame_bytes).await.is_err() {
                                break;
                            }
                        }
                        break;
                    }
                }
            }
            let _ = wr.shutdown().await;
        });

        let mut dyn_table: Vec<(String, String)> = Vec::new();
        let mut streams: HashMap<u32, JsRoot> = HashMap::new();
        let tx_sink: Rc<dyn Fn(Vec<u8>)> = {
            let tx_s = tx_out.clone();
            Rc::new(move |b| {
                let _ = tx_s.send(b);
            })
        };

        loop {
            match read_frame(&mut rd).await {
                Ok((ftype, flags, sid, payload)) => match ftype {
                    FRAME_SETTINGS => {
                        if (flags & FLAG_ACK) == 0 {
                            let _ = tx_out.send(encode_frame(FRAME_SETTINGS, FLAG_ACK, 0, &[]));
                        }
                    }
                    FRAME_PING => {
                        if (flags & FLAG_ACK) == 0 && payload.len() == 8 {
                            let _ = tx_out.send(encode_frame(FRAME_PING, FLAG_ACK, 0, &payload));
                        }
                    }
                    FRAME_WINDOW_UPDATE => {}
                    FRAME_GOAWAY => break,
                    FRAME_RST_STREAM => {
                        if let Some(sr) = streams.remove(&sid) {
                            let _ = vm_c.set(sr.value(), "closed", vm_c.bool(true));
                            let _ = emit_native_event(&vm_c, sr.value(), "close", &[]);
                            vm_c.drain_microtasks();
                        }
                    }
                    FRAME_HEADERS => {
                        let block = strip_headers_padding_and_priority(flags, &payload);
                        let pairs = decode_headers(block, &mut dyn_table);
                        if let Ok(stream_obj) =
                            create_h2_stream_object(&vm_c, sid, tx_sink.clone(), true)
                        {
                            let h_obj = pairs_to_js_headers(&vm_c, &pairs)
                                .unwrap_or_else(|_| vm_c.create_object());
                            let sr = stream_obj.root();
                            streams.insert(sid, sr.clone());
                            let _ = emit_native_event(
                                &vm_c,
                                srv_r.value(),
                                "stream",
                                &[stream_obj, h_obj, vm_c.int32(i32::from(flags))],
                            );

                            // Also emit Node compatibility 'request' if registered
                            let has_req_listeners = vm_c
                                .get(srv_r.value(), "listenerCount")
                                .ok()
                                .and_then(|f| {
                                    vm_c.call(f, srv_r.value(), &[vm_c.string("request")]).ok()
                                })
                                .and_then(|n| n.as_f64())
                                .unwrap_or(0.0)
                                > 0.0;
                            if has_req_listeners {
                                let _ = emit_h2_compat_request(
                                    &vm_c,
                                    srv_r.value(),
                                    stream_obj,
                                    &pairs,
                                    (flags & FLAG_END_STREAM) != 0,
                                );
                            }

                            if (flags & FLAG_END_STREAM) != 0 {
                                let _ = emit_native_event(&vm_c, stream_obj, "end", &[]);
                            }
                            vm_c.drain_microtasks();
                        }
                    }
                    FRAME_DATA => {
                        let data = if (flags & FLAG_PADDED) != 0 && !payload.is_empty() {
                            let pad = usize::from(payload[0]);
                            let end = payload.len().saturating_sub(pad);
                            &payload[1..end.max(1)]
                        } else {
                            &payload[..]
                        };
                        if let Some(sr) = streams.get(&sid) {
                            if !data.is_empty() {
                                let buf = make_buffer(&vm_c, data)
                                    .unwrap_or_else(|_| vm_c.undefined());
                                let _ = emit_native_event(&vm_c, sr.value(), "data", &[buf]);
                            }
                            if (flags & FLAG_END_STREAM) != 0 {
                                let _ = emit_native_event(&vm_c, sr.value(), "end", &[]);
                            }
                            vm_c.drain_microtasks();
                        }
                    }
                    _ => {}
                },
                Err(_) => break,
            }
        }
        streams.clear();
        drop(tx_sink);
        drop(tx_out);
        let _ = wr_stop_tx.send(());
        let _ = writer_task.await;
    }));
}

fn emit_h2_compat_request(
    vm: &JsVm,
    srv: JsValue,
    stream_obj: JsValue,
    pairs: &[(String, String)],
    ended: bool,
) -> Result<(), JsValue> {
    let req = vm.create_object();
    attach_emitter_methods(vm, req)?;
    vm.set_str(req, "httpVersion", "2.0")?;
    vm.set(req, "stream", stream_obj)?;
    let headers = vm.create_object();
    let mut method = "GET".to_string();
    let mut url = "/".to_string();
    for (k, v) in pairs {
        if k == ":method" {
            method = v.clone();
        } else if k == ":path" {
            url = v.clone();
        }
        vm.set_str(headers, k, v)?;
    }
    vm.set_str(req, "method", &method)?;
    vm.set_str(req, "url", &url)?;
    vm.set(req, "headers", headers)?;

    // Forward 'data'/'end' from stream_obj to req
    let req_r = req.root();
    let req_r2 = req.root();
    let on_s = vm.get(stream_obj, "on")?;
    let fwd_data = vm.create_function("h2ReqData", 1, move |vm, _, a| {
        let c = a.first().copied().unwrap_or_else(JsValue::undefined);
        emit_native_event(vm, req_r.value(), "data", &[c])?;
        Ok(JsValue::undefined())
    })?;
    let fwd_end = vm.create_function("h2ReqEnd", 0, move |vm, _, _| {
        emit_native_event(vm, req_r2.value(), "end", &[])?;
        Ok(JsValue::undefined())
    })?;
    vm.call(on_s, stream_obj, &[vm.string("data"), fwd_data])?;
    vm.call(on_s, stream_obj, &[vm.string("end"), fwd_end])?;

    let res = vm.create_object();
    attach_emitter_methods(vm, res)?;
    vm.set(res, "stream", stream_obj)?;
    vm.set(res, "statusCode", vm.int32(200))?;
    let out_headers: Rc<RefCell<HashMap<String, String>>> = Rc::new(RefCell::new(HashMap::new()));
    let headers_sent: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));

    let oh_set = out_headers.clone();
    vm.set_method(res, "setHeader", 2, move |vm, this, args| {
        let k = vm.to_utf8(args[0])?.to_ascii_lowercase();
        let v = vm.to_utf8(args[1])?;
        oh_set.borrow_mut().insert(k, v);
        Ok(this)
    })?;

    let oh_wh = out_headers.clone();
    let hs_wh = headers_sent.clone();
    let st_wh = stream_obj.root();
    vm.set_method(res, "writeHead", 1, move |vm, this, args| {
        let code = args[0].as_f64().unwrap_or(200.0) as i32;
        vm.set(this, "statusCode", vm.int32(code))?;
        let mut h = oh_wh.borrow_mut();
        if let Some(&o) = args.get(1).filter(|v| v.is_object_like()) {
            for k in vm.keys(o)? {
                h.insert(k.to_ascii_lowercase(), vm.to_utf8(vm.get(o, &k)?)?);
            }
        }
        if !*hs_wh.borrow() {
            *hs_wh.borrow_mut() = true;
            let resp_obj = vm.create_object();
            vm.set_str(resp_obj, ":status", &code.to_string())?;
            for (k, v) in h.iter() {
                vm.set_str(resp_obj, k, v)?;
            }
            let r_fn = vm.get(st_wh.value(), "respond")?;
            vm.call(r_fn, st_wh.value(), &[resp_obj])?;
        }
        Ok(this)
    })?;

    let oh_end = out_headers;
    let hs_end = headers_sent;
    let st_end = stream_obj.root();
    vm.set_method(res, "end", 0, move |vm, this, args| {
        if !*hs_end.borrow() {
            *hs_end.borrow_mut() = true;
            let code = vm
                .get(this, "statusCode")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(200.0) as i32;
            let resp_obj = vm.create_object();
            vm.set_str(resp_obj, ":status", &code.to_string())?;
            for (k, v) in oh_end.borrow().iter() {
                vm.set_str(resp_obj, k, v)?;
            }
            let r_fn = vm.get(st_end.value(), "respond")?;
            vm.call(r_fn, st_end.value(), &[resp_obj])?;
        }
        let end_fn = vm.get(st_end.value(), "end")?;
        vm.call(end_fn, st_end.value(), args)?;
        Ok(this)
    })?;

    emit_native_event(vm, srv, "request", &[req, res])?;
    if ended {
        emit_native_event(vm, req, "end", &[])?;
    }
    Ok(())
}

fn create_h2_server(vm: &JsVm, args: &[JsValue], secure: bool) -> Result<JsValue, JsValue> {
    let mut opts_val = JsValue::undefined();
    let mut on_req: Option<JsRoot> = None;
    for a in args {
        if a.is_function() {
            on_req = Some(a.root());
        } else if a.is_object_like() {
            opts_val = *a;
        }
    }

    let srv = vm.create_object();
    attach_emitter_methods(vm, srv)?;
    if let Some(cb) = on_req {
        let on_fn = vm.get(srv, "on")?;
        vm.call(on_fn, srv, &[vm.string("request"), cb.value()])?;
    }

    let mut tls_cfg = parse_tls_opts(vm, opts_val);
    if tls_cfg.alpn_protocols.is_empty() {
        tls_cfg.alpn_protocols.push("h2".to_string());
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
        let acceptor = if secure {
            Some(
                build_ssl_acceptor(&tls_cfg)
                    .map_err(|m| vm.create_error(ErrorKind::Error, &m, None))?,
            )
        } else {
            None
        };

        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let std_l = std::net::TcpListener::bind((host_s.as_str(), port))
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("listen failed: {e}"), None))?;
        std_l
            .set_nonblocking(true)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        *ba.borrow_mut() = std_l.local_addr().ok();
        let tcp_l = TcpListener::from_std(std_l)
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
                    acc = tcp_l.accept() => {
                        match acc {
                            Ok((tcp, _)) => {
                                if let Some(acc_ssl) = acceptor.clone() {
                                    let srv_s = srv_r.clone();
                                    let vm_s = vm_c.clone();
                                    let host_s = host_c.clone();
                                    host_c.spawn_local(Box::pin(async move {
                                        let Ok(ssl) = Ssl::new(acc_ssl.context()) else { return; };
                                        let Ok(mut tls_stream) = SslStream::new(ssl, tcp) else { return; };
                                        if std::pin::Pin::new(&mut tls_stream).accept().await.is_ok() {
                                            spawn_h2_server_session(&vm_s, srv_s, tls_stream, host_s);
                                        }
                                    }));
                                } else {
                                    spawn_h2_server_session(&vm_c, srv_r.clone(), tcp, host_c.clone());
                                }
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

enum ClientTxState {
    Connecting(Vec<Vec<u8>>),
    Connected(mpsc::UnboundedSender<Vec<u8>>),
    Closed,
}

fn spawn_client_io<S>(
    vm: JsVm,
    session_r: JsRoot,
    stream: S,
    tx_state: Rc<RefCell<ClientTxState>>,
    client_streams: Rc<RefCell<HashMap<u32, JsRoot>>>,
    ping_cbs: Rc<RefCell<Vec<JsRoot>>>,
    mut close_rx: tokio::sync::watch::Receiver<u8>,
    host: Rc<dyn eno_ext::RuntimeHost>,
    handle_id: u64,
) where
    S: AsyncRead + AsyncWrite + Unpin + 'static,
{
    host.clone().spawn_local(Box::pin(async move {
        let (mut rd, mut wr) = tokio::io::split(stream);
        if wr.write_all(H2_PREFACE).await.is_err()
            || wr.write_all(&encode_frame(FRAME_SETTINGS, 0, 0, &[])).await.is_err()
        {
            *tx_state.borrow_mut() = ClientTxState::Closed;
            host.release_handle(handle_id);
            let err = vm.create_error(ErrorKind::Error, "HTTP/2 handshake failed", None);
            let _ = emit_native_event(&vm, session_r.value(), "error", &[err]);
            return;
        }

        let (tx_out, mut rx_out) = mpsc::unbounded_channel::<Vec<u8>>();
        let pending = match std::mem::replace(&mut *tx_state.borrow_mut(), ClientTxState::Connected(tx_out.clone())) {
            ClientTxState::Connecting(q) => q,
            _ => Vec::new(),
        };
        for frame in pending {
            let _ = tx_out.send(frame);
        }

        let (wr_stop_tx, mut wr_stop_rx) = tokio::sync::oneshot::channel::<()>();
        let writer_task = tokio::task::spawn_local(async move {
            loop {
                tokio::select! {
                    biased;
                    maybe_bytes = rx_out.recv() => {
                        match maybe_bytes {
                            Some(bytes) => {
                                if wr.write_all(&bytes).await.is_err() {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    _ = &mut wr_stop_rx => {
                        while let Ok(bytes) = rx_out.try_recv() {
                            if wr.write_all(&bytes).await.is_err() {
                                break;
                            }
                        }
                        break;
                    }
                }
            }
            let _ = wr.shutdown().await;
        });

        let _ = emit_native_event(&vm, session_r.value(), "connect", &[session_r.value()]);
        vm.drain_microtasks();

        let mut dyn_table: Vec<(String, String)> = Vec::new();
        let mut graceful_deadline: Option<tokio::time::Instant> = None;
        if *close_rx.borrow() == 1 {
            graceful_deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_millis(100));
        }
        loop {
            let mode = *close_rx.borrow();
            if mode == 2 {
                break;
            }
            let frame_res = tokio::select! {
                res = read_frame(&mut rd) => Some(res),
                _ = close_rx.changed() => {
                    let new_mode = *close_rx.borrow();
                    if new_mode == 2 {
                        None
                    } else {
                        if new_mode == 1 && graceful_deadline.is_none() {
                            graceful_deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_millis(100));
                        }
                        continue;
                    }
                }
                _ = async {
                    if let Some(d) = graceful_deadline {
                        tokio::time::sleep_until(d).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => None,
            };
            let Some(frame_res) = frame_res else {
                break;
            };
            match frame_res {
                Ok((ftype, flags, sid, payload)) => match ftype {
                    FRAME_SETTINGS => {
                        if (flags & FLAG_ACK) == 0 {
                            let _ = tx_out.send(encode_frame(FRAME_SETTINGS, FLAG_ACK, 0, &[]));
                        }
                    }
                    FRAME_PING => {
                        if (flags & FLAG_ACK) != 0 {
                            if !ping_cbs.borrow().is_empty() {
                                let cb = ping_cbs.borrow_mut().remove(0);
                                let _ = vm.call(cb.value(), session_r.value(), &[vm.null(), vm.int32(0)]);
                                vm.drain_microtasks();
                            }
                        } else if payload.len() == 8 {
                            let _ = tx_out.send(encode_frame(FRAME_PING, FLAG_ACK, 0, &payload));
                        }
                    }
                    FRAME_HEADERS => {
                        let block = strip_headers_padding_and_priority(flags, &payload);
                        let pairs = decode_headers(block, &mut dyn_table);
                        if let Some(sr) = client_streams.borrow().get(&sid).cloned() {
                            let h_obj = pairs_to_js_headers(&vm, &pairs)
                                .unwrap_or_else(|_| vm.create_object());
                            let _ = emit_native_event(
                                &vm,
                                sr.value(),
                                "response",
                                &[h_obj, vm.int32(i32::from(flags))],
                            );
                            if (flags & FLAG_END_STREAM) != 0 {
                                let _ = emit_native_event(&vm, sr.value(), "end", &[]);
                            }
                            vm.drain_microtasks();
                        }
                    }
                    FRAME_DATA => {
                        let data = if (flags & FLAG_PADDED) != 0 && !payload.is_empty() {
                            let pad = usize::from(payload[0]);
                            let end = payload.len().saturating_sub(pad);
                            &payload[1..end.max(1)]
                        } else {
                            &payload[..]
                        };
                        if let Some(sr) = client_streams.borrow().get(&sid).cloned() {
                            if !data.is_empty() {
                                let buf = make_buffer(&vm, data).unwrap_or_else(|_| vm.undefined());
                                let _ = emit_native_event(&vm, sr.value(), "data", &[buf]);
                            }
                            if (flags & FLAG_END_STREAM) != 0 {
                                let _ = emit_native_event(&vm, sr.value(), "end", &[]);
                            }
                            vm.drain_microtasks();
                        }
                    }
                    FRAME_RST_STREAM => {
                        if let Some(sr) = client_streams.borrow_mut().remove(&sid) {
                            let _ = vm.set(sr.value(), "closed", vm.bool(true));
                            let _ = emit_native_event(&vm, sr.value(), "close", &[]);
                            vm.drain_microtasks();
                        }
                    }
                    FRAME_GOAWAY => break,
                    _ => {}
                },
                Err(_) => break,
            }
        }

        client_streams.borrow_mut().clear();
        *tx_state.borrow_mut() = ClientTxState::Closed;
        drop(tx_out);
        let _ = wr_stop_tx.send(());
        let _ = writer_task.await;
        host.release_handle(handle_id);
        let _ = vm.set(session_r.value(), "closed", vm.bool(true));
        let _ = emit_native_event(&vm, session_r.value(), "close", &[]);
        vm.drain_microtasks();
    }));
}

fn h2_connect(vm: &JsVm, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let authority = args
        .first()
        .and_then(|v| v.as_string())
        .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "http2.connect requires authority URL", None))?;
    let parsed = url::Url::parse(&authority)
        .map_err(|e| vm.create_error(ErrorKind::TypeError, &format!("Invalid URL '{authority}': {e}"), None))?;

    let mut opts_val = JsValue::undefined();
    let mut cb: Option<JsRoot> = None;
    for a in &args[1..] {
        if a.is_function() {
            cb = Some(a.root());
        } else if a.is_object_like() {
            opts_val = *a;
        }
    }

    let scheme = parsed.scheme().to_string();
    let host_str = parsed.host_str().unwrap_or("127.0.0.1").to_string();
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });
    let addr_host = if host_str.contains(':') {
        format!("[{host_str}]")
    } else {
        host_str.clone()
    };
    let authority_header = if parsed.port().is_some() {
        format!("{addr_host}:{port}")
    } else {
        addr_host.clone()
    };

    let session = vm.create_object();
    attach_emitter_methods(vm, session)?;
    vm.set(session, "encrypted", vm.bool(scheme == "https"))?;
    vm.set(session, "closed", vm.bool(false))?;
    vm.set(session, "destroyed", vm.bool(false))?;
    if let Some(c) = cb {
        let on_fn = vm.get(session, "on")?;
        vm.call(on_fn, session, &[vm.string("connect"), c.value()])?;
    }

    let tx_state: Rc<RefCell<ClientTxState>> = Rc::new(RefCell::new(ClientTxState::Connecting(Vec::new())));
    let next_sid: Rc<RefCell<u32>> = Rc::new(RefCell::new(1));
    let client_streams: Rc<RefCell<HashMap<u32, JsRoot>>> = Rc::new(RefCell::new(HashMap::new()));
    let ping_cbs: Rc<RefCell<Vec<JsRoot>>> = Rc::new(RefCell::new(Vec::new()));
    let (close_tx, close_rx) = tokio::sync::watch::channel(0u8);

    let send_raw: Rc<dyn Fn(Vec<u8>)> = {
        let st_ref = tx_state.clone();
        Rc::new(move |bytes: Vec<u8>| match &mut *st_ref.borrow_mut() {
            ClientTxState::Connecting(q) => q.push(bytes),
            ClientTxState::Connected(tx) => {
                let _ = tx.send(bytes);
            }
            ClientTxState::Closed => {}
        })
    };

    let n_sid = next_sid;
    let c_streams = client_streams.clone();
    let send_req = send_raw.clone();
    let scheme_c = scheme.clone();
    let auth_c = authority_header;
    vm.set_method(session, "request", 0, move |vm, _, args| {
        let h_arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let pairs = js_headers_to_pairs(
            vm,
            h_arg,
            &[
                (":method", "GET"),
                (":path", "/"),
                (":scheme", &scheme_c),
                (":authority", &auth_c),
            ],
        );
        let method_val = pairs
            .iter()
            .find(|(k, _)| k == ":method")
            .map_or("GET", |(_, v)| v.as_str());
        let default_end = matches!(method_val, "GET" | "HEAD" | "DELETE" | "OPTIONS");
        let end_stream = if opts.is_object_like() {
            vm.get(opts, "endStream")
                .ok()
                .filter(|v| !v.is_undefined())
                .map_or(default_end, |v| v.to_bool())
        } else {
            default_end
        };

        let sid = {
            let mut s = n_sid.borrow_mut();
            let cur = *s;
            *s += 2;
            cur
        };

        let req_obj = create_h2_stream_object(vm, sid, send_req.clone(), false)?;
        c_streams.borrow_mut().insert(sid, req_obj.root());

        let block = encode_headers(&pairs);
        let mut flags = FLAG_END_HEADERS;
        if end_stream {
            flags |= FLAG_END_STREAM;
        }
        send_req(encode_frame(FRAME_HEADERS, flags, sid, &block));
        Ok(req_obj)
    })?;

    let send_ping = send_raw.clone();
    let p_cbs = ping_cbs.clone();
    vm.set_method(session, "ping", 0, move |vm, _, args| {
        if let Some(&cb) = args.last().filter(|v| v.is_function()) {
            p_cbs.borrow_mut().push(cb.root());
        }
        send_ping(encode_frame(FRAME_PING, 0, 0, &[0; 8]));
        Ok(vm.bool(true))
    })?;

    let send_close = send_raw;
    let ctx_close = close_tx.clone();
    vm.set_method(session, "close", 0, move |vm, this, args| {
        if let Some(cb) = args.first().filter(|v| v.is_function()) {
            if vm.get(this, "closed").ok().is_some_and(|v| v.to_bool()) {
                let _ = vm.call(*cb, this, &[]);
            } else if let Ok(once_fn) = vm.get(this, "once") {
                let _ = vm.call(once_fn, this, &[vm.string("close"), *cb]);
            }
        }
        send_close(encode_frame(FRAME_GOAWAY, 0, 0, &[0; 8]));
        vm.set(this, "closed", vm.bool(true))?;
        let _ = ctx_close.send_if_modified(|v| {
            if *v < 1 {
                *v = 1;
                true
            } else {
                false
            }
        });
        Ok(vm.undefined())
    })?;

    let st_dest = tx_state.clone();
    let ctx_dest = close_tx;
    vm.set_method(session, "destroy", 0, move |vm, this, _| {
        *st_dest.borrow_mut() = ClientTxState::Closed;
        vm.set(this, "destroyed", vm.bool(true))?;
        vm.set(this, "closed", vm.bool(true))?;
        let _ = ctx_dest.send(2);
        Ok(vm.undefined())
    })?;

    let mut tls_cfg = parse_tls_opts(vm, opts_val);
    if tls_cfg.servername.is_none() && host_str.parse::<std::net::IpAddr>().is_err() {
        tls_cfg.servername = Some(host_str.clone());
    }
    if tls_cfg.alpn_protocols.is_empty() {
        tls_cfg.alpn_protocols.push("h2".to_string());
    }

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h_id = host.alloc_handle(true);
    let vm_c = vm.clone();
    let host_c = host.clone();
    let sess_r = session.root();
    let addr = format!("{addr_host}:{port}");
    host.spawn_local(Box::pin(async move {
        let tcp = match TcpStream::connect(&addr).await {
            Ok(s) => s,
            Err(e) => {
                host_c.release_handle(h_id);
                let err = vm_c.create_error(ErrorKind::Error, &format!("connect {addr}: {e}"), Some("ECONNREFUSED"));
                let _ = emit_native_event(&vm_c, sess_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
        };
        if scheme == "https" {
            let connector = match build_ssl_connector(&tls_cfg) {
                Ok(c) => c,
                Err(m) => {
                    host_c.release_handle(h_id);
                    let err = vm_c.create_error(ErrorKind::Error, &m, None);
                    let _ = emit_native_event(&vm_c, sess_r.value(), "error", &[err]);
                    vm_c.drain_microtasks();
                    return;
                }
            };
            let sni = tls_cfg.servername.unwrap_or_else(|| host_str.clone());
            let Ok(cfg) = connector.configure() else { return };
            let Ok(ssl) = cfg.into_ssl(&sni) else { return };
            let Ok(mut tls_stream) = SslStream::new(ssl, tcp) else { return };
            if let Err(e) = std::pin::Pin::new(&mut tls_stream).connect().await {
                host_c.release_handle(h_id);
                let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                let _ = emit_native_event(&vm_c, sess_r.value(), "error", &[err]);
                vm_c.drain_microtasks();
                return;
            }
            spawn_client_io(vm_c, sess_r, tls_stream, tx_state, client_streams, ping_cbs, close_rx, host_c, h_id);
        } else {
            spawn_client_io(vm_c, sess_r, tcp, tx_state, client_streams, ping_cbs, close_rx, host_c, h_id);
        }
    }));

    Ok(session)
}

pub fn register_http2(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "createServer", 0, |vm, _, args| create_h2_server(vm, args, false))?;
    vm.set_method(obj, "createSecureServer", 0, |vm, _, args| create_h2_server(vm, args, true))?;
    vm.set_method(obj, "connect", 1, |vm, _, args| h2_connect(vm, args))?;

    vm.set_method(obj, "getDefaultSettings", 0, |vm, _, _| {
        let s = vm.create_object();
        vm.set(s, "headerTableSize", vm.int32(4096))?;
        vm.set(s, "enablePush", vm.bool(true))?;
        vm.set(s, "initialWindowSize", vm.int32(65535))?;
        vm.set(s, "maxFrameSize", vm.int32(16384))?;
        vm.set(s, "maxConcurrentStreams", vm.int32(4294967295u32 as i32))?;
        vm.set(s, "maxHeaderListSize", vm.int32(65535))?;
        vm.set(s, "maxHeaderSize", vm.int32(65535))?;
        vm.set(s, "enableConnectProtocol", vm.bool(false))?;
        Ok(s)
    })?;
    vm.set_method(obj, "getPackedSettings", 0, |vm, _, _| vm.create_uint8_array(&[0; 36]))?;
    vm.set_method(obj, "getUnpackedSettings", 1, |vm, this, _| {
        let f = vm.get(this, "getDefaultSettings")?;
        vm.call(f, this, &[])
    })?;

    let constants = vm.create_object();
    vm.set(constants, "NGHTTP2_SESSION_SERVER", vm.int32(0))?;
    vm.set(constants, "NGHTTP2_SESSION_CLIENT", vm.int32(1))?;
    vm.set(constants, "NGHTTP2_NO_ERROR", vm.int32(0))?;
    vm.set(constants, "NGHTTP2_PROTOCOL_ERROR", vm.int32(1))?;
    vm.set(constants, "NGHTTP2_CANCEL", vm.int32(8))?;
    vm.set_str(constants, "HTTP2_HEADER_STATUS", ":status")?;
    vm.set_str(constants, "HTTP2_HEADER_METHOD", ":method")?;
    vm.set_str(constants, "HTTP2_HEADER_AUTHORITY", ":authority")?;
    vm.set_str(constants, "HTTP2_HEADER_SCHEME", ":scheme")?;
    vm.set_str(constants, "HTTP2_HEADER_PATH", ":path")?;
    vm.set_str(constants, "HTTP2_HEADER_CONTENT_TYPE", "content-type")?;
    vm.set_str(constants, "HTTP2_HEADER_CONTENT_LENGTH", "content-length")?;
    vm.set(constants, "HTTP_STATUS_OK", vm.int32(200))?;
    vm.set(constants, "HTTP_STATUS_CREATED", vm.int32(201))?;
    vm.set(constants, "HTTP_STATUS_NO_CONTENT", vm.int32(204))?;
    vm.set(constants, "HTTP_STATUS_NOT_FOUND", vm.int32(404))?;
    vm.set(constants, "HTTP_STATUS_INTERNAL_SERVER_ERROR", vm.int32(500))?;
    vm.set(obj, "constants", constants)?;

    let sym = vm.eval_script("Symbol.for('nodejs.util.inspect.sensitiveHeaders')", "<h2_sym>")?;
    vm.set(obj, "sensitiveHeaders", sym)?;

    let h2_req_ctor = vm.create_constructor("Http2ServerRequest", 1, |vm, this, args| {
        if let Some(&stream) = args.first().filter(|v| !v.is_undefined()) {
            vm.set(this, "stream", stream)?;
        }
        vm.set_str(this, "method", "GET")?;
        vm.set_str(this, "url", "/")?;
        vm.set_str(this, "authority", "")?;
        vm.set_str(this, "scheme", "http")?;
        vm.set(this, "headers", vm.create_object())?;
        vm.set(this, "rawHeaders", vm.create_array(&[]))?;
        Ok(this)
    })?;
    vm.set(obj, "Http2ServerRequest", h2_req_ctor)?;

    let h2_res_ctor = vm.create_constructor("Http2ServerResponse", 1, |vm, this, args| {
        if let Some(&stream) = args.first().filter(|v| !v.is_undefined()) {
            vm.set(this, "stream", stream)?;
        }
        vm.set(this, "statusCode", vm.int32(200))?;
        vm.set(this, "headersSent", vm.bool(false))?;
        Ok(this)
    })?;
    vm.set(obj, "Http2ServerResponse", h2_res_ctor)?;

    Ok(obj)
}
