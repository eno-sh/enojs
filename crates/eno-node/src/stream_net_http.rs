use crate::buffer::{decode_string_to_bytes, encode_bytes};
use crate::events::{
    attach_emitter_methods, attach_fast_emitter_methods, emit_fast_native_event, emit_native_event,
    has_any_fast_listener, FastEmitterMode,
};
use eno_ext::http_wire::{
    default_reason, read_http_request_buffered, send_http_request, wants_keep_alive,
    write_http_response_with_keepalive_buffered, WireHttpResponse,
};
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{BufferKind, ErrorKind, JsRoot, JsValue, JsVm, PropDescSpec};
use std::cell::RefCell;
use std::rc::Rc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

pub(crate) fn make_buffer(vm: &JsVm, bytes: &[u8]) -> Result<JsValue, JsValue> {
    crate::buffer::make_buffer_fast(vm, bytes)
}

pub(crate) fn to_chunk_bytes(
    vm: &JsVm,
    val: JsValue,
    enc: Option<&str>,
) -> Result<Vec<u8>, JsValue> {
    if val.is_string() {
        let encoding = enc.unwrap_or("utf8");
        if encoding.eq_ignore_ascii_case("utf8")
            || encoding.eq_ignore_ascii_case("utf-8")
            || encoding.is_empty()
        {
            return vm.with_utf8(val, |s| s.as_bytes().to_vec());
        }
        return vm.with_utf8(val, |s| {
            decode_string_to_bytes(s, encoding)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))
        })?;
    }
    let info = vm.buffer_info(val);
    if info.kind != BufferKind::None
        && (!info.array_buffer.is_object_like() || !vm.is_detached_arraybuffer(info.array_buffer))
    {
        if info.byte_len == 0 {
            return Ok(Vec::new());
        }
        if !info.data.is_null() {
            return Ok(unsafe { std::slice::from_raw_parts(info.data, info.byte_len) }.to_vec());
        }
    }
    vm.with_utf8(val, |s| {
        decode_string_to_bytes(s, enc.unwrap_or("utf8"))
            .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))
    })?
}

// ============================================================================
// node:stream & node:stream/promises
// ============================================================================

fn install_readable_async_iterator(vm: &JsVm, readable_proto: JsValue) -> Result<(), JsValue> {
    let attach = vm.eval_script(
        "(function(proto){\
          if (typeof Symbol !== 'undefined' && Symbol.asyncIterator && !proto[Symbol.asyncIterator]) {\
            proto[Symbol.asyncIterator] = async function*() {\
              const q = [];\
              let ended = false;\
              let err = null;\
              let hasErr = false;\
              let wake = null;\
              if (typeof this.read === 'function') {\
                while (true) {\
                  const c = this.read();\
                  if (c === null || c === undefined) break;\
                  q.push(c);\
                }\
              }\
              if (this.readableEnded || this.complete || this.destroyed) {\
                while (q.length > 0) yield q.shift();\
                return;\
              }\
              const notify = () => { if (wake) { const w = wake; wake = null; w(); } };\
              const onData = (chunk) => { if (chunk !== null && chunk !== undefined) { q.push(chunk); notify(); } };\
              const onEnd = () => { ended = true; notify(); };\
              const onErr = (e) => { err = e; hasErr = true; notify(); };\
              this.on?.('data', onData);\
              this.on?.('end', onEnd);\
              this.on?.('close', onEnd);\
              this.on?.('error', onErr);\
              try {\
                while (true) {\
                  while (q.length > 0) yield q.shift();\
                  if (hasErr) throw err;\
                  if (ended || this.readableEnded || this.complete || this.destroyed) break;\
                  await new Promise((r) => { wake = r; });\
                }\
              } finally {\
                this.off?.('data', onData);\
                this.off?.('end', onEnd);\
                this.off?.('close', onEnd);\
                this.off?.('error', onErr);\
              }\
            };\
          }\
        })",
        "<readable_async_iter>",
    )?;
    vm.call(attach, vm.undefined(), &[readable_proto])?;
    Ok(())
}

/// Ensures shared `Stream`, `Readable`, `Writable`, and `PassThrough` constructors
/// and prototype chains exist once per JS VM so streams satisfy `instanceof`.
pub(crate) fn ensure_stream_ctors(
    vm: &JsVm,
) -> Result<(JsValue, JsValue, JsValue, JsValue), JsValue> {
    let g = vm.global();
    if let Ok(reg) = vm.get(g, "__enoStreamRegistry") {
        if reg.is_object_like() {
            if let (Ok(s), Ok(r), Ok(w), Ok(p)) = (
                vm.get(reg, "Stream"),
                vm.get(reg, "Readable"),
                vm.get(reg, "Writable"),
                vm.get(reg, "PassThrough"),
            ) {
                if s.is_function() && r.is_function() && w.is_function() && p.is_function() {
                    return Ok((s, r, w, p));
                }
            }
        }
    }

    let stream_ctor = vm.create_constructor("Stream", 0, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        Ok(this)
    })?;
    let stream_proto = vm.create_object();
    let emitter_ctor = crate::events::register_events(vm)?;
    let emitter_proto = vm.get(emitter_ctor, "prototype")?;
    let _ = vm.set_prototype(stream_ctor, emitter_ctor)?;
    let _ = vm.set_prototype(stream_proto, emitter_proto)?;
    attach_emitter_methods(vm, stream_proto)?;
    vm.set(stream_ctor, "prototype", stream_proto)?;
    vm.set(stream_proto, "constructor", stream_ctor)?;

    let readable_ctor = vm.create_constructor("Readable", 0, |vm, this, args| {
        init_readable_stream_on(vm, this)?;
        if let Some(&opts) = args.first() {
            if opts.is_object_like() {
                if let Ok(r_fn) = vm.get(opts, "read") {
                    if r_fn.is_function() {
                        let this_r = this.root();
                        let rf = r_fn.root();
                        if let Some(host) = runtime_host(vm) {
                            let hid = host.alloc_handle(true);
                            let vm_c = vm.clone();
                            let host_c = host.clone();
                            host.spawn_local(Box::pin(async move {
                                tokio::task::yield_now().await;
                                host_c.release_handle(hid);
                                let _ = vm_c.call(rf.value(), this_r.value(), &[]);
                                vm_c.drain_microtasks();
                            }));
                        }
                    }
                }
            }
        }
        Ok(this)
    })?;
    let readable_proto = vm.create_object();
    let _ = vm.set_prototype(readable_proto, stream_proto);
    vm.set(readable_proto, "constructor", readable_ctor)?;
    install_readable_prototype_methods(vm, readable_proto)?;
    install_readable_on_hook(vm, readable_proto)?;
    install_readable_async_iterator(vm, readable_proto)?;
    vm.set(readable_ctor, "prototype", readable_proto)?;

    vm.set_method(readable_ctor, "from", 1, |vm, _, args| {
        let rs = create_readable_stream(vm)?;
        let Some(&src) = args.first() else {
            return Ok(rs);
        };
        let mut items = Vec::new();
        if src.is_array() {
            let len = vm.array_len(src).unwrap_or(0);
            for i in 0..len {
                items.push(vm.get_index(src, i as u32)?.root());
            }
        } else if src.is_string() {
            items.push(src.root());
        }
        let rs_r = rs.root();
        if let Some(host) = runtime_host(vm) {
            let hid = host.alloc_handle(true);
            let vm_c = vm.clone();
            let host_c = host.clone();
            host.spawn_local(Box::pin(async move {
                tokio::task::yield_now().await;
                host_c.release_handle(hid);
                let push = vm_c.get(rs_r.value(), "push").ok();
                if let Some(p_fn) = push {
                    for it in items {
                        let _ = vm_c.call(p_fn, rs_r.value(), &[it.value()]);
                    }
                    let _ = vm_c.call(p_fn, rs_r.value(), &[vm_c.null()]);
                }
                vm_c.drain_microtasks();
            }));
        }
        Ok(rs)
    })?;

    let to_web_fn = vm.eval_script(
        "(function(nodeStream){\
          if (!nodeStream) throw new TypeError('Readable.toWeb requires a Readable stream');\
          return new ReadableStream({\
            start(controller){\
              let closed = false;\
              const finish = () => { if (!closed) { closed = true; controller.close(); } };\
              const fail = (err) => { if (!closed) { closed = true; controller.error(err); } };\
              if (typeof nodeStream.read === 'function') {\
                let c;\
                while ((c = nodeStream.read()) !== null && c !== undefined) {\
                  const bytes = c instanceof Uint8Array ? c : Buffer.from(c);\
                  if (bytes.byteLength > 0) controller.enqueue(bytes);\
                }\
              }\
              if (nodeStream.readableEnded || nodeStream.complete) {\
                finish();\
                return;\
              }\
              nodeStream.on('data', (chunk) => {\
                if (closed || chunk == null) return;\
                const bytes = chunk instanceof Uint8Array ? chunk : Buffer.from(chunk);\
                controller.enqueue(bytes);\
              });\
              nodeStream.once?.('end', finish) || nodeStream.on('end', finish);\
              nodeStream.once?.('error', fail) || nodeStream.on('error', fail);\
              if (typeof nodeStream.resume === 'function') nodeStream.resume();\
            },\
            cancel(){ nodeStream.destroy?.(); }\
          });\
        })",
        "<readable_to_web>",
    )?;
    vm.set(readable_ctor, "toWeb", to_web_fn)?;
    vm.set_method(readable_ctor, "isDisturbed", 1, |vm, _, args| {
        let Some(&st) = args.first().filter(|v| v.is_object_like()) else {
            return Ok(vm.bool(false));
        };
        let did_read = vm
            .get(st, "readableDidRead")
            .ok()
            .is_some_and(|v| v.to_bool());
        let aborted = vm
            .get(st, "readableAborted")
            .ok()
            .is_some_and(|v| v.to_bool());
        Ok(vm.bool(did_read || aborted))
    })?;

    let writable_ctor = vm.create_constructor("Writable", 0, |vm, this, args| {
        attach_emitter_methods(vm, this)?;
        vm.set(this, "writable", vm.bool(true))?;
        let custom_write = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|o| vm.get(*o, "write").ok())
            .filter(|v| v.is_function())
            .map(|v| v.root());
        let custom_final = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|o| vm.get(*o, "final").ok())
            .filter(|v| v.is_function())
            .map(|v| v.root());

        vm.set_method(this, "write", 1, move |vm, this, w_args| {
            let chunk = w_args.first().copied().unwrap_or_else(JsValue::undefined);
            let enc = w_args
                .get(1)
                .filter(|v| v.is_string())
                .copied()
                .unwrap_or_else(|| vm.string("utf8"));
            let cb = w_args
                .last()
                .filter(|v| v.is_function())
                .copied()
                .unwrap_or_else(|| {
                    vm.create_function("noop", 0, |vm, _, _| Ok(vm.undefined()))
                        .unwrap()
                });
            if let Some(cw) = &custom_write {
                vm.call(cw.value(), this, &[chunk, enc, cb])?;
            } else {
                let _ = vm.call(cb, vm.undefined(), &[]);
            }
            Ok(vm.bool(true))
        })?;
        vm.set_method(this, "end", 0, move |vm, this, e_args| {
            if let Some(&chunk) = e_args
                .first()
                .filter(|v| !v.is_nullish() && !v.is_function())
            {
                let w = vm.get(this, "write")?;
                let _ = vm.call(w, this, &[chunk])?;
            }
            let this_r = this.root();
            let done_cb = e_args
                .last()
                .filter(|v| v.is_function())
                .copied()
                .map(|v| v.root());
            let finish = vm.create_function("finishCb", 0, move |vm, _, _| {
                let _ = emit_native_event(vm, this_r.value(), "finish", &[]);
                let _ = emit_native_event(vm, this_r.value(), "close", &[]);
                if let Some(c) = &done_cb {
                    let _ = vm.call(c.value(), vm.undefined(), &[]);
                }
                Ok(vm.undefined())
            })?;
            if let Some(cf) = &custom_final {
                vm.call(cf.value(), this, &[finish])?;
            } else {
                vm.call(finish, vm.undefined(), &[])?;
            }
            Ok(this)
        })?;
        Ok(this)
    })?;
    let writable_proto = vm.create_object();
    let _ = vm.set_prototype(writable_proto, stream_proto);
    vm.set(writable_proto, "constructor", writable_ctor)?;
    vm.set(writable_ctor, "prototype", writable_proto)?;

    let pass_ctor = vm.create_constructor("PassThrough", 0, |vm, this, args| {
        init_readable_stream_on(vm, this)?;
        vm.set(this, "writable", vm.bool(true))?;
        let transform_fn = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|o| vm.get(*o, "transform").ok())
            .filter(|v| v.is_function())
            .map(|v| v.root());
        let flush_fn = args
            .first()
            .filter(|v| v.is_object_like())
            .and_then(|o| vm.get(*o, "flush").ok())
            .filter(|v| v.is_function())
            .map(|v| v.root());

        vm.set_method(this, "write", 1, move |vm, this, w_args| {
            let chunk = w_args.first().copied().unwrap_or_else(JsValue::undefined);
            let enc = w_args
                .get(1)
                .filter(|v| v.is_string())
                .copied()
                .unwrap_or_else(|| vm.string("utf8"));
            let cb = w_args
                .last()
                .filter(|v| v.is_function())
                .copied()
                .map(|v| v.root());

            if let Some(tf) = &transform_fn {
                let this_r = this.root();
                let done = vm.create_function("transformCb", 2, move |vm, _, cb_args| {
                    if let Some(&err) = cb_args.first().filter(|v| !v.is_nullish()) {
                        let _ = emit_native_event(vm, this_r.value(), "error", &[err]);
                    } else if let Some(&out_chunk) = cb_args.get(1).filter(|v| !v.is_undefined()) {
                        let push = vm.get(this_r.value(), "push")?;
                        let _ = vm.call(push, this_r.value(), &[out_chunk]);
                    }
                    if let Some(c) = &cb {
                        let _ = vm.call(c.value(), vm.undefined(), &[]);
                    }
                    Ok(vm.undefined())
                })?;
                vm.call(tf.value(), this, &[chunk, enc, done])?;
            } else {
                let push = vm.get(this, "push")?;
                vm.call(push, this, &[chunk])?;
                if let Some(c) = &cb {
                    let _ = vm.call(c.value(), vm.undefined(), &[]);
                }
            }
            Ok(vm.bool(true))
        })?;

        vm.set_method(this, "end", 0, move |vm, this, e_args| {
            if let Some(&chunk) = e_args
                .first()
                .filter(|v| !v.is_nullish() && !v.is_function())
            {
                let w = vm.get(this, "write")?;
                let _ = vm.call(w, this, &[chunk])?;
            }
            let this_r = this.root();
            let done_cb = e_args
                .last()
                .filter(|v| v.is_function())
                .copied()
                .map(|v| v.root());
            let finish = vm.create_function("finishCb", 2, move |vm, _, cb_args| {
                if let Some(&err) = cb_args.first().filter(|v| !v.is_nullish()) {
                    let _ = emit_native_event(vm, this_r.value(), "error", &[err]);
                } else if let Some(&tail) = cb_args.get(1).filter(|v| !v.is_undefined()) {
                    let push = vm.get(this_r.value(), "push")?;
                    let _ = vm.call(push, this_r.value(), &[tail]);
                }
                let _ = emit_native_event(vm, this_r.value(), "finish", &[]);
                let push = vm.get(this_r.value(), "push")?;
                let _ = vm.call(push, this_r.value(), &[vm.null()]);
                if let Some(callback) = &done_cb {
                    let _ = vm.call(callback.value(), vm.undefined(), &[]);
                }
                Ok(vm.undefined())
            })?;
            if let Some(flush) = &flush_fn {
                vm.call(flush.value(), this, &[finish])?;
            } else {
                vm.call(finish, vm.undefined(), &[])?;
            }
            Ok(this)
        })?;
        Ok(this)
    })?;
    let pass_proto = vm.create_object();
    let _ = vm.set_prototype(pass_proto, readable_proto);
    vm.set(pass_proto, "constructor", pass_ctor)?;
    vm.set(pass_ctor, "prototype", pass_proto)?;

    let reg = vm.create_object();
    vm.set(reg, "Stream", stream_ctor)?;
    vm.set(reg, "Readable", readable_ctor)?;
    vm.set(reg, "Writable", writable_ctor)?;
    vm.set(reg, "PassThrough", pass_ctor)?;
    let _ = vm.define_readonly(g, "__enoStreamRegistry", reg, false);

    Ok((stream_ctor, readable_ctor, writable_ctor, pass_ctor))
}

/// Attaches the shared `Writable.prototype` onto `obj` so `obj instanceof stream.Writable` holds.
pub(crate) fn set_writable_prototype(vm: &JsVm, obj: JsValue) -> Result<(), JsValue> {
    let (_, _, writable_ctor, _) = ensure_stream_ctors(vm)?;
    if let Ok(proto) = vm.get(writable_ctor, "prototype") {
        let _ = vm.set_prototype(obj, proto);
    }
    Ok(())
}

/// Populates Readable stream properties, queue state, and methods onto an existing JS object `s`.
fn init_readable_stream_on(vm: &JsVm, s: JsValue) -> Result<(), JsValue> {
    // Readable instances already inherit EventEmitter methods through
    // Readable.prototype -> Stream.prototype. Reinstalling them as own
    // properties here creates a fresh set of native JS functions for every
    // stream (including every incoming HTTP request).
    vm.set(s, "__enoReadableQueue", vm.create_array(&[]))?;
    vm.set(s, "__enoReadableEnded", vm.bool(false))?;
    vm.set(s, "__enoReadableEndEmitted", vm.bool(false))?;
    vm.set(s, "readable", vm.bool(true))?;
    vm.set(s, "readableEnded", vm.bool(false))?;
    vm.set(s, "destroyed", vm.bool(false))?;

    Ok(())
}

fn install_readable_prototype_methods(vm: &JsVm, proto: JsValue) -> Result<(), JsValue> {
    vm.set_shared_method(proto, "push", 1, |vm, this, args| {
        let val = args.first().copied().unwrap_or_else(JsValue::null);

        if val.is_null() {
            vm.set(this, "__enoReadableEnded", vm.bool(true))?;
            let queue_empty = vm
                .get(this, "__enoReadableQueue")
                .ok()
                .filter(|queue| queue.is_array())
                .map_or(true, |queue| vm.array_len(queue).unwrap_or(0) == 0);
            let end_emitted = vm
                .get(this, "__enoReadableEndEmitted")
                .ok()
                .is_some_and(|value| value.to_bool());
            let has_event_listener = crate::events::has_any_listener(vm, this, &["data", "end"]);
            if queue_empty && !end_emitted && has_event_listener {
                vm.set(this, "__enoReadableEndEmitted", vm.bool(true))?;
                let _ = vm.set(this, "readableEnded", vm.bool(true));
                let _ = vm.set(this, "complete", vm.bool(true));
                emit_native_event(vm, this, "end", &[])?;
            }
            return Ok(vm.bool(false));
        }

        if !emit_native_event(vm, this, "data", &[val])? {
            let queue = match vm
                .get(this, "__enoReadableQueue")
                .ok()
                .filter(|queue| queue.is_array())
            {
                Some(queue) => queue,
                None => {
                    let queue = vm.create_array(&[]);
                    vm.set(this, "__enoReadableQueue", queue)?;
                    queue
                }
            };
            let len = vm.array_len(queue).unwrap_or(0);
            vm.set_index(queue, len as u32, val)?;
        }
        Ok(vm.bool(true))
    })?;
    vm.set_shared_method(proto, "read", 0, |vm, this, _| {
        let queue = vm
            .get(this, "__enoReadableQueue")
            .ok()
            .filter(|queue| queue.is_array());
        let len = queue.map_or(0, |queue| vm.array_len(queue).unwrap_or(0));
        let chunk = if len == 0 {
            None
        } else if let Some(queue) = queue {
            let chunk = vm.get_index(queue, 0)?.root();
            let remaining = (1..len)
                .map(|index| vm.get_index(queue, index as u32))
                .collect::<Result<Vec<_>, _>>()?;
            vm.set(this, "__enoReadableQueue", vm.create_array(&remaining))?;
            Some(chunk)
        } else {
            None
        };
        let ended = vm
            .get(this, "__enoReadableEnded")
            .ok()
            .is_some_and(|value| value.to_bool());
        let end_emitted = vm
            .get(this, "__enoReadableEndEmitted")
            .ok()
            .is_some_and(|value| value.to_bool());
        let emit_eof = len <= 1 && ended && !end_emitted;
        if emit_eof {
            vm.set(this, "__enoReadableEndEmitted", vm.bool(true))?;
            let _ = vm.set(this, "readableEnded", vm.bool(true));
            let _ = vm.set(this, "complete", vm.bool(true));
            let _ = emit_native_event(vm, this, "end", &[]);
        }
        Ok(chunk.map_or_else(|| vm.null(), |value| value.value()))
    })?;
    vm.set_shared_method(proto, "resume", 0, |vm, this, _| {
        let queue = vm
            .get(this, "__enoReadableQueue")
            .ok()
            .filter(|queue| queue.is_array());
        let len = queue.map_or(0, |queue| vm.array_len(queue).unwrap_or(0));
        let drained = if let Some(queue) = queue {
            let drained = (0..len)
                .map(|index| vm.get_index(queue, index as u32).map(JsValue::root))
                .collect::<Result<Vec<_>, _>>()?;
            vm.set(this, "__enoReadableQueue", vm.create_array(&[]))?;
            drained
        } else {
            Vec::new()
        };
        let ended = vm
            .get(this, "__enoReadableEnded")
            .ok()
            .is_some_and(|value| value.to_bool());
        let end_emitted = vm
            .get(this, "__enoReadableEndEmitted")
            .ok()
            .is_some_and(|value| value.to_bool());
        let emit_eof = ended && !end_emitted;
        if emit_eof {
            vm.set(this, "__enoReadableEndEmitted", vm.bool(true))?;
        }
        for chunk in drained {
            let _ = emit_native_event(vm, this, "data", &[chunk.value()]);
        }
        if emit_eof {
            let _ = vm.set(this, "readableEnded", vm.bool(true));
            let _ = vm.set(this, "complete", vm.bool(true));
            let _ = emit_native_event(vm, this, "end", &[]);
        }
        Ok(this)
    })?;
    vm.set_shared_method(proto, "pipe", 1, |vm, this, args| {
        let Some(&dest) = args.first() else {
            return vm.throw_type_error("pipe requires a Writable stream");
        };
        let queue = vm
            .get(this, "__enoReadableQueue")
            .ok()
            .filter(|queue| queue.is_array());
        let len = queue.map_or(0, |queue| vm.array_len(queue).unwrap_or(0));
        let queued = if let Some(queue) = queue {
            let queued = (0..len)
                .map(|index| vm.get_index(queue, index as u32).map(JsValue::root))
                .collect::<Result<Vec<_>, _>>()?;
            vm.set(this, "__enoReadableQueue", vm.create_array(&[]))?;
            queued
        } else {
            Vec::new()
        };
        for chunk in queued {
            let w = vm.get(dest, "write")?;
            let _ = vm.call(w, dest, &[chunk.value()])?;
        }
        let dest_d = dest.root();
        let on_data = vm.create_function("pipeData", 1, move |vm, _, a| {
            let w = vm.get(dest_d.value(), "write")?;
            let chunk = a.first().copied().unwrap_or_else(JsValue::undefined);
            vm.call(w, dest_d.value(), &[chunk])?;
            Ok(vm.undefined())
        })?;
        let dest_e = dest.root();
        let on_end = vm.create_function("pipeEnd", 0, move |vm, _, _| {
            let e = vm.get(dest_e.value(), "end")?;
            vm.call(e, dest_e.value(), &[])?;
            Ok(vm.undefined())
        })?;
        let on_fn = vm.get(this, "on")?;
        vm.call(on_fn, this, &[vm.string("data"), on_data])?;
        vm.call(on_fn, this, &[vm.string("end"), on_end])?;
        let ended = vm
            .get(this, "__enoReadableEnded")
            .ok()
            .is_some_and(|value| value.to_bool());
        if ended {
            let e = vm.get(dest, "end")?;
            let _ = vm.call(e, dest, &[]);
        }
        Ok(dest)
    })?;
    vm.set_shared_method(proto, "pause", 0, |_, this, _| Ok(this))?;
    vm.set_shared_method(proto, "setEncoding", 1, |_, this, _| Ok(this))?;
    vm.set_shared_method(proto, "destroy", 0, |vm, this, args| {
        vm.set(this, "destroyed", vm.bool(true))?;
        if let Some(&err) = args.first().filter(|v| !v.is_nullish()) {
            let _ = emit_native_event(vm, this, "error", &[err]);
        }
        let _ = emit_native_event(vm, this, "close", &[]);
        Ok(this)
    })?;
    Ok(())
}

fn install_readable_on_hook(vm: &JsVm, proto: JsValue) -> Result<(), JsValue> {
    // Install this once on Readable.prototype instead of compiling a script and
    // allocating two wrapper functions for every incoming HTTP request.
    let hook_on = vm.eval_script(
        "(function(s){\
          const origOn = s.on;\
          const wrap = function(ev, fn){\
            const ret = origOn.call(this, ev, fn);\
            if (ev === 'data' && !this.__enoReadableDeferredPush && !this._resumedOnData) {\
              this._resumedOnData = true;\
              queueMicrotask(() => { this._resumedOnData = false; this.resume?.(); });\
            }\
            return ret;\
          };\
          s.on = wrap;\
          s.addListener = wrap;\
        })",
        "<readable_on_hook>",
    )?;
    vm.call(hook_on, vm.undefined(), &[proto])?;
    Ok(())
}

/// Creates a new `Readable` stream object inheriting from the per-VM `Readable.prototype`.
pub fn create_readable_stream(vm: &JsVm) -> Result<JsValue, JsValue> {
    let (_, readable_ctor, _, _) = ensure_stream_ctors(vm)?;
    let s = vm.create_object();
    if let Ok(proto) = vm.get(readable_ctor, "prototype") {
        let _ = vm.set_prototype(s, proto);
    }
    init_readable_stream_on(vm, s)?;
    Ok(s)
}

pub fn create_file_write_stream(vm: &JsVm, path: String) -> Result<JsValue, JsValue> {
    let s = vm.create_object();
    let _ = set_writable_prototype(vm, s);
    attach_emitter_methods(vm, s)?;
    let buf: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    vm.set(s, "writable", vm.bool(true))?;
    vm.set_str(s, "path", &path)?;

    let b_write = buf.clone();
    vm.set_method(s, "write", 1, move |vm, _, args| {
        if let Some(&chunk) = args.first() {
            let enc = args.get(1).and_then(|v| v.as_string());
            let bytes = to_chunk_bytes(vm, chunk, enc.as_deref())?;
            b_write.borrow_mut().extend_from_slice(&bytes);
        }
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    let b_end = buf;
    vm.set_method(s, "end", 0, move |vm, this, args| {
        if let Some(&chunk) = args.first().filter(|v| !v.is_nullish() && !v.is_function()) {
            let enc = args.get(1).and_then(|v| v.as_string());
            let bytes = to_chunk_bytes(vm, chunk, enc.as_deref())?;
            b_end.borrow_mut().extend_from_slice(&bytes);
        }
        let bytes = std::mem::take(&mut *b_end.borrow_mut());
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        let path_c = path.clone();
        let this_r = this.root();
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            let res = tokio::fs::write(&path_c, &bytes).await;
            host_c.release_handle(h);
            match res {
                Ok(_) => {
                    let _ = emit_native_event(&vm_c, this_r.value(), "finish", &[]);
                    let _ = emit_native_event(&vm_c, this_r.value(), "close", &[]);
                    if let Some(callback) = cb {
                        let _ = vm_c.call(callback.value(), vm_c.undefined(), &[]);
                    }
                }
                Err(e) => {
                    let err =
                        vm_c.create_error(ErrorKind::Error, &format!("{e}: '{path_c}'"), None);
                    let _ = emit_native_event(&vm_c, this_r.value(), "error", &[err]);
                    if let Some(callback) = cb {
                        let _ = vm_c.call(callback.value(), vm_c.undefined(), &[err]);
                    }
                }
            }
            vm_c.drain_microtasks();
        }));
        Ok(this)
    })?;

    Ok(s)
}

pub fn register_stream(vm: &JsVm, promises_only: bool) -> Result<JsValue, JsValue> {
    if promises_only {
        let sp = vm.create_object();
        vm.set_method(sp, "pipeline", 2, |vm, _, args| {
            let cap = vm.create_promise()?;
            let p = cap.promise();
            let cap_rc = Rc::new(RefCell::new(Some(cap)));
            if let Err(err) = wire_pipeline(vm, args, Some(cap_rc.clone())) {
                if let Some(c) = cap_rc.borrow_mut().take() {
                    let _ = c.reject(vm, err);
                }
            }
            Ok(p)
        })?;
        vm.set_method(sp, "finished", 1, |vm, _, args| {
            let Some(&stream) = args.first() else {
                return vm.throw_type_error("finished requires a stream");
            };
            let cap = vm.create_promise()?;
            let p = cap.promise();
            let cap_rc = Rc::new(RefCell::new(Some(cap)));
            wire_finished(vm, stream, cap_rc)?;
            Ok(p)
        })?;
        return Ok(sp);
    }

    let (stream_ctor, readable_ctor, writable_ctor, pass_ctor) = ensure_stream_ctors(vm)?;
    let stream_obj = stream_ctor;
    vm.set(stream_obj, "Stream", stream_ctor)?;
    vm.set(stream_obj, "Readable", readable_ctor)?;
    vm.set(stream_obj, "Writable", writable_ctor)?;
    vm.set(stream_obj, "Duplex", pass_ctor)?;
    vm.set(stream_obj, "Transform", pass_ctor)?;
    vm.set(stream_obj, "PassThrough", pass_ctor)?;
    vm.set(stream_obj, "promises", register_stream(vm, true)?)?;

    vm.set_method(stream_obj, "pipeline", 2, |vm, _, args| {
        let last = args.last().copied().unwrap_or_else(JsValue::undefined);
        if last.is_function() {
            let cap = vm.create_promise()?;
            let cap_rc = Rc::new(RefCell::new(Some(cap)));
            let res = wire_pipeline(vm, &args[..args.len() - 1], Some(cap_rc));
            let cb_r = last.root();
            if let Err(err) = res {
                let _ = vm.call(cb_r.value(), vm.undefined(), &[err]);
            } else {
                let _ = vm.call(cb_r.value(), vm.undefined(), &[vm.null()]);
            }
            return Ok(args[args.len() - 2]);
        }
        wire_pipeline(vm, args, None)?;
        Ok(last)
    })?;

    vm.set_method(stream_obj, "finished", 2, |vm, _, args| {
        let Some(&stream) = args.first() else {
            return vm.throw_type_error("finished requires stream");
        };
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        let cap = vm.create_promise()?;
        let cap_rc = Rc::new(RefCell::new(Some(cap)));
        wire_finished(vm, stream, cap_rc.clone())?;
        if let Some(callback) = cb {
            let p = cap_rc.borrow().as_ref().unwrap().promise();
            let then_fn = vm.get(p, "then")?;
            let c1 = callback.clone();
            let on_ok = vm.create_function("finOk", 0, move |vm, _, _| {
                let _ = vm.call(c1.value(), vm.undefined(), &[vm.null()]);
                Ok(vm.undefined())
            })?;
            let on_err = vm.create_function("finErr", 1, move |vm, _, a| {
                let e = a.first().copied().unwrap_or_else(JsValue::undefined);
                let _ = vm.call(callback.value(), vm.undefined(), &[e]);
                Ok(vm.undefined())
            })?;
            let _ = vm.call(then_fn, p, &[on_ok, on_err]);
        }
        Ok(vm.create_function("cleanup", 0, |vm, _, _| Ok(vm.undefined()))?)
    })?;

    Ok(stream_obj)
}

pub fn register_stream_web(vm: &JsVm) -> Result<JsValue, JsValue> {
    install_fetch_globals(vm)?;
    let g = vm.global();
    let obj = vm.create_object();
    for name in [
        "ReadableStream",
        "WritableStream",
        "TransformStream",
        "ByteLengthQueuingStrategy",
        "CountQueuingStrategy",
    ] {
        if let Ok(v) = vm.get(g, name) {
            if !v.is_undefined() {
                vm.set(obj, name, v)?;
            }
        }
    }
    Ok(obj)
}

fn wire_pipeline(
    vm: &JsVm,
    streams: &[JsValue],
    cap: Option<Rc<RefCell<Option<eno_js::JsPromiseCap>>>>,
) -> Result<(), JsValue> {
    if streams.len() < 2 {
        return vm.throw_type_error("pipeline requires at least 2 streams");
    }
    for pair in streams.windows(2) {
        let src = pair[0];
        let dst = pair[1];
        let pipe = vm.get(src, "pipe")?;
        vm.call(pipe, src, &[dst])?;
    }
    if let Some(c) = cap {
        let last = *streams.last().unwrap();
        wire_finished(vm, last, c)?;
    }
    Ok(())
}

fn wire_finished(
    vm: &JsVm,
    stream: JsValue,
    cap: Rc<RefCell<Option<eno_js::JsPromiseCap>>>,
) -> Result<(), JsValue> {
    let once_fn = vm.get(stream, "once")?;
    for ev in ["finish", "end", "close"] {
        let c_ok = cap.clone();
        let fn_ok = vm.create_function("onStreamDone", 0, move |vm, _, _| {
            if let Some(c) = c_ok.borrow_mut().take() {
                let _ = c.resolve(vm, vm.undefined());
            }
            Ok(vm.undefined())
        })?;
        vm.call(once_fn, stream, &[vm.string(ev), fn_ok])?;
    }
    let c_err = cap;
    let fn_err = vm.create_function("onStreamErr", 1, move |vm, _, a| {
        if let Some(c) = c_err.borrow_mut().take() {
            let e = a.first().copied().unwrap_or_else(JsValue::undefined);
            let _ = c.reject(vm, e);
        }
        Ok(vm.undefined())
    })?;
    vm.call(once_fn, stream, &[vm.string("error"), fn_err])?;
    Ok(())
}

/// Registers `node:stream/consumers` helpers (`text`, `json`, `buffer`, `arrayBuffer`, `bytes`, `blob`).
pub fn register_stream_consumers(vm: &JsVm) -> Result<JsValue, JsValue> {
    vm.eval_script(
        r#"
(function() {
  const enc = typeof TextEncoder !== "undefined" ? new TextEncoder() : null;
  function toBytes(chunk) {
    if (chunk == null) return new Uint8Array(0);
    if (chunk instanceof Uint8Array) return chunk;
    if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
    if (ArrayBuffer.isView(chunk)) return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    if (typeof chunk === "string") {
      if (typeof Buffer !== "undefined") return Buffer.from(chunk, "utf8");
      if (enc) return enc.encode(chunk);
    }
    const s = String(chunk);
    return typeof Buffer !== "undefined" ? Buffer.from(s, "utf8") : enc.encode(s);
  }
  function concatChunks(chunks) {
    let total = 0;
    for (let i = 0; i < chunks.length; i++) total += chunks[i].byteLength;
    const out = new Uint8Array(total);
    let offset = 0;
    for (let i = 0; i < chunks.length; i++) {
      out.set(chunks[i], offset);
      offset += chunks[i].byteLength;
    }
    return out;
  }
  async function collectBytes(stream) {
    if (stream == null) throw new TypeError("Cannot consume null or undefined stream");
    if (stream instanceof ArrayBuffer || ArrayBuffer.isView(stream) || typeof stream === "string") {
      return toBytes(stream);
    }
    const chunks = [];
    if (typeof stream.getReader === "function") {
      const reader = stream.getReader();
      try {
        while (true) {
          const res = await reader.read();
          if (res.done) break;
          if (res.value !== undefined) chunks.push(toBytes(res.value));
        }
      } finally {
        try { reader.releaseLock(); } catch {}
      }
      return concatChunks(chunks);
    }
    if (typeof stream[Symbol.asyncIterator] === "function") {
      for await (const chunk of stream) {
        if (chunk !== undefined) chunks.push(toBytes(chunk));
      }
      return concatChunks(chunks);
    }
    if (typeof stream.on === "function") {
      await new Promise((resolve, reject) => {
        let settled = false;
        const finish = () => {
          if (!settled) { settled = true; resolve(); }
        };
        const fail = (err) => {
          if (!settled) { settled = true; reject(err); }
        };
        stream.on("data", (chunk) => {
          if (chunk !== undefined) chunks.push(toBytes(chunk));
        });
        if (typeof stream.once === "function") {
          stream.once("end", finish);
          stream.once("close", finish);
          stream.once("error", fail);
        } else {
          stream.on("end", finish);
          stream.on("error", fail);
        }
        if (typeof stream.resume === "function") stream.resume();
      });
      return concatChunks(chunks);
    }
    if (typeof stream[Symbol.iterator] === "function") {
      for (const chunk of stream) {
        if (chunk !== undefined) chunks.push(toBytes(chunk));
      }
      return concatChunks(chunks);
    }
    throw new TypeError("Object is not consumable as a stream");
  }
  async function bytes(stream) {
    return collectBytes(stream);
  }
  async function arrayBuffer(stream) {
    const b = await collectBytes(stream);
    return b.byteOffset === 0 && b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer;
  }
  async function buffer(stream) {
    const b = await collectBytes(stream);
    return typeof Buffer !== "undefined" ? Buffer.from(b.buffer, b.byteOffset, b.byteLength) : b;
  }
  async function text(stream) {
    const b = await collectBytes(stream);
    if (typeof Buffer !== "undefined") return Buffer.from(b.buffer, b.byteOffset, b.byteLength).toString("utf8");
    return new TextDecoder().decode(b);
  }
  async function json(stream) {
    return JSON.parse(await text(stream));
  }
  async function blob(stream) {
    const b = await collectBytes(stream);
    if (typeof Blob !== "undefined") return new Blob([b]);
    throw new Error("Blob is not available");
  }
  return { arrayBuffer, blob, buffer, bytes, json, text };
})()
"#,
        "<stream_consumers>",
    )
}

// ============================================================================
// node:net
// ============================================================================

pub fn register_net(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let socket_ctor = vm.create_constructor("Socket", 0, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        vm.set(this, "destroyed", vm.bool(false))?;
        Ok(this)
    })?;

    let sc_r = socket_ctor.root();
    vm.set_method(socket_ctor, "prototype", 0, |vm, _, _| Ok(vm.undefined()))?;
    let connect_impl = vm.create_function("connect", 1, move |vm, _, args| {
        let sock = vm.create_object();
        attach_emitter_methods(vm, sock)?;
        let (host_str, port) = parse_net_connect_args(vm, args)?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        if let Some(c) = &cb {
            let on_fn = vm.get(sock, "once")?;
            let _ = vm.call(on_fn, sock, &[vm.string("connect"), c.value()]);
        }
        setup_client_socket(vm, sock, &host_str, port)?;
        let _ = &sc_r;
        Ok(sock)
    })?;

    let server_ctor = vm.create_constructor("Server", 0, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        Ok(this)
    })?;

    vm.set_method(obj, "createServer", 0, |vm, _, args| {
        let listener_cb = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        create_net_server(vm, listener_cb)
    })?;
    vm.set(obj, "Socket", socket_ctor)?;
    vm.set(obj, "Server", server_ctor)?;
    vm.set(obj, "connect", connect_impl)?;
    vm.set(obj, "createConnection", connect_impl)?;

    vm.set_method(obj, "isIP", 1, |vm, _, args| {
        let s = args.first().and_then(|v| v.as_string()).unwrap_or_default();
        let code = if s.parse::<std::net::Ipv4Addr>().is_ok() {
            4
        } else if s.parse::<std::net::Ipv6Addr>().is_ok() {
            6
        } else {
            0
        };
        Ok(vm.int32(code))
    })?;
    vm.set_method(obj, "isIPv4", 1, |vm, _, args| {
        let s = args.first().and_then(|v| v.as_string()).unwrap_or_default();
        Ok(vm.bool(s.parse::<std::net::Ipv4Addr>().is_ok()))
    })?;
    vm.set_method(obj, "isIPv6", 1, |vm, _, args| {
        let s = args.first().and_then(|v| v.as_string()).unwrap_or_default();
        Ok(vm.bool(s.parse::<std::net::Ipv6Addr>().is_ok()))
    })?;

    Ok(obj)
}

fn parse_net_connect_args(vm: &JsVm, args: &[JsValue]) -> Result<(String, u16), JsValue> {
    if args[0].is_object_like() {
        let port = vm.get(args[0], "port")?.as_f64().unwrap_or(0.0) as u16;
        let host = vm
            .get(args[0], "host")
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        Ok((host, port))
    } else {
        let port = args[0].as_f64().unwrap_or(0.0) as u16;
        let host = args
            .get(1)
            .filter(|v| v.is_string())
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        Ok((host, port))
    }
}

fn attach_tcp_socket_io(vm: &JsVm, sock: JsValue, stream: TcpStream) -> Result<u64, JsValue> {
    let peer = stream.peer_addr().ok();
    let local = stream.local_addr().ok();
    attach_duplex_io(vm, sock, stream, peer, local)
}

pub(crate) fn attach_duplex_io<S>(
    vm: &JsVm,
    sock: JsValue,
    stream: S,
    peer: Option<std::net::SocketAddr>,
    local: Option<std::net::SocketAddr>,
) -> Result<u64, JsValue>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static,
{
    if let Some(p) = peer {
        vm.set_str(sock, "remoteAddress", &p.ip().to_string())?;
        vm.set(sock, "remotePort", vm.int32(i32::from(p.port())))?;
    }
    if let Some(l) = local {
        vm.set_str(sock, "localAddress", &l.ip().to_string())?;
        vm.set(sock, "localPort", vm.int32(i32::from(l.port())))?;
    }

    let encoding: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let enc_set = encoding.clone();
    vm.set_method(sock, "setEncoding", 1, move |_vm, this, args| {
        *enc_set.borrow_mut() = args.first().and_then(|v| v.as_string());
        Ok(this)
    })?;
    vm.set_method(sock, "setNoDelay", 0, |_, this, _| Ok(this))?;
    vm.set_method(sock, "setKeepAlive", 0, |_, this, _| Ok(this))?;
    vm.set_method(sock, "setTimeout", 0, |_, this, _| Ok(this))?;

    let (tx, mut rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    let tx_w = tx.clone();
    vm.set_method(sock, "write", 1, move |vm, _, args| {
        if let Some(&chunk) = args.first() {
            let bytes = to_chunk_bytes(vm, chunk, None)?;
            let _ = tx_w.send(Some(bytes));
        }
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    let tx_e = tx.clone();
    vm.set_method(sock, "end", 0, move |vm, this, args| {
        if let Some(&chunk) = args.first().filter(|v| !v.is_nullish() && !v.is_function()) {
            let bytes = to_chunk_bytes(vm, chunk, None)?;
            let _ = tx_e.send(Some(bytes));
        }
        let _ = tx_e.send(None);
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(this)
    })?;

    let tx_d = tx.clone();
    vm.set_method(sock, "destroy", 0, move |vm, this, _| {
        let _ = tx_d.send(None);
        vm.set(this, "destroyed", vm.bool(true))?;
        Ok(this)
    })?;

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let handle_id = host.alloc_handle(true);
    let h_ref = host.clone();
    vm.set_method(sock, "ref", 0, move |_, this, _| {
        h_ref.set_handle_ref(handle_id, true);
        Ok(this)
    })?;
    let h_unref = host.clone();
    vm.set_method(sock, "unref", 0, move |_, this, _| {
        h_unref.set_handle_ref(handle_id, false);
        Ok(this)
    })?;

    let tx_eof = tx;
    let (mut rd, mut wr) = tokio::io::split(stream);
    let vm_c = vm.clone();
    let sock_r = sock.root();
    let host_c = host.clone();
    host.spawn_local(Box::pin(async move {
        let writer_task = tokio::task::spawn_local(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    Some(bytes) => {
                        if wr.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            let _ = wr.shutdown().await;
        });

        let mut buf = [0u8; 8192];
        loop {
            match rd.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    let payload = {
                        let enc_opt = encoding.borrow().clone();
                        match enc_opt {
                            Some(enc) => encode_bytes(&buf[..n], &enc)
                                .map(|s| vm_c.string(&s))
                                .unwrap_or_else(|_| vm_c.undefined()),
                            None => {
                                make_buffer(&vm_c, &buf[..n]).unwrap_or_else(|_| vm_c.undefined())
                            }
                        }
                    };
                    let _ = emit_native_event(&vm_c, sock_r.value(), "data", &[payload]);
                    vm_c.drain_microtasks();
                }
                Err(e) => {
                    let err = vm_c.create_error(ErrorKind::Error, &e.to_string(), None);
                    let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                    break;
                }
            }
        }
        let _ = emit_native_event(&vm_c, sock_r.value(), "end", &[]);
        vm_c.drain_microtasks();
        let _ = tx_eof.send(None);
        let _ = writer_task.await;
        host_c.release_handle(handle_id);
        let _ = emit_native_event(&vm_c, sock_r.value(), "close", &[vm_c.bool(false)]);
        vm_c.drain_microtasks();
    }));

    Ok(handle_id)
}

fn setup_client_socket(vm: &JsVm, sock: JsValue, host_str: &str, port: u16) -> Result<(), JsValue> {
    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
    let h = host.alloc_handle(true);
    let addr = format!("{host_str}:{port}");
    let vm_c = vm.clone();
    let sock_r = sock.root();
    let host_c = host.clone();
    host.spawn_local(Box::pin(async move {
        let res = TcpStream::connect(&addr).await;
        host_c.release_handle(h);
        match res {
            Ok(stream) => {
                let _ = attach_tcp_socket_io(&vm_c, sock_r.value(), stream);
                let _ = emit_native_event(&vm_c, sock_r.value(), "connect", &[]);
                let _ = emit_native_event(&vm_c, sock_r.value(), "ready", &[]);
            }
            Err(e) => {
                let err = vm_c.create_error(
                    ErrorKind::Error,
                    &format!("connect {addr}: {e}"),
                    Some("ECONNREFUSED"),
                );
                let _ = emit_native_event(&vm_c, sock_r.value(), "error", &[err]);
                let _ = emit_native_event(&vm_c, sock_r.value(), "close", &[vm_c.bool(true)]);
            }
        }
        vm_c.drain_microtasks();
    }));
    Ok(())
}

fn io_error_code(err: &std::io::Error) -> &'static str {
    use std::io::ErrorKind as IoKind;
    match err.kind() {
        IoKind::AddrInUse => "EADDRINUSE",
        IoKind::AddrNotAvailable => "EADDRNOTAVAIL",
        IoKind::PermissionDenied => "EACCES",
        IoKind::InvalidInput => "EINVAL",
        IoKind::ConnectionRefused => "ECONNREFUSED",
        IoKind::ConnectionReset => "ECONNRESET",
        IoKind::ConnectionAborted => "ECONNABORTED",
        IoKind::NotConnected => "ENOTCONN",
        IoKind::TimedOut => "ETIMEDOUT",
        _ => "EIO",
    }
}

fn bind_tcp_listener(host_s: &str, port: u16) -> std::io::Result<std::net::TcpListener> {
    if let Ok(ip) = host_s.parse::<std::net::IpAddr>() {
        return std::net::TcpListener::bind(std::net::SocketAddr::from((ip, port)));
    }
    if host_s.contains(':') && !host_s.starts_with('[') {
        return std::net::TcpListener::bind(format!("[{host_s}]:{port}"));
    }
    std::net::TcpListener::bind(format!("{host_s}:{port}"))
}

fn attach_server_address_and_ref_methods(
    vm: &JsVm,
    srv: JsValue,
    bound_addr: &Rc<RefCell<Option<std::net::SocketAddr>>>,
    shutdown_cell: &Rc<RefCell<Option<oneshot::Sender<()>>>>,
    handle_cell: &Rc<RefCell<Option<u64>>>,
) -> Result<(), JsValue> {
    vm.set(srv, "listening", vm.bool(false))?;

    let ba = bound_addr.clone();
    vm.set_method(srv, "address", 0, move |vm, _, _| {
        let Some(sa) = *ba.borrow() else {
            return Ok(vm.null());
        };
        let o = vm.create_object();
        vm.set_str(o, "address", &sa.ip().to_string())?;
        vm.set_str(o, "family", if sa.is_ipv4() { "IPv4" } else { "IPv6" })?;
        vm.set(o, "port", vm.int32(i32::from(sa.port())))?;
        Ok(o)
    })?;

    let sc = shutdown_cell.clone();
    let hc = handle_cell.clone();
    vm.set_method(srv, "close", 0, move |vm, this, args| {
        let _ = vm.set(this, "listening", vm.bool(false));
        if let Some(&cb) = args.first().filter(|v| v.is_function()) {
            let once_fn = vm.get(this, "once")?;
            vm.call(once_fn, this, &[vm.string("close"), cb])?;
        }
        if let Some(tx) = sc.borrow_mut().take() {
            let _ = tx.send(());
        } else if let Some(hid) = hc.borrow_mut().take() {
            if let Some(host) = runtime_host(vm) {
                host.release_handle(hid);
            }
        }
        Ok(this)
    })?;

    let hc_r = handle_cell.clone();
    vm.set_method(srv, "ref", 0, move |vm, this, _| {
        if let (Some(hid), Some(host)) = (*hc_r.borrow(), runtime_host(vm)) {
            host.set_handle_ref(hid, true);
        }
        Ok(this)
    })?;

    let hc_u = handle_cell.clone();
    vm.set_method(srv, "unref", 0, move |vm, this, _| {
        if let (Some(hid), Some(host)) = (*hc_u.borrow(), runtime_host(vm)) {
            host.set_handle_ref(hid, false);
        }
        Ok(this)
    })?;

    Ok(())
}

/// Parses `.listen(...)` arguments, binds a non-blocking Tokio `TcpListener`, and emits `"error"`
/// asynchronously on bind failure instead of throwing synchronously (matching Node.js semantics).
fn start_server_listen(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    bound_addr: &Rc<RefCell<Option<std::net::SocketAddr>>>,
    shutdown_cell: &Rc<RefCell<Option<oneshot::Sender<()>>>>,
    handle_cell: &Rc<RefCell<Option<u64>>>,
) -> Result<
    Option<(
        TcpListener,
        oneshot::Receiver<()>,
        Rc<dyn eno_ext::RuntimeHost>,
        u64,
    )>,
    JsValue,
> {
    let mut port = 0u16;
    let mut host_s = "127.0.0.1".to_string();
    if let Some(&first) = args.first() {
        if first.is_number() {
            port = first.as_f64().unwrap_or(0.0) as u16;
            if let Some(&h) = args.get(1).filter(|v| v.is_string()) {
                host_s = vm.to_utf8(h)?;
            }
        } else if first.is_object_like() && !first.is_function() {
            if let Ok(p) = vm.get(first, "port") {
                if p.is_number() {
                    port = p.as_f64().unwrap_or(0.0) as u16;
                }
            }
            if let Ok(h) = vm.get(first, "host") {
                if let Some(hs) = h.as_string() {
                    host_s = hs;
                }
            }
        }
    }
    if let Some(&cb) = args.last().filter(|v| v.is_function()) {
        let once_fn = vm.get(this, "once")?;
        vm.call(once_fn, this, &[vm.string("listening"), cb])?;
    }

    let host = runtime_host(vm)
        .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;

    let std_listener = match bind_tcp_listener(&host_s, port) {
        Ok(l) => l,
        Err(e) => {
            let code = io_error_code(&e);
            let msg = format!("listen {code} {host_s}:{port}: {e}");
            let vm_c = vm.clone();
            let srv_r = this.root();
            let hid = host.alloc_handle(true);
            let host_c = host.clone();
            host.spawn_local(Box::pin(async move {
                tokio::task::yield_now().await;
                let err = vm_c.create_error(ErrorKind::Error, &msg, Some(code));
                let _ = vm_c.set_str(err, "code", code);
                let _ = vm_c.set_str(err, "syscall", "listen");
                let _ = emit_native_event(&vm_c, srv_r.value(), "error", &[err]);
                host_c.release_handle(hid);
                vm_c.drain_microtasks();
            }));
            return Ok(None);
        }
    };

    std_listener
        .set_nonblocking(true)
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    let local_addr = std_listener
        .local_addr()
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
    *bound_addr.borrow_mut() = Some(local_addr);
    let _ = vm.set(this, "listening", vm.bool(true));
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;

    let (tx, rx) = oneshot::channel();
    *shutdown_cell.borrow_mut() = Some(tx);
    let hid = host.alloc_handle(true);
    *handle_cell.borrow_mut() = Some(hid);
    Ok(Some((listener, rx, host, hid)))
}

fn create_net_server(vm: &JsVm, listener: Option<JsRoot>) -> Result<JsValue, JsValue> {
    let srv = vm.create_object();
    attach_emitter_methods(vm, srv)?;
    if let Some(cb) = listener {
        let on_fn = vm.get(srv, "on")?;
        vm.call(on_fn, srv, &[vm.string("connection"), cb.value()])?;
    }

    let bound_addr_cell: Rc<RefCell<Option<std::net::SocketAddr>>> = Rc::new(RefCell::new(None));
    let shutdown_cell: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
    let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    attach_server_address_and_ref_methods(vm, srv, &bound_addr_cell, &shutdown_cell, &handle_cell)?;

    let ba = bound_addr_cell;
    let sc = shutdown_cell;
    let hc = handle_cell;
    vm.set_method(srv, "listen", 0, move |vm, this, args| {
        let Some((listener, mut rx, host, hid)) =
            start_server_listen(vm, this, args, &ba, &sc, &hc)?
        else {
            return Ok(this);
        };

        let vm_c = vm.clone();
        let srv_r = this.root();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            tokio::task::yield_now().await;
            let _ = emit_native_event(&vm_c, srv_r.value(), "listening", &[]);
            vm_c.drain_microtasks();
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    acc = listener.accept() => {
                        match acc {
                            Ok((stream, _)) => {
                                let sock = vm_c.create_object();
                                let _ = attach_emitter_methods(&vm_c, sock);
                                let _ = attach_tcp_socket_io(&vm_c, sock, stream);
                                let _ = emit_native_event(&vm_c, srv_r.value(), "connection", &[sock]);
                                vm_c.drain_microtasks();
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            drop(listener);
            let _ = vm_c.set(srv_r.value(), "listening", vm_c.bool(false));
            let _ = emit_native_event(&vm_c, srv_r.value(), "close", &[]);
            host_c.release_handle(hid);
            vm_c.drain_microtasks();
        }));
        Ok(this)
    })?;

    Ok(srv)
}

// ============================================================================
// node:dns & node:dns/promises
// ============================================================================

pub fn register_dns(vm: &JsVm, promises_only: bool) -> Result<JsValue, JsValue> {
    if promises_only {
        let dp = vm.create_object();
        vm.set_method(dp, "lookup", 1, |vm, _, args| {
            let hostname = vm.to_utf8(args[0])?;
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
            spawn_promise(vm, &host, async move {
                let mut addrs = tokio::net::lookup_host((hostname.as_str(), 0))
                    .await
                    .map_err(|e| {
                        (
                            Some("ENOTFOUND".to_string()),
                            format!("getaddrinfo {hostname}: {e}"),
                        )
                    })?;
                let first = addrs.next().ok_or_else(|| {
                    (
                        Some("ENOTFOUND".to_string()),
                        format!("No address for {hostname}"),
                    )
                })?;
                let ip = first.ip().to_string();
                let fam = if first.is_ipv4() { 4 } else { 6 };
                Ok(Box::new(move |vm: &JsVm| {
                    let o = vm.create_object();
                    vm.set_str(o, "address", &ip)?;
                    vm.set(o, "family", vm.int32(fam))?;
                    Ok(o)
                }) as _)
            })
        })?;
        vm.set_method(dp, "resolve", 1, |vm, _, args| {
            let hostname = vm.to_utf8(args[0])?;
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
            spawn_promise(vm, &host, async move {
                let addrs = tokio::net::lookup_host((hostname.as_str(), 0))
                    .await
                    .map_err(|e| (Some("ENOTFOUND".to_string()), e.to_string()))?;
                let ips: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
                Ok(Box::new(move |vm: &JsVm| {
                    Ok(
                        vm.create_array(
                            &ips.into_iter().map(|s| vm.string(&s)).collect::<Vec<_>>(),
                        ),
                    )
                }) as _)
            })
        })?;
        return Ok(dp);
    }

    let d = vm.create_object();
    let dp = register_dns(vm, true)?;
    vm.set(d, "promises", dp)?;

    vm.set_method(d, "lookup", 2, |vm, _, args| {
        let hostname = vm.to_utf8(args[0])?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback required", None))?
            .root();
        let host =
            runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        let h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            let res = tokio::net::lookup_host((hostname.as_str(), 0)).await;
            host_c.release_handle(h);
            match res {
                Ok(mut addrs) => {
                    if let Some(first) = addrs.next() {
                        let ip = first.ip().to_string();
                        let fam = if first.is_ipv4() { 4 } else { 6 };
                        let _ = vm_c.call(
                            cb.value(),
                            vm_c.undefined(),
                            &[vm_c.null(), vm_c.string(&ip), vm_c.int32(fam)],
                        );
                    } else {
                        let err =
                            vm_c.create_error(ErrorKind::Error, "Not found", Some("ENOTFOUND"));
                        let _ = vm_c.call(cb.value(), vm_c.undefined(), &[err]);
                    }
                }
                Err(e) => {
                    let err =
                        vm_c.create_error(ErrorKind::Error, &e.to_string(), Some("ENOTFOUND"));
                    let _ = vm_c.call(cb.value(), vm_c.undefined(), &[err]);
                }
            }
            vm_c.drain_microtasks();
        }));
        Ok(vm.undefined())
    })?;

    vm.set_method(d, "resolve", 2, |vm, _, args| {
        let hostname = vm.to_utf8(args[0])?;
        let cb = args
            .last()
            .filter(|v| v.is_function())
            .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Callback required", None))?
            .root();
        let host =
            runtime_host(vm).ok_or_else(|| vm.create_error(ErrorKind::Error, "No host", None))?;
        let h = host.alloc_handle(true);
        let vm_c = vm.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            let res = tokio::net::lookup_host((hostname.as_str(), 0)).await;
            host_c.release_handle(h);
            match res {
                Ok(addrs) => {
                    let vals: Vec<JsValue> =
                        addrs.map(|a| vm_c.string(&a.ip().to_string())).collect();
                    let _ = vm_c.call(
                        cb.value(),
                        vm_c.undefined(),
                        &[vm_c.null(), vm_c.create_array(&vals)],
                    );
                }
                Err(e) => {
                    let err =
                        vm_c.create_error(ErrorKind::Error, &e.to_string(), Some("ENOTFOUND"));
                    let _ = vm_c.call(cb.value(), vm_c.undefined(), &[err]);
                }
            }
            vm_c.drain_microtasks();
        }));
        Ok(vm.undefined())
    })?;

    Ok(d)
}

/// Reuses EventEmitter methods for HTTP objects whose prototype is otherwise
/// just Object.prototype. The methods dispatch through `this`, so a single
/// prototype per VM can serve every server, response, and socket.
fn set_http_emitter_prototype(vm: &JsVm, target: JsValue) -> Result<(), JsValue> {
    const PROTO_KEY: &str = "__enoHttpEmitterPrototype";

    let proto = http_emitter_prototype(vm, PROTO_KEY)?;
    let _ = vm.set_prototype(target, proto)?;
    Ok(())
}

fn http_emitter_prototype(vm: &JsVm, key: &str) -> Result<JsValue, JsValue> {
    let global = vm.global();
    match vm.get(global, key) {
        Ok(proto) if proto.is_object_like() => Ok(proto),
        _ => {
            let emitter_ctor = crate::events::register_events(vm)?;
            let emitter_proto = vm.get(emitter_ctor, "prototype")?;
            let proto = vm.create_object_with_proto(emitter_proto);
            attach_fast_emitter_methods(vm, proto, FastEmitterMode::Plain, None)?;
            vm.define_readonly(global, key, proto, false)?;
            Ok(proto)
        }
    }
}

struct ResponseSlotEntry {
    generation: u32,
    state: Option<Rc<RefCell<HttpResponseState>>>,
}

thread_local! {
    static RESPONSE_SLOTS: RefCell<Vec<ResponseSlotEntry>> = RefCell::new(Vec::with_capacity(64));
    static RESPONSE_FREE_SLOTS: RefCell<Vec<u32>> = RefCell::new(Vec::with_capacity(64));
}

fn alloc_response_slot(state: Rc<RefCell<HttpResponseState>>) -> u64 {
    let idx = RESPONSE_FREE_SLOTS.with(|free| free.borrow_mut().pop());
    RESPONSE_SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        match idx {
            Some(i) => {
                let entry = &mut slots[i as usize];
                entry.generation = entry.generation.wrapping_add(1).max(1);
                entry.state = Some(state);
                ((entry.generation as u64) << 24) | (i as u64)
            }
            None => {
                let i = slots.len() as u32;
                slots.push(ResponseSlotEntry {
                    generation: 1,
                    state: Some(state),
                });
                (1u64 << 24) | (i as u64)
            }
        }
    })
}

fn release_response_slot(token: u64) {
    let idx = (token & 0xFF_FFFF) as usize;
    let generation = (token >> 24) as u32;
    RESPONSE_SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        if let Some(entry) = slots.get_mut(idx) {
            if entry.generation == generation && entry.state.is_some() {
                entry.state = None;
                RESPONSE_FREE_SLOTS.with(|free| free.borrow_mut().push(idx as u32));
            }
        }
    });
}

fn lookup_response_state(vm: &JsVm, res: JsValue) -> Option<Rc<RefCell<HttpResponseState>>> {
    let token = vm.get(res, "__enoResId").ok()?.as_f64()? as u64;
    let idx = (token & 0xFF_FFFF) as usize;
    let generation = (token >> 24) as u32;
    RESPONSE_SLOTS.with(|slots| {
        let slots = slots.borrow();
        let entry = slots.get(idx)?;
        if entry.generation == generation {
            entry.state.clone()
        } else {
            None
        }
    })
}

fn require_response_state(
    vm: &JsVm,
    res: JsValue,
) -> Result<Rc<RefCell<HttpResponseState>>, JsValue> {
    lookup_response_state(vm, res).ok_or_else(|| {
        vm.create_error(
            ErrorKind::TypeError,
            "Invalid ServerResponse receiver",
            None,
        )
    })
}

struct ResponseSlotGuard(u64);

impl Drop for ResponseSlotGuard {
    fn drop(&mut self) {
        release_response_slot(self.0);
    }
}

fn mark_response_has_listeners(vm: &JsVm, res: JsValue) {
    if let Some(state) = lookup_response_state(vm, res) {
        state.borrow_mut().has_listeners = true;
    }
}

fn http_incoming_prototype(vm: &JsVm) -> Result<JsValue, JsValue> {
    const PROTO_KEY: &str = "__enoHttpIncomingPrototype";
    let global = vm.global();
    match vm.get(global, PROTO_KEY) {
        Ok(proto) if proto.is_object_like() => Ok(proto),
        _ => {
            let (_, readable_ctor, _, _) = ensure_stream_ctors(vm)?;
            let readable_proto = vm.get(readable_ctor, "prototype")?;
            let proto = vm.create_object_with_proto(readable_proto);
            vm.set_str(proto, "httpVersion", "1.1")?;
            vm.set(proto, "httpVersionMajor", vm.int32(1))?;
            vm.set(proto, "httpVersionMinor", vm.int32(1))?;
            vm.set(proto, "statusCode", vm.int32(200))?;
            vm.set_str(proto, "statusMessage", "OK")?;
            vm.set(proto, "complete", vm.bool(false))?;
            vm.set(proto, "aborted", vm.bool(false))?;
            vm.set(proto, "readable", vm.bool(true))?;
            vm.set(proto, "readableEnded", vm.bool(false))?;
            vm.set(proto, "destroyed", vm.bool(false))?;
            vm.set(proto, "__enoReadableEnded", vm.bool(false))?;
            vm.set(proto, "__enoReadableEndEmitted", vm.bool(false))?;
            vm.set(proto, "__enoReadableDeferredPush", vm.bool(true))?;
            attach_fast_emitter_methods(vm, proto, FastEmitterMode::ReadableStream, None)?;
            let raw_headers_getter =
                vm.create_shared_function("rawHeaders", 0, |vm, this, _| {
                    let mut raw = Vec::new();
                    if let Ok(hdrs) = vm.get(this, "headers") {
                        if hdrs.is_object_like() {
                            for key in vm.keys(hdrs)? {
                                let val = vm.get(hdrs, &key)?;
                                raw.push(vm.string(&key));
                                raw.push(val);
                            }
                        }
                    }
                    let arr = vm.create_array(&raw);
                    let _ = vm.define_prop_val(
                        this,
                        vm.string("rawHeaders"),
                        PropDescSpec {
                            value: Some(arr),
                            getter: None,
                            setter: None,
                            writable: true,
                            enumerable: true,
                            configurable: true,
                        },
                    );
                    Ok(arr)
                })?;
            vm.define_prop_val(
                proto,
                vm.string("rawHeaders"),
                PropDescSpec {
                    value: None,
                    getter: Some(raw_headers_getter),
                    setter: None,
                    writable: false,
                    enumerable: true,
                    configurable: true,
                },
            )?;
            vm.define_readonly(global, PROTO_KEY, proto, false)?;
            Ok(proto)
        }
    }
}

fn http_response_prototype(vm: &JsVm) -> Result<JsValue, JsValue> {
    const PROTO_KEY: &str = "__enoHttpResponsePrototype";
    let global = vm.global();
    match vm.get(global, PROTO_KEY) {
        Ok(proto) if proto.is_object_like() => Ok(proto),
        _ => {
            let emitter_proto = http_emitter_prototype(vm, "__enoHttpEmitterPrototype")?;
            let proto = vm.create_object_with_proto(emitter_proto);
            attach_fast_emitter_methods(
                vm,
                proto,
                FastEmitterMode::Plain,
                Some(mark_response_has_listeners),
            )?;
            vm.set(proto, "statusCode", vm.int32(200))?;
            vm.set_str(proto, "statusMessage", "OK")?;
            vm.set(proto, "headersSent", vm.bool(false))?;
            vm.set(proto, "writable", vm.bool(true))?;
            vm.set(proto, "writableEnded", vm.bool(false))?;
            vm.set(proto, "writableFinished", vm.bool(false))?;
            vm.set(proto, "destroyed", vm.bool(false))?;
            for name in ["setTimeout", "cork", "uncork"] {
                vm.set_shared_method(proto, name, 0, |_, this, _| Ok(this))?;
            }
            vm.set_shared_method(proto, "flushHeaders", 0, |vm, this, _| {
                if let Some(state) = lookup_response_state(vm, this) {
                    state.borrow_mut().headers_sent = true;
                }
                let _ = vm.set(this, "headersSent", vm.bool(true));
                Ok(vm.undefined())
            })?;
            vm.set_shared_method(proto, "setHeader", 2, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let k = vm
                    .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
                    .to_ascii_lowercase();
                let value = args.get(1).copied().unwrap_or_else(JsValue::undefined);
                let mut guard = state.borrow_mut();
                if value.is_array() {
                    guard.headers.retain(|(ek, _)| !ek.eq_ignore_ascii_case(&k));
                    let len = vm.array_len(value).unwrap_or(0);
                    for i in 0..len {
                        let v = vm.to_utf8(vm.get_index(value, i as u32)?)?;
                        guard.headers.push((k.clone(), v));
                    }
                } else {
                    let v = vm.to_utf8(value)?;
                    guard.set_header(k, v);
                }
                Ok(this)
            })?;
            vm.set_shared_method(proto, "getHeader", 1, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let k = vm
                    .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
                    .to_ascii_lowercase();
                let guard = state.borrow();
                let vals: Vec<&str> = guard
                    .headers
                    .iter()
                    .filter(|(ek, _)| ek == &k)
                    .map(|(_, v)| v.as_str())
                    .collect();
                match vals.len() {
                    0 => Ok(vm.undefined()),
                    1 => Ok(vm.string(vals[0])),
                    _ => {
                        let js_arr: Vec<JsValue> = vals.into_iter().map(|v| vm.string(v)).collect();
                        Ok(vm.create_array(&js_arr))
                    }
                }
            })?;
            vm.set_shared_method(proto, "hasHeader", 1, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let k = vm
                    .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
                    .to_ascii_lowercase();
                Ok(vm.bool(state.borrow().headers.iter().any(|(ek, _)| ek == &k)))
            })?;
            vm.set_shared_method(proto, "appendHeader", 2, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let k = vm
                    .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
                    .to_ascii_lowercase();
                let value = args.get(1).copied().unwrap_or_else(JsValue::undefined);
                let mut guard = state.borrow_mut();
                if value.is_array() {
                    let len = vm.array_len(value).unwrap_or(0);
                    for i in 0..len {
                        let v = vm.to_utf8(vm.get_index(value, i as u32)?)?;
                        guard.headers.push((k.clone(), v));
                    }
                } else {
                    let v = vm.to_utf8(value)?;
                    guard.headers.push((k, v));
                }
                Ok(this)
            })?;
            vm.set_shared_method(proto, "getHeaderNames", 0, |vm, this, _| {
                let state = require_response_state(vm, this)?;
                let guard = state.borrow();
                let mut seen = Vec::<String>::new();
                for (k, _) in &guard.headers {
                    if !seen.contains(k) {
                        seen.push(k.clone());
                    }
                }
                let arr: Vec<JsValue> = seen.into_iter().map(|k| vm.string(&k)).collect();
                Ok(vm.create_array(&arr))
            })?;
            vm.set_shared_method(proto, "removeHeader", 1, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let k = vm
                    .to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?
                    .to_ascii_lowercase();
                state.borrow_mut().headers.retain(|(ek, _)| ek != &k);
                Ok(vm.undefined())
            })?;
            vm.set_shared_method(proto, "getHeaders", 0, |vm, this, _| {
                let state = require_response_state(vm, this)?;
                let out = vm.create_object();
                let guard = state.borrow();
                let mut seen = Vec::<String>::new();
                for (k, _) in &guard.headers {
                    if !seen.contains(k) {
                        seen.push(k.clone());
                    }
                }
                for k in seen {
                    let vals: Vec<&str> = guard
                        .headers
                        .iter()
                        .filter(|(ek, _)| ek == &k)
                        .map(|(_, v)| v.as_str())
                        .collect();
                    if vals.len() == 1 {
                        vm.set_str(out, &k, vals[0])?;
                    } else {
                        let arr: Vec<JsValue> = vals.into_iter().map(|v| vm.string(v)).collect();
                        vm.set(out, &k, vm.create_array(&arr))?;
                    }
                }
                Ok(out)
            })?;
            vm.set_shared_method(proto, "destroy", 0, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                let _ = vm.set(this, "destroyed", vm.bool(true));
                let _ = vm.set(this, "writable", vm.bool(false));
                let should_emit = {
                    let mut guard = state.borrow_mut();
                    guard.tx.take();
                    guard.has_listeners
                };
                if should_emit {
                    if let Some(&err) = args.first().filter(|v| !v.is_nullish()) {
                        let _ = emit_fast_native_event(vm, this, "error", &[err]);
                    }
                    let _ = emit_fast_native_event(vm, this, "close", &[]);
                } else if let Some(&err) = args.first().filter(|v| !v.is_nullish()) {
                    let _ = emit_fast_native_event(vm, this, "error", &[err]);
                }
                Ok(this)
            })?;
            vm.set_shared_method(proto, "writeHead", 1, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                write_server_response_head(vm, this, args, &state)
            })?;
            vm.set_shared_method(proto, "write", 1, |vm, this, args| {
                let state = require_response_state(vm, this)?;
                if let Some(&chunk) = args.first().filter(|v| !v.is_nullish()) {
                    let bytes = to_chunk_bytes(vm, chunk, None)?;
                    let mut guard = state.borrow_mut();
                    if guard.body.is_empty() {
                        guard.body = bytes;
                    } else {
                        guard.body.extend_from_slice(&bytes);
                    }
                }
                Ok(vm.bool(true))
            })?;
            vm.set_shared_method(proto, "end", 0, |vm, this, args| {
                if let Some(state) = lookup_response_state(vm, this) {
                    return end_server_response(vm, this, args, &state);
                }
                if vm
                    .get(this, "writableEnded")
                    .ok()
                    .is_some_and(|v| v.to_bool())
                {
                    if let Some(cb) = args.last().filter(|v| v.is_function()) {
                        let _ = vm.call(*cb, vm.undefined(), &[]);
                    }
                    return Ok(this);
                }
                vm.throw_type_error("Invalid ServerResponse receiver")
            })?;
            vm.define_readonly(global, PROTO_KEY, proto, false)?;
            Ok(proto)
        }
    }
}

fn set_http_socket_prototype(vm: &JsVm, target: JsValue) -> Result<(), JsValue> {
    const PROTO_KEY: &str = "__enoHttpSocketPrototype";
    let global = vm.global();
    let proto = match vm.get(global, PROTO_KEY) {
        Ok(proto) if proto.is_object_like() => proto,
        _ => {
            let proto = vm.create_object();
            let emitter_proto = http_emitter_prototype(vm, "__enoHttpEmitterPrototype")?;
            let _ = vm.set_prototype(proto, emitter_proto)?;
            vm.set_shared_method(proto, "address", 0, |vm, this, _| {
                let address = vm
                    .get(this, "localAddress")
                    .ok()
                    .and_then(|value| value.as_string())
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                let family = vm
                    .get(this, "localFamily")
                    .ok()
                    .and_then(|value| value.as_string())
                    .unwrap_or_else(|| "IPv4".to_string());
                let port = vm.get(this, "localPort").unwrap_or_else(|_| vm.int32(0));
                let out = vm.create_object();
                vm.set_str(out, "address", &address)?;
                vm.set_str(out, "family", &family)?;
                vm.set(out, "port", port)?;
                Ok(out)
            })?;
            for name in [
                "destroySoon",
                "end",
                "pause",
                "resume",
                "setTimeout",
                "setNoDelay",
                "setKeepAlive",
                "ref",
                "unref",
            ] {
                vm.set_shared_method(proto, name, 0, |_, this, _| Ok(this))?;
            }
            vm.set_shared_method(proto, "destroy", 0, |vm, this, _| {
                if !vm.get(this, "destroyed").ok().is_some_and(|v| v.to_bool()) {
                    let _ = vm.set(this, "destroyed", vm.bool(true));
                    let _ = vm.set(this, "readable", vm.bool(false));
                    let _ = vm.set(this, "writable", vm.bool(false));
                    let _ = emit_native_event(vm, this, "close", &[]);
                }
                Ok(this)
            })?;
            vm.define_readonly(global, PROTO_KEY, proto, false)?;
            proto
        }
    };
    let _ = vm.set_prototype(target, proto)?;
    Ok(())
}

// ============================================================================
// node:http, node:https & global fetch / Headers / Request / Response
// ============================================================================

pub fn register_http(vm: &JsVm, is_https: bool) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let default_scheme = if is_https { "https" } else { "http" };

    let methods = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
    vm.set(
        obj,
        "METHODS",
        vm.create_array(
            &methods
                .into_iter()
                .map(|s| vm.string(s))
                .collect::<Vec<_>>(),
        ),
    )?;
    let status_codes = vm.create_object();
    for code in [
        200u16, 201, 204, 301, 302, 400, 401, 403, 404, 500, 502, 503,
    ] {
        vm.set_str(status_codes, &code.to_string(), default_reason(code))?;
    }
    vm.set(obj, "STATUS_CODES", status_codes)?;
    vm.set(obj, "maxHeaderSize", vm.int32(16384))?;

    let incoming_ctor = vm.create_constructor("IncomingMessage", 1, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        Ok(this)
    })?;
    let server_response_ctor = vm.create_constructor("ServerResponse", 1, |vm, this, _| {
        attach_emitter_methods(vm, this)?;
        Ok(this)
    })?;
    // Frameworks such as Express extend `http.ServerResponse.prototype` and rely on
    // the actual objects emitted by the server sharing that same prototype.
    let incoming_proto = http_incoming_prototype(vm)?;
    vm.set(incoming_ctor, "prototype", incoming_proto)?;
    vm.set(incoming_proto, "constructor", incoming_ctor)?;
    let response_proto = http_response_prototype(vm)?;
    vm.set(server_response_ctor, "prototype", response_proto)?;
    vm.set(response_proto, "constructor", server_response_ctor)?;

    let server_ctor = vm.create_constructor("Server", 1, |vm, _, args| {
        let req_listener = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        create_http_server(vm, req_listener)
    })?;
    let default_port = if is_https { 443 } else { 80 };
    let default_protocol = format!("{default_scheme}:");
    let agent_proto = vm.create_object();
    attach_emitter_methods(vm, agent_proto)?;
    vm.set_method(agent_proto, "destroy", 0, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(agent_proto, "keepSocketAlive", 1, |vm, _, _args| {
        Ok(vm.bool(true))
    })?;
    vm.set_method(agent_proto, "reuseSocket", 2, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(
        agent_proto,
        "removeSocket",
        2,
        |vm, _, _| Ok(vm.undefined()),
    )?;
    vm.set_method(agent_proto, "addRequest", 2, |vm, _, _| Ok(vm.undefined()))?;
    vm.set_method(agent_proto, "getName", 1, move |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let host = if opts.is_object_like() {
            vm.get(opts, "host")
                .ok()
                .and_then(|v| v.as_string())
                .or_else(|| vm.get(opts, "hostname").ok().and_then(|v| v.as_string()))
                .unwrap_or_else(|| "localhost".to_string())
        } else {
            "localhost".to_string()
        };
        let port = if opts.is_object_like() {
            vm.get(opts, "port")
                .ok()
                .and_then(|v| v.as_f64())
                .map(|p| p as i64)
                .unwrap_or(default_port)
        } else {
            default_port
        };
        Ok(vm.string(&format!("{host}:{port}:")))
    })?;
    vm.set_method(agent_proto, "createConnection", 1, |vm, _, _args| {
        Ok(vm.undefined())
    })?;

    let agent_protocol = default_protocol.clone();
    let agent_ctor = vm.create_constructor("Agent", 1, move |vm, this, args| {
        if let Some(&opts) = args.first().filter(|v| v.is_object_like()) {
            vm.set(this, "options", opts)?;
            let max_s = vm
                .get(opts, "maxSockets")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(f64::INFINITY);
            let max_fs = vm
                .get(opts, "maxFreeSockets")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(256.0);
            vm.set(this, "maxSockets", vm.number(max_s))?;
            vm.set(this, "maxFreeSockets", vm.number(max_fs))?;
        } else {
            vm.set(this, "options", vm.create_object())?;
            vm.set(this, "maxSockets", vm.number(f64::INFINITY))?;
            vm.set(this, "maxFreeSockets", vm.number(256.0))?;
        }
        vm.set(this, "maxTotalSockets", vm.number(f64::INFINITY))?;
        vm.set(this, "sockets", vm.create_object())?;
        vm.set(this, "freeSockets", vm.create_object())?;
        vm.set(this, "requests", vm.create_object())?;
        vm.set(this, "defaultPort", vm.int32(default_port as i32))?;
        vm.set_str(this, "protocol", &agent_protocol)?;
        Ok(this)
    })?;
    vm.set(agent_ctor, "prototype", agent_proto)?;
    vm.set(agent_proto, "constructor", agent_ctor)?;
    let global_agent = vm.construct(agent_ctor, &[])?;

    vm.set(obj, "IncomingMessage", incoming_ctor)?;
    vm.set(obj, "ServerResponse", server_response_ctor)?;
    vm.set(obj, "Server", server_ctor)?;
    vm.set(obj, "Agent", agent_ctor)?;
    vm.set(obj, "globalAgent", global_agent)?;

    vm.set_method(obj, "createServer", 0, |vm, _, args| {
        let req_listener = args
            .last()
            .filter(|v| v.is_function())
            .copied()
            .map(|v| v.root());
        create_http_server(vm, req_listener)
    })?;

    let req_fn = vm.create_function("request", 1, move |vm, _, args| {
        build_client_request(vm, args, default_scheme, false)
    })?;
    vm.set(obj, "request", req_fn)?;
    vm.set_method(obj, "get", 1, move |vm, _, args| {
        build_client_request(vm, args, default_scheme, true)
    })?;

    vm.set_method(obj, "validateHeaderName", 1, |vm, _, args| {
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let valid = !name.is_empty()
            && name.bytes().all(|b| {
                matches!(
                    b,
                    b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' |
                    b'^' | b'_' | b'`' | b'|' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
                )
            });
        if !valid {
            return vm.throw_code_error(
                "ERR_INVALID_HTTP_TOKEN",
                &format!("Header name must be a valid HTTP token [\"{name}\"]"),
            );
        }
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "validateHeaderValue", 2, |vm, _, args| {
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        if val.is_undefined() {
            return vm.throw_code_error(
                "ERR_HTTP_INVALID_HEADER_VALUE",
                &format!("Invalid value \"undefined\" for header \"{name}\""),
            );
        }
        let s = vm.to_utf8(val)?;
        if s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return vm.throw_code_error(
                "ERR_INVALID_CHAR",
                &format!("Invalid character in header content [\"{name}\"]"),
            );
        }
        Ok(vm.undefined())
    })?;

    Ok(obj)
}

fn create_http_server(vm: &JsVm, req_listener: Option<JsRoot>) -> Result<JsValue, JsValue> {
    let srv = vm.create_object();
    set_http_emitter_prototype(vm, srv)?;
    if let Some(cb) = req_listener {
        let on_fn = vm.get(srv, "on")?;
        vm.call(on_fn, srv, &[vm.string("request"), cb.value()])?;
    }

    let bound_addr: Rc<RefCell<Option<std::net::SocketAddr>>> = Rc::new(RefCell::new(None));
    let shut_tx: Rc<RefCell<Option<oneshot::Sender<()>>>> = Rc::new(RefCell::new(None));
    let handle_cell: Rc<RefCell<Option<u64>>> = Rc::new(RefCell::new(None));
    attach_server_address_and_ref_methods(vm, srv, &bound_addr, &shut_tx, &handle_cell)?;
    vm.set_method(srv, "setTimeout", 2, |vm, this, args| {
        let timeout = args.first().and_then(|value| value.as_f64()).unwrap_or(0.0);
        if timeout != 0.0 {
            return vm.throw_error("Non-zero HTTP server timeouts are not implemented");
        }
        vm.set(this, "timeout", vm.int32(0))?;
        Ok(this)
    })?;

    let ba2 = bound_addr;
    let stx = shut_tx;
    let hc = handle_cell;
    vm.set_method(srv, "listen", 0, move |vm, this, args| {
        let Some((listener, mut rx, host, hid)) =
            start_server_listen(vm, this, args, &ba2, &stx, &hc)?
        else {
            return Ok(this);
        };

        let vm_c = vm.clone();
        let srv_r = this.root();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            tokio::task::yield_now().await;
            let _ = emit_native_event(&vm_c, srv_r.value(), "listening", &[]);
            vm_c.drain_microtasks();
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    acc = listener.accept() => {
                        match acc {
                            Ok((mut stream, peer_addr)) => {
                                let _ = stream.set_nodelay(true);
                                let local_addr = stream.local_addr().ok();
                                let vm_h = vm_c.clone();
                                let srv_h = srv_r.clone();
                                host_c.spawn_local(Box::pin(async move {
                                    let mut read_buf = Vec::with_capacity(4096);
                                    let mut response_buf = Vec::with_capacity(4096);
                                    let connection_socket =
                                        match build_http_socket(&vm_h, Some(peer_addr), local_addr) {
                                            Ok(sock) => sock.root(),
                                            Err(_) => return,
                                        };
                                    let incoming_proto = match http_incoming_prototype(&vm_h) {
                                        Ok(proto) => proto.root(),
                                        Err(_) => return,
                                    };
                                    let response_proto = match http_response_prototype(&vm_h) {
                                        Ok(proto) => proto.root(),
                                        Err(_) => return,
                                    };
                                    while let Ok(Some(wire_req)) =
                                        read_http_request_buffered(&mut stream, &mut read_buf).await
                                    {
                                        let keep_alive = wants_keep_alive(&wire_req);
                                        let (resp_tx, resp_rx) = oneshot::channel::<()>();
                                        if let (Ok(req_obj), Ok((res_obj, res_token, response_state))) = (
                                            build_incoming_message_with_addrs(
                                                &vm_h,
                                                &wire_req.method,
                                                &wire_req.path,
                                                200,
                                                &wire_req.headers,
                                                &wire_req.body,
                                                Some(peer_addr),
                                                local_addr,
                                                Some(connection_socket.value()),
                                                Some(incoming_proto.value()),
                                            ),
                                            build_server_response(
                                                &vm_h,
                                                resp_tx,
                                                Some(response_proto.value()),
                                            ),
                                        ) {
                                            let _res_slot_guard = ResponseSlotGuard(res_token);
                                            let req_r = req_obj.root();
                                            let _ = vm_h.set_direct(res_obj, "req", req_r.value());
                                            let _ = vm_h.set_direct(res_obj, "socket", connection_socket.value());
                                            let _ = emit_fast_native_event(&vm_h, srv_h.value(), "request", &[req_r.value(), res_obj]);
                                            vm_h.drain_microtasks();
                                            let _ = deliver_incoming_body_and_eof(
                                                &vm_h,
                                                req_r.value(),
                                                &wire_req.body,
                                            );
                                            vm_h.drain_microtasks();
                                            let immediate_response = {
                                                let mut state = response_state.borrow_mut();
                                                state.dispatching = false;
                                                let response = state.response.take();
                                                if response.is_some() {
                                                    state.tx.take();
                                                }
                                                response
                                            };
                                            let wire_response = match immediate_response {
                                                Some(response) => Some(response),
                                                None => match resp_rx.await {
                                                    Ok(()) => {
                                                        response_state.borrow_mut().response.take()
                                                    }
                                                    Err(_) => None,
                                                },
                                            };
                                            if let Some(wire_resp) = wire_response {
                                                let resp_closes = wire_resp.headers.iter().any(|(k, v)| {
                                                    k.eq_ignore_ascii_case("connection")
                                                        && v.eq_ignore_ascii_case("close")
                                                });
                                                let ka = keep_alive && !resp_closes;
                                                if write_http_response_with_keepalive_buffered(
                                                    &mut stream,
                                                    &wire_resp,
                                                    ka,
                                                    &mut response_buf,
                                                )
                                                    .await
                                                    .is_err()
                                                    || !ka
                                                {
                                                    break;
                                                }
                                            } else {
                                                break;
                                            }
                                        } else {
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
            drop(listener);
            let _ = vm_c.set(srv_r.value(), "listening", vm_c.bool(false));
            let _ = emit_native_event(&vm_c, srv_r.value(), "close", &[]);
            host_c.release_handle(hid);
            vm_c.drain_microtasks();
        }));
        Ok(this)
    })?;

    Ok(srv)
}

/// Builds a Node-compatible `net.Socket`-like facade for `IncomingMessage` and `ServerResponse`.
fn build_http_socket(
    vm: &JsVm,
    peer: Option<std::net::SocketAddr>,
    local: Option<std::net::SocketAddr>,
) -> Result<JsValue, JsValue> {
    let sock = vm.create_object();
    set_http_socket_prototype(vm, sock)?;
    vm.set(sock, "encrypted", vm.bool(false))?;
    vm.set(sock, "destroyed", vm.bool(false))?;
    vm.set(sock, "readable", vm.bool(true))?;
    vm.set(sock, "writable", vm.bool(true))?;

    let (remote_ip, remote_family, remote_port) = match peer {
        Some(p) => (
            p.ip().to_string(),
            if p.is_ipv6() { "IPv6" } else { "IPv4" },
            i32::from(p.port()),
        ),
        None => ("127.0.0.1".to_string(), "IPv4", 0),
    };
    let (local_ip, local_family, local_port) = match local {
        Some(l) => (
            l.ip().to_string(),
            if l.is_ipv6() { "IPv6" } else { "IPv4" },
            i32::from(l.port()),
        ),
        None => ("127.0.0.1".to_string(), "IPv4", 0),
    };

    vm.set_str(sock, "remoteAddress", &remote_ip)?;
    vm.set_str(sock, "remoteFamily", remote_family)?;
    vm.set(sock, "remotePort", vm.int32(remote_port))?;
    vm.set_str(sock, "localAddress", &local_ip)?;
    vm.set_str(sock, "localFamily", local_family)?;
    vm.set(sock, "localPort", vm.int32(local_port))?;

    Ok(sock)
}

fn build_incoming_message(
    vm: &JsVm,
    method: &str,
    path: &str,
    status_code: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<JsValue, JsValue> {
    build_incoming_message_with_addrs(
        vm,
        method,
        path,
        status_code,
        headers,
        body,
        None,
        None,
        None,
        None,
    )
}

fn deliver_incoming_body_and_eof(vm: &JsVm, req: JsValue, body: &[u8]) -> Result<(), JsValue> {
    if !body.is_empty() {
        if let Ok(buf) = make_buffer(vm, body) {
            if !emit_fast_native_event(vm, req, "data", &[buf])? {
                let queue = match vm
                    .get(req, "__enoReadableQueue")
                    .ok()
                    .filter(|queue| queue.is_array())
                {
                    Some(queue) => queue,
                    None => {
                        let queue = vm.create_array(&[]);
                        vm.set_direct(req, "__enoReadableQueue", queue)?;
                        queue
                    }
                };
                let len = vm.array_len(queue).unwrap_or(0);
                vm.set_index(queue, len as u32, buf)?;
            }
        }
    }
    vm.set_direct(req, "__enoReadableEnded", vm.bool(true))?;
    let queue_empty = !vm.has_own(req, "__enoReadableQueue").unwrap_or(false)
        || vm
            .get(req, "__enoReadableQueue")
            .ok()
            .filter(|queue| queue.is_array())
            .map_or(true, |queue| vm.array_len(queue).unwrap_or(0) == 0);
    let end_emitted = vm.has_own(req, "__enoReadableEndEmitted").unwrap_or(false)
        && vm
            .get(req, "__enoReadableEndEmitted")
            .ok()
            .is_some_and(|value| value.to_bool());
    if queue_empty && !end_emitted && has_any_fast_listener(vm, req, &["data", "end"]) {
        vm.set_direct(req, "__enoReadableEndEmitted", vm.bool(true))?;
        let _ = vm.set_direct(req, "readableEnded", vm.bool(true));
        let _ = vm.set_direct(req, "complete", vm.bool(true));
        emit_fast_native_event(vm, req, "end", &[])?;
    }
    Ok(())
}

fn build_incoming_message_with_addrs(
    vm: &JsVm,
    method: &str,
    path: &str,
    status_code: u16,
    headers: &[(String, String)],
    _body: &[u8],
    peer: Option<std::net::SocketAddr>,
    local: Option<std::net::SocketAddr>,
    shared_socket: Option<JsValue>,
    cached_proto: Option<JsValue>,
) -> Result<JsValue, JsValue> {
    let incoming_proto = match cached_proto {
        Some(proto) => proto,
        None => http_incoming_prototype(vm)?,
    };
    let req = vm.create_object_with_proto(incoming_proto);
    vm.set_direct_str(req, "method", method)?;
    vm.set_direct_str(req, "url", path)?;
    if status_code != 200 {
        vm.set_direct(req, "statusCode", vm.int32(i32::from(status_code)))?;
        vm.set_direct_str(req, "statusMessage", default_reason(status_code))?;
    }
    let hdr_obj = vm.create_object();
    for (k, v) in headers {
        // Both HTTP wire parsers normalize header names before building this
        // message. Avoid allocating and lowercasing each name a second time.
        vm.set_direct_str(hdr_obj, k, v)?;
    }
    vm.set_direct(req, "headers", hdr_obj)?;
    let sock = match shared_socket {
        Some(sock) => sock,
        None => build_http_socket(vm, peer, local)?,
    };
    vm.set_direct(req, "socket", sock)?;
    vm.set_direct(req, "connection", sock)?;
    Ok(req)
}

struct HttpResponseState {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    sent: bool,
    headers_sent: bool,
    has_listeners: bool,
    dispatching: bool,
    response: Option<WireHttpResponse>,
    tx: Option<oneshot::Sender<()>>,
}

impl HttpResponseState {
    fn set_header(&mut self, key: String, val: String) {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(&key));
        self.headers.push((key, val));
    }
}

fn write_server_response_head(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    state: &Rc<RefCell<HttpResponseState>>,
) -> Result<JsValue, JsValue> {
    let code = args.first().and_then(|v| v.as_f64()).unwrap_or(200.0) as u16;
    if code != 200 || vm.has_own(this, "statusCode").unwrap_or(false) {
        vm.set(this, "statusCode", vm.int32(i32::from(code)))?;
    }
    let prev_msg = if vm.has_own(this, "statusMessage").unwrap_or(false) {
        vm.get(this, "statusMessage")
            .ok()
            .and_then(|v| v.as_string())
    } else {
        None
    };
    let mut guard = state.borrow_mut();
    guard.status = code;
    guard.reason = prev_msg
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_reason(code).to_string());
    let hdr_arg = if args.get(1).is_some_and(|v| v.is_string()) {
        guard.reason = vm.to_utf8(args[1])?;
        args.get(2).copied()
    } else {
        args.get(1).copied()
    };
    if !guard.headers_sent {
        guard.headers_sent = true;
        let _ = vm.set_direct(this, "headersSent", vm.bool(true));
    }
    if let Some(headers) = hdr_arg.filter(|v| v.is_object_like()) {
        let fresh_headers = guard.headers.is_empty();
        vm.for_each_own_prop(headers, |key, value| {
            let lower = key.to_ascii_lowercase();
            if value.is_array() {
                if !fresh_headers {
                    guard.headers.retain(|(existing, _)| existing != &lower);
                }
                let len = vm.array_len(value).unwrap_or(0);
                for i in 0..len {
                    let item = vm.to_utf8(vm.get_index(value, i as u32)?)?;
                    guard.headers.push((lower.clone(), item));
                }
            } else if !value.is_undefined() {
                let val_str = vm.to_utf8(value)?;
                if fresh_headers {
                    guard.headers.push((lower, val_str));
                } else {
                    guard.set_header(lower, val_str);
                }
            }
            Ok(())
        })?;
    }
    Ok(this)
}

fn end_server_response(
    vm: &JsVm,
    this: JsValue,
    args: &[JsValue],
    state: &Rc<RefCell<HttpResponseState>>,
) -> Result<JsValue, JsValue> {
    if let Some(&chunk) = args.first().filter(|v| !v.is_nullish() && !v.is_function()) {
        let bytes = to_chunk_bytes(vm, chunk, None)?;
        let mut guard = state.borrow_mut();
        if guard.body.is_empty() {
            guard.body = bytes;
        } else {
            guard.body.extend_from_slice(&bytes);
        }
    }
    if vm.has_own(this, "statusCode").unwrap_or(false) {
        if let Ok(sc) = vm.get(this, "statusCode") {
            if let Some(n) = sc.as_f64() {
                state.borrow_mut().status = n as u16;
            }
        }
    }
    let (notify, should_emit) = {
        let mut guard = state.borrow_mut();
        let should_emit = guard.has_listeners;
        if !guard.sent {
            guard.sent = true;
            if !guard.headers_sent {
                guard.headers_sent = true;
                let _ = vm.set_direct(this, "headersSent", vm.bool(true));
            }
            let _ = vm.set_direct(this, "writableEnded", vm.bool(true));
            let _ = vm.set_direct(this, "writableFinished", vm.bool(true));
            let _ = vm.set_direct(this, "writable", vm.bool(false));
            let tx = if guard.tx.is_some() {
                let headers = if should_emit {
                    guard.headers.clone()
                } else {
                    std::mem::take(&mut guard.headers)
                };
                guard.response = Some(WireHttpResponse {
                    status: guard.status,
                    reason: std::mem::take(&mut guard.reason),
                    headers,
                    body: std::mem::take(&mut guard.body),
                });
                if !guard.dispatching {
                    guard.tx.take()
                } else {
                    None
                }
            } else {
                None
            };
            (tx, should_emit)
        } else {
            (None, should_emit)
        }
    };
    if let Some(tx) = notify {
        let _ = tx.send(());
    }
    if should_emit {
        let _ = emit_fast_native_event(vm, this, "finish", &[]);
        let _ = emit_fast_native_event(vm, this, "close", &[]);
    }
    if let Some(cb) = args.last().filter(|v| v.is_function()) {
        let _ = vm.call(*cb, vm.undefined(), &[]);
    }
    Ok(this)
}

fn build_server_response(
    vm: &JsVm,
    tx: oneshot::Sender<()>,
    cached_proto: Option<JsValue>,
) -> Result<(JsValue, u64, Rc<RefCell<HttpResponseState>>), JsValue> {
    let state = Rc::new(RefCell::new(HttpResponseState {
        status: 200,
        reason: "OK".to_string(),
        headers: Vec::new(),
        body: Vec::new(),
        sent: false,
        headers_sent: false,
        has_listeners: false,
        dispatching: true,
        response: None,
        tx: Some(tx),
    }));
    let token = alloc_response_slot(state.clone());
    let res_proto = match cached_proto {
        Some(proto) => proto,
        None => http_response_prototype(vm)?,
    };
    let res = vm.create_object_with_proto(res_proto);
    vm.define_readonly(res, "__enoResId", vm.number(token as f64), false)?;

    Ok((res, token, state))
}

fn build_client_request(
    vm: &JsVm,
    args: &[JsValue],
    default_scheme: &str,
    auto_end: bool,
) -> Result<JsValue, JsValue> {
    let mut url_str = String::new();
    let mut method = "GET".to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut cb: Option<JsRoot> = None;

    for (idx, &a) in args.iter().enumerate() {
        if a.is_function() {
            cb = Some(a.root());
        } else if idx == 0 && a.is_string() {
            url_str = vm.to_utf8(a)?;
        } else if a.is_object_like() {
            if let Ok(href) = vm.get(a, "href") {
                if let Some(s) = href.as_string() {
                    url_str = s;
                }
            }
            if url_str.is_empty() {
                let proto = vm
                    .get(a, "protocol")
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| format!("{default_scheme}:"));
                let host = vm
                    .get(a, "hostname")
                    .ok()
                    .and_then(|v| v.as_string())
                    .or_else(|| vm.get(a, "host").ok().and_then(|v| v.as_string()))
                    .unwrap_or_else(|| "127.0.0.1".to_string());
                let port_str = vm
                    .get(a, "port")
                    .ok()
                    .and_then(|v| {
                        if v.is_number() {
                            Some(format!(":{}", v.as_f64().unwrap() as u16))
                        } else {
                            v.as_string()
                                .filter(|s| !s.is_empty())
                                .map(|s| format!(":{s}"))
                        }
                    })
                    .unwrap_or_default();
                let path = vm
                    .get(a, "path")
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_else(|| "/".to_string());
                let scheme = proto.trim_end_matches(':');
                url_str = format!("{scheme}://{host}{port_str}{path}");
            }
            if let Ok(m) = vm.get(a, "method") {
                if let Some(ms) = m.as_string() {
                    method = ms.to_ascii_uppercase();
                }
            }
            if let Ok(h) = vm.get(a, "headers") {
                if h.is_object_like() {
                    for k in vm.keys(h)? {
                        let v = vm.to_utf8(vm.get(h, &k)?)?;
                        headers.push((k, v));
                    }
                }
            }
        }
    }

    let req = vm.create_object();
    attach_emitter_methods(vm, req)?;
    if let Some(c) = cb {
        let once_fn = vm.get(req, "once")?;
        vm.call(once_fn, req, &[vm.string("response"), c.value()])?;
    }

    let body_buf: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let b_write = body_buf.clone();
    vm.set_method(req, "write", 1, move |vm, _, w_args| {
        if let Some(&chunk) = w_args.first().filter(|v| !v.is_nullish()) {
            let bytes = to_chunk_bytes(vm, chunk, None)?;
            b_write.borrow_mut().extend_from_slice(&bytes);
        }
        Ok(vm.bool(true))
    })?;

    let sent = Rc::new(RefCell::new(false));
    let b_end = body_buf;
    let url_c = url_str.clone();
    let meth_c = method.clone();
    let hdr_c = headers.clone();
    let end_fn = vm.create_function("end", 0, move |vm, this, e_args| {
        if *sent.borrow() {
            return Ok(this);
        }
        *sent.borrow_mut() = true;
        if let Some(&chunk) = e_args
            .first()
            .filter(|v| !v.is_nullish() && !v.is_function())
        {
            let bytes = to_chunk_bytes(vm, chunk, None)?;
            b_end.borrow_mut().extend_from_slice(&bytes);
        }
        if let Some(c) = e_args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*c, vm.undefined(), &[]);
        }
        let body = std::mem::take(&mut *b_end.borrow_mut());
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let hid = host.alloc_handle(true);
        let vm_c = vm.clone();
        let req_r = this.root();
        let u = url_c.clone();
        let m = meth_c.clone();
        let h = hdr_c.clone();
        let host_c = host.clone();
        host.spawn_local(Box::pin(async move {
            let res = send_http_request(&u, &m, &h, &body).await;
            host_c.release_handle(hid);
            match res {
                Ok(resp) => {
                    if let Ok(in_msg) = build_incoming_message(
                        &vm_c,
                        &m,
                        &u,
                        resp.status,
                        &resp.headers,
                        &resp.body,
                    ) {
                        let msg_r = in_msg.root();
                        let _ =
                            emit_native_event(&vm_c, req_r.value(), "response", &[msg_r.value()]);
                        vm_c.drain_microtasks();
                        let _ =
                            vm_c.set(msg_r.value(), "__enoReadableDeferredPush", vm_c.bool(false));
                        if !resp.body.is_empty() {
                            if let Ok(buf) = make_buffer(&vm_c, &resp.body) {
                                let _ = emit_native_event(&vm_c, msg_r.value(), "data", &[buf]);
                            }
                        }
                        let _ = vm_c.set(msg_r.value(), "complete", vm_c.bool(true));
                        let _ = emit_native_event(&vm_c, msg_r.value(), "end", &[]);
                    }
                }
                Err(e) => {
                    let err = vm_c.create_error(ErrorKind::Error, &e, None);
                    let _ = emit_native_event(&vm_c, req_r.value(), "error", &[err]);
                }
            }
            vm_c.drain_microtasks();
        }));
        Ok(this)
    })?;
    vm.set(req, "end", end_fn)?;

    if auto_end {
        vm.call(end_fn, req, &[])?;
    }

    Ok(req)
}

pub fn install_fetch_globals(vm: &JsVm) -> Result<(), JsValue> {
    let web_globals_script = r#"
(function(global) {
  function toUint8(val) {
    if (val == null) return new Uint8Array(0);
    if (val instanceof Uint8Array) return new Uint8Array(val.buffer, val.byteOffset, val.byteLength);
    if (val instanceof ArrayBuffer) return new Uint8Array(val);
    if (ArrayBuffer.isView(val)) return new Uint8Array(val.buffer, val.byteOffset, val.byteLength);
    return Buffer.from(String(val), "utf8");
  }

  function concatUint8(chunks) {
    let total = 0;
    for (const c of chunks) total += c.byteLength;
    const out = new Uint8Array(total);
    let off = 0;
    for (const c of chunks) {
      out.set(c, off);
      off += c.byteLength;
    }
    return out;
  }

  async function readAllBytes(stream) {
    if (!stream) return new Uint8Array(0);
    const reader = stream.getReader();
    const chunks = [];
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value != null) chunks.push(toUint8(value));
      }
    } finally {
      reader.releaseLock?.();
    }
    return concatUint8(chunks);
  }

  function makeBytesStream(bytes) {
    let sent = false;
    return new ReadableStream({
      pull(controller) {
        if (!sent && bytes.byteLength > 0) {
          sent = true;
          controller.enqueue(bytes);
        }
        controller.close();
      }
    });
  }

  class ReadableStream {
    constructor(source = {}) {
      this._source = source || {};
      this._queue = [];
      this._closed = false;
      this._errored = false;
      this._error = undefined;
      this._pulling = false;
      this._pullAgain = false;
      this._started = false;
      this._reader = null;
      this._pending = [];
      this._closedPromise = new Promise((resolve, reject) => {
        this._resolveClosed = resolve;
        this._rejectClosed = reject;
      });
      this._closedPromise.catch(() => {});

      const self = this;
      this._controller = {
        get desiredSize() {
          if (self._errored) return null;
          if (self._closed) return 0;
          return Math.max(0, 1 - self._queue.length);
        },
        enqueue(chunk) {
          if (self._closed || self._errored) return;
          if (self._pending.length > 0) {
            const p = self._pending.shift();
            p.resolve({ value: chunk, done: false });
          } else {
            self._queue.push(chunk);
          }
        },
        close() {
          if (self._closed || self._errored) return;
          self._closed = true;
          while (self._pending.length > 0) {
            const p = self._pending.shift();
            p.resolve({ value: undefined, done: true });
          }
          if (self._queue.length === 0) {
            self._resolveClosed();
          }
        },
        error(err) {
          if (self._closed || self._errored) return;
          self._errored = true;
          self._error = err;
          self._queue.length = 0;
          while (self._pending.length > 0) {
            const p = self._pending.shift();
            p.reject(err);
          }
          self._rejectClosed(err);
        }
      };

      const startRes = this._source.start?.(this._controller);
      Promise.resolve(startRes).then(() => {
        this._started = true;
        this._callPullIfNeeded();
      }, (err) => {
        this._controller.error(err);
      });
    }

    _callPullIfNeeded() {
      if (!this._started || this._closed || this._errored) return;
      if (this._queue.length > 0) return;
      if (typeof this._source.pull !== "function") return;
      if (this._pulling) {
        this._pullAgain = true;
        return;
      }
      this._pulling = true;
      Promise.resolve().then(() => this._source.pull(this._controller)).then(() => {
        this._pulling = false;
        if (this._pullAgain) {
          this._pullAgain = false;
          this._callPullIfNeeded();
        }
      }, (err) => {
        this._pulling = false;
        this._controller.error(err);
      });
    }

    get locked() {
      return this._reader !== null;
    }

    getReader() {
      if (this.locked) {
        throw new TypeError("ReadableStream is locked");
      }
      const stream = this;
      const reader = {
        get closed() {
          return stream._closedPromise;
        },
        read() {
          if (stream._reader !== reader) {
            return Promise.reject(new TypeError("Reader is released"));
          }
          if (stream._errored) {
            return Promise.reject(stream._error);
          }
          if (stream._queue.length > 0) {
            const value = stream._queue.shift();
            if (stream._closed && stream._queue.length === 0) {
              stream._resolveClosed();
            } else {
              stream._callPullIfNeeded();
            }
            return Promise.resolve({ value, done: false });
          }
          if (stream._closed) {
            stream._resolveClosed();
            return Promise.resolve({ value: undefined, done: true });
          }
          const p = new Promise((resolve, reject) => {
            stream._pending.push({ resolve, reject });
          });
          stream._callPullIfNeeded();
          return p;
        },
        releaseLock() {
          if (stream._reader === reader) {
            while (stream._pending.length > 0) {
              stream._pending.shift().reject(new TypeError("Reader lock released"));
            }
            stream._reader = null;
          }
        },
        cancel(reason) {
          return stream.cancel(reason);
        }
      };
      this._reader = reader;
      return reader;
    }

    async cancel(reason) {
      if (this._closed || this._errored) return;
      this._closed = true;
      this._queue.length = 0;
      while (this._pending.length > 0) {
        this._pending.shift().resolve({ value: undefined, done: true });
      }
      this._resolveClosed();
      await this._source.cancel?.(reason);
    }

    tee() {
      const chunks = [];
      let doneReading = false;
      const reader = this.getReader();
      const s1 = new ReadableStream({
        async pull(c) {
          if (doneReading) { c.close(); return; }
          const r = await reader.read();
          if (r.done) { doneReading = true; c.close(); }
          else { chunks.push(r.value); c.enqueue(r.value); }
        }
      });
      const s2 = new ReadableStream({
        async pull(c) {
          if (chunks.length > 0) { c.enqueue(chunks.shift()); return; }
          if (doneReading) { c.close(); return; }
          const r = await reader.read();
          if (r.done) { doneReading = true; c.close(); }
          else { c.enqueue(r.value); }
        }
      });
      return [s1, s2];
    }

    async pipeTo(dest) {
      const reader = this.getReader();
      const writer = dest.getWriter();
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) {
            await writer.close();
            break;
          }
          await writer.write(value);
        }
      } catch (e) {
        await writer.abort(e);
        throw e;
      } finally {
        reader.releaseLock();
        writer.releaseLock();
      }
    }

    pipeThrough({ writable, readable }) {
      this.pipeTo(writable).catch(() => {});
      return readable;
    }

    async *[Symbol.asyncIterator]() {
      const reader = this.getReader();
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          yield value;
        }
      } finally {
        reader.releaseLock();
      }
    }

    static from(asyncIterable) {
      const iter = asyncIterable[Symbol.asyncIterator]
        ? asyncIterable[Symbol.asyncIterator]()
        : asyncIterable[Symbol.iterator]();
      return new ReadableStream({
        async pull(controller) {
          const next = await iter.next();
          if (next.done) controller.close();
          else controller.enqueue(next.value);
        }
      });
    }
  }

  class WritableStream {
    constructor(sink = {}) {
      this._sink = sink || {};
      this._writer = null;
      this._closed = false;
      this._errored = false;
      this._controller = { error: (e) => { this._errored = true; this._error = e; } };
      this._ready = Promise.resolve(this._sink.start?.(this._controller));
    }
    get locked() { return this._writer !== null; }
    getWriter() {
      if (this.locked) throw new TypeError("WritableStream is locked");
      const ws = this;
      const writer = {
        write(chunk) { return ws._ready.then(() => ws._sink.write?.(chunk, ws._controller)); },
        close() { ws._closed = true; return ws._ready.then(() => ws._sink.close?.()); },
        abort(reason) { ws._closed = true; return ws._sink.abort?.(reason); },
        releaseLock() { if (ws._writer === writer) ws._writer = null; }
      };
      this._writer = writer;
      return writer;
    }
    abort(reason) { return this._sink.abort?.(reason) ?? Promise.resolve(); }
    close() { return this.getWriter().close(); }
  }

  class TransformStream {
    constructor(transformer = {}) {
      let controller;
      this.readable = new ReadableStream({
        start(c) { controller = c; }
      });
      this.writable = new WritableStream({
        start() { return transformer.start?.(controller); },
        write(chunk) {
          if (transformer.transform) return transformer.transform(chunk, controller);
          controller.enqueue(chunk);
        },
        close() {
          return Promise.resolve(transformer.flush?.(controller)).then(() => controller.close());
        },
        abort(r) { controller.error(r); }
      });
    }
  }

  function normalizeBlobMime(type) {
    if (type == null || type === "") return "";
    const s = String(type);
    for (let i = 0; i < s.length; i++) {
      const code = s.charCodeAt(i);
      if (code < 0x20 || code > 0x7e) return "";
    }
    return s.toLowerCase();
  }

  function applyNativeEndings(s) {
    if (typeof process !== "undefined" && process.platform === "win32") {
      return s.replace(/\r\n|\r|\n/g, "\r\n");
    }
    return s.replace(/\r\n|\r/g, "\n");
  }

  function encodeBlobPart(part, endings) {
    if (part instanceof Blob) return part._bytes;
    if (part instanceof ArrayBuffer) return new Uint8Array(part);
    if (ArrayBuffer.isView(part)) return new Uint8Array(part.buffer, part.byteOffset, part.byteLength);
    let s = String(part);
    if (endings === "native") s = applyNativeEndings(s);
    return Buffer.from(s, "utf8");
  }

  class Blob {
    constructor(parts = [], options = {}) {
      if (parts != null && typeof parts[Symbol.iterator] !== "function") {
        throw new TypeError("Blob parts must be iterable");
      }
      const endings = options?.endings ?? "transparent";
      if (endings !== "transparent" && endings !== "native") {
        throw new TypeError(`Invalid Blob endings: ${endings}`);
      }
      const chunks = [];
      if (parts != null) {
        for (const p of parts) {
          chunks.push(encodeBlobPart(p, endings));
        }
      }
      this._bytes = concatUint8(chunks);
      this.type = normalizeBlobMime(options?.type);
    }
    get size() { return this._bytes.byteLength; }
    arrayBuffer() {
      const copy = new Uint8Array(this._bytes);
      return Promise.resolve(copy.buffer);
    }
    bytes() { return Promise.resolve(new Uint8Array(this._bytes)); }
    text() { return Promise.resolve(Buffer.from(this._bytes).toString("utf8")); }
    slice(start = 0, end = this.size, contentType = "") {
      const len = this._bytes.byteLength;
      let relStart = start == null ? 0 : Math.trunc(Number(start)) || 0;
      relStart = relStart < 0 ? Math.max(len + relStart, 0) : Math.min(relStart, len);
      let relEnd = end === undefined ? len : (Math.trunc(Number(end)) || 0);
      relEnd = relEnd < 0 ? Math.max(len + relEnd, 0) : Math.min(relEnd, len);
      const span = Math.max(relEnd - relStart, 0);
      return new Blob([this._bytes.subarray(relStart, relStart + span)], { type: contentType });
    }
    stream() { return makeBytesStream(new Uint8Array(this._bytes)); }
    get [Symbol.toStringTag]() { return "Blob"; }
  }

  class File extends Blob {
    constructor(parts, name, options = {}) {
      if (arguments.length < 2) {
        throw new TypeError("Failed to construct 'File': 2 arguments required");
      }
      super(parts, options);
      this.name = String(name);
      this.lastModified = options?.lastModified !== undefined ? Number(options.lastModified) : Date.now();
      this.webkitRelativePath = "";
    }
    get [Symbol.toStringTag]() { return "File"; }
  }

  class FileList {
    constructor(files = []) {
      const arr = Array.from(files);
      for (let i = 0; i < arr.length; i++) this[i] = arr[i];
      Object.defineProperty(this, "length", { value: arr.length, enumerable: false });
    }
    item(index) {
      const n = Number(index);
      return Number.isInteger(n) && n >= 0 && n < this.length ? this[n] : null;
    }
    *[Symbol.iterator]() {
      for (let i = 0; i < this.length; i++) yield this[i];
    }
    get [Symbol.toStringTag]() { return "FileList"; }
  }

  class ProgressEvent extends global.Event {
    constructor(type, init = {}) {
      super(type, init);
      this.lengthComputable = Boolean(init?.lengthComputable);
      this.loaded = Number(init?.loaded ?? 0);
      this.total = Number(init?.total ?? 0);
    }
    get [Symbol.toStringTag]() { return "ProgressEvent"; }
  }

  class FileReader extends global.EventTarget {
    constructor() {
      super();
      this.readyState = 0;
      this.result = null;
      this.error = null;
      this.onloadstart = null;
      this.onprogress = null;
      this.onload = null;
      this.onabort = null;
      this.onerror = null;
      this.onloadend = null;
      this._opSeq = 0;
      this._aborted = false;
    }
    _fire(type, loaded = 0, total = 0, computable = false) {
      const ev = new ProgressEvent(type, { lengthComputable: computable, loaded, total });
      try { Object.defineProperty(ev, "target", { value: this, configurable: true }); } catch {}
      try { Object.defineProperty(ev, "currentTarget", { value: this, configurable: true }); } catch {}
      const h = this["on" + type];
      if (typeof h === "function") h.call(this, ev);
      this.dispatchEvent(ev);
    }
    abort() {
      if (this.readyState !== 1) return;
      this._aborted = true;
      this._opSeq++;
      this.readyState = 2;
      this.result = null;
      this._fire("abort", 0, 0, false);
      this._fire("loadend", 0, 0, false);
    }
    _startRead(blob, convert) {
      if (this.readyState === 1) {
        throw new DOMException("The object is in an invalid state.", "InvalidStateError");
      }
      if (!(blob instanceof Blob)) {
        throw new TypeError("Argument must be a Blob");
      }
      const seq = ++this._opSeq;
      this._aborted = false;
      this.error = null;
      this.result = null;
      this.readyState = 1;
      const total = blob.size;
      const bytes = new Uint8Array(blob._bytes);
      const mime = blob.type || "application/octet-stream";
      queueMicrotask(() => {
        if (this._aborted || this._opSeq !== seq) return;
        this._fire("loadstart", 0, total, total > 0);
        if (this._aborted || this._opSeq !== seq) return;
        this._fire("progress", total, total, total > 0);
        if (this._aborted || this._opSeq !== seq) return;
        try {
          this.result = convert(bytes, mime);
          this.readyState = 2;
          this._fire("load", total, total, total > 0);
        } catch (err) {
          this.error = err instanceof Error ? err : new DOMException(String(err), "NotReadableError");
          this.result = null;
          this.readyState = 2;
          this._fire("error", 0, total, false);
        }
        if (!this._aborted && this._opSeq === seq) {
          this._fire("loadend", total, total, total > 0);
        }
      });
    }
    readAsArrayBuffer(blob) {
      this._startRead(blob, (b) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
    }
    readAsBytes(blob) {
      this._startRead(blob, (b) => new Uint8Array(b));
    }
    readAsText(blob, encoding = "utf-8") {
      this._startRead(blob, (b) => new TextDecoder(encoding || "utf-8").decode(b));
    }
    readAsDataURL(blob) {
      this._startRead(blob, (b, mime) => `data:${mime};base64,${Buffer.from(b).toString("base64")}`);
    }
    readAsBinaryString(blob) {
      this._startRead(blob, (b) => {
        let out = "";
        for (let i = 0; i < b.length; i++) out += String.fromCharCode(b[i]);
        return out;
      });
    }
    get [Symbol.toStringTag]() { return "FileReader"; }
  }
  FileReader.EMPTY = FileReader.prototype.EMPTY = 0;
  FileReader.LOADING = FileReader.prototype.LOADING = 1;
  FileReader.DONE = FileReader.prototype.DONE = 2;

  class FileReaderSync {
    readAsArrayBuffer(blob) {
      if (!(blob instanceof Blob)) throw new TypeError("Argument must be a Blob");
      const b = blob._bytes;
      return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
    }
    readAsText(blob, encoding = "utf-8") {
      if (!(blob instanceof Blob)) throw new TypeError("Argument must be a Blob");
      return new TextDecoder(encoding || "utf-8").decode(blob._bytes);
    }
    readAsDataURL(blob) {
      if (!(blob instanceof Blob)) throw new TypeError("Argument must be a Blob");
      const mime = blob.type || "application/octet-stream";
      return `data:${mime};base64,${Buffer.from(blob._bytes).toString("base64")}`;
    }
    readAsBinaryString(blob) {
      if (!(blob instanceof Blob)) throw new TypeError("Argument must be a Blob");
      let out = "";
      const b = blob._bytes;
      for (let i = 0; i < b.length; i++) out += String.fromCharCode(b[i]);
      return out;
    }
    get [Symbol.toStringTag]() { return "FileReaderSync"; }
  }

  class Headers {
    constructor(init) {
      this._list = [];
      if (!init) return;
      if (init instanceof Headers) {
        for (const [k, v] of init._list) this.append(k, v);
      } else if (Array.isArray(init)) {
        for (const pair of init) {
          if (!Array.isArray(pair) || pair.length !== 2) {
            throw new TypeError("Headers tuple must have 2 elements");
          }
          this.append(pair[0], pair[1]);
        }
      } else if (typeof init[Symbol.iterator] === "function") {
        for (const pair of init) {
          this.append(pair[0], pair[1]);
        }
      } else if (typeof init.forEach === "function" && init.entries) {
        init.forEach((v, k) => this.append(k, v));
      } else if (typeof init === "object") {
        for (const k of Object.keys(init)) {
          this.append(k, init[k]);
        }
      }
    }
    _norm(k) { return String(k).toLowerCase(); }
    append(name, value) {
      this._list.push([this._norm(name), String(value)]);
    }
    set(name, value) {
      const k = this._norm(name);
      const v = String(value);
      let replaced = false;
      const out = [];
      for (const pair of this._list) {
        if (pair[0] === k) {
          if (!replaced) {
            out.push([k, v]);
            replaced = true;
          }
        } else {
          out.push(pair);
        }
      }
      if (!replaced) out.push([k, v]);
      this._list = out;
    }
    has(name) {
      const k = this._norm(name);
      return this._list.some(([ek]) => ek === k);
    }
    get(name) {
      const k = this._norm(name);
      const vals = [];
      for (const [ek, ev] of this._list) {
        if (ek === k) vals.push(ev);
      }
      return vals.length === 0 ? null : vals.join(", ");
    }
    delete(name) {
      const k = this._norm(name);
      this._list = this._list.filter(([ek]) => ek !== k);
    }
    getSetCookie() {
      const out = [];
      for (const [k, v] of this._list) {
        if (k === "set-cookie") out.push(v);
      }
      return out;
    }
    _combinedPairs() {
      const out = [];
      const idx = new Map();
      for (const [k, v] of this._list) {
        if (k === "set-cookie") {
          out.push([k, v]);
        } else if (idx.has(k)) {
          const i = idx.get(k);
          out[i] = [k, out[i][1] + ", " + v];
        } else {
          idx.set(k, out.length);
          out.push([k, v]);
        }
      }
      return out;
    }
    *entries() {
      for (const pair of this._combinedPairs()) yield pair;
    }
    *keys() {
      for (const [k] of this._combinedPairs()) yield k;
    }
    *values() {
      for (const [, v] of this._combinedPairs()) yield v;
    }
    [Symbol.iterator]() { return this.entries(); }
    forEach(cb, thisArg) {
      for (const [k, v] of this._combinedPairs()) cb.call(thisArg, v, k, this);
    }
  }

  class FormData {
    constructor() {
      this._entries = [];
    }
    _normalizeVal(value, filename) {
      if (value instanceof Blob) {
        if (filename !== undefined) {
          return new File([value], String(filename), { type: value.type });
        }
        if (!(value instanceof File)) {
          return new File([value], "blob", { type: value.type });
        }
        return value;
      }
      return String(value);
    }
    append(name, value, filename) {
      this._entries.push([String(name), this._normalizeVal(value, filename)]);
    }
    delete(name) {
      const k = String(name);
      this._entries = this._entries.filter(([ek]) => ek !== k);
    }
    get(name) {
      const k = String(name);
      for (const [ek, ev] of this._entries) {
        if (ek === k) return ev;
      }
      return null;
    }
    getAll(name) {
      const k = String(name);
      const out = [];
      for (const [ek, ev] of this._entries) {
        if (ek === k) out.push(ev);
      }
      return out;
    }
    has(name) {
      const k = String(name);
      return this._entries.some(([ek]) => ek === k);
    }
    set(name, value, filename) {
      const k = String(name);
      const v = this._normalizeVal(value, filename);
      let replaced = false;
      const out = [];
      for (const pair of this._entries) {
        if (pair[0] === k) {
          if (!replaced) {
            out.push([k, v]);
            replaced = true;
          }
        } else {
          out.push(pair);
        }
      }
      if (!replaced) out.push([k, v]);
      this._entries = out;
    }
    *entries() { for (const pair of this._entries) yield [pair[0], pair[1]]; }
    *keys() { for (const [k] of this._entries) yield k; }
    *values() { for (const [, v] of this._entries) yield v; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(cb, thisArg) {
      for (const [k, v] of this._entries) cb.call(thisArg, v, k, this);
    }
  }
  global.FormData = FormData;

  const STATUS_TEXTS = {
    200: "OK", 201: "Created", 204: "No Content",
    301: "Moved Permanently", 302: "Found", 304: "Not Modified", 307: "Temporary Redirect", 308: "Permanent Redirect",
    400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found",
    500: "Internal Server Error", 502: "Bad Gateway", 503: "Service Unavailable"
  };

  function setupBody(target, body, headers) {
    target.bodyUsed = false;
    if (body == null) {
      target._rawBody = new Uint8Array(0);
      target.body = null;
    } else if (body instanceof FormData) {
      const boundary = "----enoform" + Math.random().toString(16).slice(2);
      const parts = [];
      for (const [k, v] of body.entries()) {
        if (v instanceof Blob) {
          const fname = v.name || "blob";
          const ctype = v.type || "application/octet-stream";
          parts.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${k}"; filename="${fname}"\r\nContent-Type: ${ctype}\r\n\r\n`, "utf8"));
          parts.push(v._bytes);
          parts.push(Buffer.from("\r\n", "utf8"));
        } else {
          parts.push(Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="${k}"\r\n\r\n${v}\r\n`, "utf8"));
        }
      }
      parts.push(Buffer.from(`--${boundary}--\r\n`, "utf8"));
      target._rawBody = concatUint8(parts);
      target.body = makeBytesStream(target._rawBody);
      if (headers && !headers.has("content-type")) {
        headers.set("content-type", `multipart/form-data; boundary=${boundary}`);
      }
    } else if (body && body.__enoFile === true && typeof body.stream === "function") {
      target._rawBody = null;
      target.body = body.stream();
      if (body.type && headers && !headers.has("content-type")) {
        headers.set("content-type", body.type);
      }
    } else if (typeof body?.getReader === "function") {
      target._rawBody = null;
      target.body = body;
    } else if (body instanceof Blob) {
      target._rawBody = body._bytes;
      target.body = makeBytesStream(body._bytes);
      if (body.type && headers && !headers.has("content-type")) {
        headers.set("content-type", body.type);
      }
    } else if (typeof body === "string") {
      const b = Buffer.from(body, "utf8");
      target._rawBody = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
      target.body = makeBytesStream(target._rawBody);
      if (headers && !headers.has("content-type")) {
        headers.set("content-type", "text/plain;charset=UTF-8");
      }
    } else if (body instanceof Uint8Array || body instanceof ArrayBuffer || ArrayBuffer.isView(body)) {
      target._rawBody = toUint8(body);
      target.body = makeBytesStream(target._rawBody);
    } else {
      const b = Buffer.from(String(body), "utf8");
      target._rawBody = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
      target.body = makeBytesStream(target._rawBody);
    }
  }

  async function consumeBytes(target) {
    if (target.bodyUsed) throw new TypeError("Body already used");
    target.bodyUsed = true;
    if (target._rawBody != null && !target.body) return new Uint8Array(target._rawBody);
    if (target._rawBody != null && target.body && !target.body.locked) {
      return new Uint8Array(target._rawBody);
    }
    return readAllBytes(target.body);
  }

  function parseBodyFormData(bytes, contentType) {
    const fd = new FormData();
    const ct = String(contentType || "");
    const lower = ct.toLowerCase();
    if (lower.includes("application/x-www-form-urlencoded")) {
      const params = new URLSearchParams(Buffer.from(bytes).toString("utf8"));
      for (const [k, v] of params.entries()) fd.append(k, v);
      return fd;
    }
    const m = /boundary=(?:"([^"]+)"|([^;\s]+))/i.exec(ct);
    if (!m) {
      throw new TypeError("Body cannot be parsed as FormData without multipart boundary or urlencoded type");
    }
    const boundary = m[1] ?? m[2];
    const sep = Buffer.from("--" + boundary, "utf8");
    const rawBuf = Buffer.from(bytes);
    let pos = rawBuf.indexOf(sep);
    if (pos === -1) return fd;
    while (pos !== -1) {
      pos += sep.length;
      if (rawBuf[pos] === 0x2d && rawBuf[pos + 1] === 0x2d) break;
      if (rawBuf[pos] === 0x0d && rawBuf[pos + 1] === 0x0a) pos += 2;
      else if (rawBuf[pos] === 0x0a) pos += 1;
      const nextSep = rawBuf.indexOf(sep, pos);
      if (nextSep === -1) break;
      let endPos = nextSep;
      if (endPos >= 2 && rawBuf[endPos - 2] === 0x0d && rawBuf[endPos - 1] === 0x0a) endPos -= 2;
      else if (endPos >= 1 && rawBuf[endPos - 1] === 0x0a) endPos -= 1;
      let hdrEnd = rawBuf.indexOf("\r\n\r\n", pos);
      let hdrSepLen = 4;
      if (hdrEnd === -1 || hdrEnd >= endPos) {
        hdrEnd = rawBuf.indexOf("\n\n", pos);
        hdrSepLen = 2;
      }
      if (hdrEnd !== -1 && hdrEnd < endPos) {
        const hdrText = rawBuf.subarray(pos, hdrEnd).toString("utf8");
        const bodySlice = rawBuf.subarray(hdrEnd + hdrSepLen, endPos);
        let name = null;
        let filename = null;
        let partType = "";
        for (const line of hdrText.split(/\r?\n/)) {
          const colon = line.indexOf(":");
          if (colon === -1) continue;
          const hk = line.slice(0, colon).trim().toLowerCase();
          const hv = line.slice(colon + 1).trim();
          if (hk === "content-disposition") {
            const nm = /;\s*name="([^"]*)"/i.exec(hv);
            if (nm) name = nm[1];
            const fnm = /;\s*filename="([^"]*)"/i.exec(hv);
            if (fnm) filename = fnm[1];
          } else if (hk === "content-type") {
            partType = hv;
          }
        }
        if (name !== null) {
          if (filename !== null) {
            fd.append(name, new File([bodySlice], filename, { type: partType || "application/octet-stream" }));
          } else {
            fd.append(name, Buffer.from(bodySlice).toString("utf8"));
          }
        }
      }
      pos = nextSep;
    }
    return fd;
  }

  class Response {
    constructor(body = null, init = {}) {
      this.status = init?.status ?? 200;
      this.statusText = init?.statusText ?? (STATUS_TEXTS[this.status] ?? "");
      this.ok = this.status >= 200 && this.status < 300;
      this.headers = new Headers(init?.headers);
      this.redirected = false;
      this.type = "default";
      this.url = "";
      setupBody(this, body, this.headers);
    }
    async arrayBuffer() {
      const b = await consumeBytes(this);
      return new Uint8Array(b).buffer;
    }
    async bytes() {
      return consumeBytes(this);
    }
    async text() {
      const b = await consumeBytes(this);
      return Buffer.from(b).toString("utf8");
    }
    async json() {
      return JSON.parse(await this.text());
    }
    async blob() {
      const b = await consumeBytes(this);
      return new Blob([b], { type: this.headers.get("content-type") ?? "" });
    }
    async formData() {
      const b = await consumeBytes(this);
      return parseBodyFormData(b, this.headers.get("content-type") ?? "");
    }
    clone() {
      if (this.bodyUsed) throw new TypeError("Cannot clone used Response");
      let clonedBody = null;
      if (this._rawBody != null && this.body && !this.body.locked) {
        clonedBody = new Uint8Array(this._rawBody);
      } else if (this.body) {
        const [b1, b2] = this.body.tee();
        this.body = b1;
        clonedBody = b2;
      }
      const r = new Response(clonedBody, {
        status: this.status,
        statusText: this.statusText,
        headers: this.headers,
      });
      r.url = this.url;
      r.redirected = this.redirected;
      return r;
    }
    static json(data, init = {}) {
      const headers = new Headers(init?.headers);
      if (!headers.has("content-type")) headers.set("content-type", "application/json");
      return new Response(JSON.stringify(data), { ...init, headers });
    }
    static redirect(url, status = 302) {
      return new Response(null, { status, headers: { location: String(url) } });
    }
  }

  class Request {
    constructor(input, init = {}) {
      const fromReq = input && typeof input === "object" && !(input instanceof URL) && typeof input.url === "string";
      this.url = fromReq ? input.url : String(input);
      this.method = String(init?.method ?? (fromReq ? input.method : "GET")).toUpperCase();
      this.headers = new Headers(init?.headers ?? (fromReq ? input.headers : undefined));
      this.signal = init?.signal ?? (fromReq ? input.signal : undefined) ?? new AbortController().signal;
      this.cache = init?.cache ?? "default";
      this.credentials = init?.credentials ?? "same-origin";
      this.destination = "";
      this.integrity = init?.integrity ?? "";
      this.mode = init?.mode ?? "cors";
      this.redirect = init?.redirect ?? "follow";
      this.referrer = "about:client";
      this.referrerPolicy = "";
      this.keepalive = Boolean(init?.keepalive);

      const hasInitBody = init && "body" in init && init.body !== undefined;
      if (hasInitBody) {
        setupBody(this, init.body, this.headers);
      } else if (fromReq && input.body) {
        const c = input.clone();
        setupBody(this, c._rawBody != null && c.body && !c.body.locked ? c._rawBody : c.body, null);
      } else {
        setupBody(this, null, null);
      }
    }
    async arrayBuffer() {
      const b = await consumeBytes(this);
      return new Uint8Array(b).buffer;
    }
    async bytes() {
      return consumeBytes(this);
    }
    async text() {
      const b = await consumeBytes(this);
      return Buffer.from(b).toString("utf8");
    }
    async json() {
      return JSON.parse(await this.text());
    }
    async blob() {
      const b = await consumeBytes(this);
      return new Blob([b], { type: this.headers.get("content-type") ?? "" });
    }
    async formData() {
      const b = await consumeBytes(this);
      return parseBodyFormData(b, this.headers.get("content-type") ?? "");
    }
    clone() {
      if (this.bodyUsed) throw new TypeError("Cannot clone used Request");
      return new Request(this);
    }
  }

  global.ReadableStream = ReadableStream;
  global.WritableStream = WritableStream;
  global.TransformStream = TransformStream;
  global.Blob = Blob;
  global.File = File;
  global.FileList = FileList;
  global.ProgressEvent = ProgressEvent;
  global.FileReader = FileReader;
  global.FileReaderSync = FileReaderSync;
  global.Headers = Headers;
  global.Response = Response;
  global.Request = Request;

  global.__enoPopulateFetchResponse = function(status, statusText, url, pairs, bodyUint8) {
    const headers = new Headers(pairs);
    const resp = new Response(bodyUint8 && bodyUint8.byteLength > 0 ? bodyUint8 : null, {
      status,
      statusText,
      headers,
    });
    resp._rawBody = bodyUint8;
    resp.url = url;
    return resp;
  };
})
"#;
    let init_fn = vm.eval_script(web_globals_script, "<web_fetch_globals>")?;
    let g = vm.global();
    vm.call(init_fn, vm.undefined(), &[g])?;

    let pop_fn = vm.get(g, "__enoPopulateFetchResponse")?.root();
    vm.set_method(g, "fetch", 1, move |vm, _, args| {
        let url = if args[0].is_object_like() {
            vm.to_utf8(vm.get(args[0], "url")?)?
        } else {
            vm.to_utf8(args[0])?
        };
        let mut method = args[0]
            .is_object_like()
            .then(|| vm.get(args[0], "method").ok().and_then(|v| v.as_string()))
            .flatten()
            .unwrap_or_else(|| "GET".to_string());
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut body = Vec::new();

        if url.starts_with("blob:") {
            let cap = vm.create_promise()?;
            let promise = cap.promise();
            if let Some(blob) = crate::url::resolve_object_url(vm, &url) {
                let raw = vm
                    .get(blob, "_bytes")
                    .ok()
                    .and_then(|v| vm.extract_bytes(v))
                    .unwrap_or_default();
                let mime = vm
                    .get(blob, "type")
                    .ok()
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "application/octet-stream".to_string());
                let pairs_arr = vm.create_array(&[
                    vm.create_array(&[vm.string("content-type"), vm.string(&mime)]),
                    vm.create_array(&[
                        vm.string("content-length"),
                        vm.string(&raw.len().to_string()),
                    ]),
                ]);
                let body_arr = if method == "HEAD" {
                    vm.create_uint8_array(&[])?
                } else {
                    vm.create_uint8_array(&raw)?
                };
                let resp = vm.call(
                    pop_fn.value(),
                    vm.undefined(),
                    &[
                        vm.int32(200),
                        vm.string("OK"),
                        vm.string(&url),
                        pairs_arr,
                        body_arr,
                    ],
                )?;
                let _ = cap.resolve(vm, resp);
            } else {
                let err = vm.create_error(ErrorKind::TypeError, "Failed to fetch blob URL", None);
                let _ = cap.reject(vm, err);
            }
            return Ok(promise);
        }

        if let Some(rest) = url.strip_prefix("data:") {
            let cap = vm.create_promise()?;
            let promise = cap.promise();
            if let Some((meta, payload)) = rest.split_once(',') {
                let is_b64 = meta.ends_with(";base64") || meta.eq_ignore_ascii_case("base64");
                let mime_raw = if is_b64 {
                    meta.strip_suffix(";base64").unwrap_or("").trim()
                } else {
                    meta.trim()
                };
                let mime = if mime_raw.is_empty() {
                    "text/plain;charset=US-ASCII"
                } else {
                    mime_raw
                };
                let decoded = if is_b64 {
                    decode_string_to_bytes(payload, "base64")
                } else {
                    Ok(percent_decode_data_url(payload))
                };
                match decoded {
                    Ok(raw) => {
                        let pairs_arr = vm.create_array(&[
                            vm.create_array(&[vm.string("content-type"), vm.string(mime)]),
                            vm.create_array(&[
                                vm.string("content-length"),
                                vm.string(&raw.len().to_string()),
                            ]),
                        ]);
                        let body_arr = vm.create_uint8_array(&raw)?;
                        let resp = vm.call(
                            pop_fn.value(),
                            vm.undefined(),
                            &[
                                vm.int32(200),
                                vm.string("OK"),
                                vm.string(&url),
                                pairs_arr,
                                body_arr,
                            ],
                        )?;
                        let _ = cap.resolve(vm, resp);
                    }
                    Err(e) => {
                        let err = vm.create_error(ErrorKind::TypeError, &e, None);
                        let _ = cap.reject(vm, err);
                    }
                }
            } else {
                let err = vm.create_error(ErrorKind::TypeError, "Invalid data URL", None);
                let _ = cap.reject(vm, err);
            }
            return Ok(promise);
        }

        if args[0].is_object_like() {
            if let Ok(req_h) = vm.get(args[0], "headers") {
                collect_js_headers(vm, req_h, &mut headers)?;
            }
            if let Ok(raw_b) = vm.get(args[0], "_rawBody") {
                if let Some(bytes) = vm.extract_bytes(raw_b) {
                    body = bytes;
                }
            }
        }

        if let Some(&init) = args.get(1) {
            if init.is_object_like() {
                if let Ok(m) = vm.get(init, "method") {
                    if let Some(ms) = m.as_string() {
                        method = ms.to_ascii_uppercase();
                    }
                }
                if let Ok(h) = vm.get(init, "headers") {
                    if !h.is_nullish() {
                        headers.clear();
                        collect_js_headers(vm, h, &mut headers)?;
                    }
                }
                if let Ok(b) = vm.get(init, "body") {
                    if !b.is_nullish() {
                        body = to_chunk_bytes(vm, b, None)?;
                    }
                }
            }
        }

        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let pf = pop_fn.clone();
        spawn_promise(vm, &host, async move {
            let wire = send_http_request(&url, &method, &headers, &body)
                .await
                .map_err(|msg| (Some("ERR_FETCH".to_string()), msg))?;
            Ok(Box::new(move |vm: &JsVm| {
                let mut pair_vals = Vec::with_capacity(wire.headers.len());
                for (k, v) in &wire.headers {
                    pair_vals.push(vm.create_array(&[vm.string(k), vm.string(v)]));
                }
                let pairs_arr = vm.create_array(&pair_vals);
                let body_arr = vm.create_uint8_array(&wire.body)?;
                let reason = if wire.reason.is_empty() {
                    default_reason(wire.status).to_string()
                } else {
                    wire.reason
                };
                vm.call(
                    pf.value(),
                    vm.undefined(),
                    &[
                        vm.int32(i32::from(wire.status)),
                        vm.string(&reason),
                        vm.string(&url),
                        pairs_arr,
                        body_arr,
                    ],
                )
            }) as _)
        })
    })?;

    Ok(())
}

fn percent_decode_data_url(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn collect_js_headers(
    vm: &JsVm,
    h: JsValue,
    out: &mut Vec<(String, String)>,
) -> Result<(), JsValue> {
    if !h.is_object_like() {
        return Ok(());
    }
    if let Ok(fe) = vm.get(h, "forEach") {
        if fe.is_function() {
            let collector = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
            let c_ref = collector.clone();
            let cb = vm.create_function("hdrEach", 2, move |vm, _, a| {
                let v = vm.to_utf8(a.first().copied().unwrap_or_else(JsValue::undefined))?;
                let k = vm.to_utf8(a.get(1).copied().unwrap_or_else(JsValue::undefined))?;
                c_ref.borrow_mut().push((k, v));
                Ok(vm.undefined())
            })?;
            vm.call(fe, h, &[cb])?;
            out.extend(collector.borrow_mut().drain(..));
            return Ok(());
        }
    }
    for k in vm.keys(h)? {
        out.push((k.clone(), vm.to_utf8(vm.get(h, &k)?)?));
    }
    Ok(())
}
