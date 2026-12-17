use crate::events::{attach_emitter_methods, emit_native_event};
use eno_ext::host::runtime_host;
use eno_js::{JsPromiseCap, JsRoot, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::rc::Rc;
use tokio::io::{AsyncBufReadExt, BufReader};

fn get_window_size(fd: libc::c_int) -> (i32, i32) {
    #[cfg(unix)]
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            return (i32::from(ws.ws_col), i32::from(ws.ws_row));
        }
    }
    (80, 24)
}

fn is_fd_tty(fd: libc::c_int) -> bool {
    unsafe { libc::isatty(fd) == 1 }
}

pub fn register_tty(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "isatty", 1, |vm, _, args| {
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as libc::c_int;
        Ok(vm.bool(fd >= 0 && is_fd_tty(fd)))
    })?;

    let read_ctor = vm.create_constructor("ReadStream", 1, |vm, this, args| {
        attach_emitter_methods(vm, this)?;
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as libc::c_int;
        vm.set(this, "fd", vm.int32(fd))?;
        vm.set(this, "isTTY", vm.bool(is_fd_tty(fd)))?;
        vm.set(this, "isRaw", vm.bool(false))?;

        #[cfg(unix)]
        let orig_termios: Rc<RefCell<Option<libc::termios>>> = Rc::new(RefCell::new(None));
        vm.set_method(this, "setRawMode", 1, move |vm, this, args| {
            let enable = args.first().is_some_and(|v| v.to_bool());
            #[cfg(unix)]
            unsafe {
                if is_fd_tty(fd) {
                    if enable {
                        let mut cur: libc::termios = std::mem::zeroed();
                        if libc::tcgetattr(fd, &mut cur) == 0 {
                            if orig_termios.borrow().is_none() {
                                *orig_termios.borrow_mut() = Some(cur);
                            }
                            let mut raw = cur;
                            libc::cfmakeraw(&mut raw);
                            libc::tcsetattr(fd, libc::TCSANOW, &raw);
                        }
                    } else if let Some(orig) = *orig_termios.borrow() {
                        libc::tcsetattr(fd, libc::TCSANOW, &orig);
                    }
                }
            }
            vm.set(this, "isRaw", vm.bool(enable))?;
            Ok(this)
        })?;
        Ok(this)
    })?;
    vm.set(obj, "ReadStream", read_ctor)?;

    let write_ctor = vm.create_constructor("WriteStream", 1, |vm, this, args| {
        attach_emitter_methods(vm, this)?;
        let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0) as libc::c_int;
        let is_tty = is_fd_tty(fd);
        let (cols, rows) = get_window_size(fd);
        vm.set(this, "fd", vm.int32(fd))?;
        vm.set(this, "isTTY", vm.bool(is_tty))?;
        vm.set(this, "columns", vm.int32(cols))?;
        vm.set(this, "rows", vm.int32(rows))?;

        vm.set_method(this, "getWindowSize", 0, move |vm, _, _| {
            let (c, r) = get_window_size(fd);
            Ok(vm.create_array(&[vm.int32(c), vm.int32(r)]))
        })?;
        vm.set_method(this, "getColorDepth", 0, |vm, _, _| {
            let depth = if std::env::var_os("NO_COLOR").is_some() {
                1
            } else if std::env::var("COLORTERM")
                .is_ok_and(|c| c == "truecolor" || c == "24bit")
            {
                24
            } else {
                8
            };
            Ok(vm.int32(depth))
        })?;
        vm.set_method(this, "hasColors", 0, |vm, _, args| {
            let count = args.first().and_then(|v| v.as_f64()).unwrap_or(16.0);
            let ok = std::env::var_os("NO_COLOR").is_none() && count <= 16_777_216.0;
            Ok(vm.bool(ok))
        })?;
        vm.set_method(this, "write", 1, move |vm, _, args| {
            let txt = args.first().map(|v| vm.to_utf8(*v)).transpose()?.unwrap_or_default();
            if fd == 2 {
                let _ = std::io::stderr().write_all(txt.as_bytes());
                let _ = std::io::stderr().flush();
            } else {
                let _ = std::io::stdout().write_all(txt.as_bytes());
                let _ = std::io::stdout().flush();
            }
            if let Some(cb) = args.last().filter(|v| v.is_function()) {
                let _ = vm.call(*cb, vm.undefined(), &[]);
            }
            Ok(vm.bool(true))
        })?;
        Ok(this)
    })?;
    vm.set(obj, "WriteStream", write_ctor)?;

    Ok(obj)
}

fn write_output(vm: &JsVm, out_stream: Option<JsValue>, text: &str) {
    if let Some(s) = out_stream {
        if let Ok(w) = vm.get(s, "write") {
            if w.is_function() {
                let _ = vm.call(w, s, &[vm.string(text)]);
                return;
            }
        }
    }
    let _ = std::io::stdout().write_all(text.as_bytes());
    let _ = std::io::stdout().flush();
}

struct RlState {
    prompt: String,
    closed: bool,
    paused: bool,
    pending_questions: VecDeque<EitherQuestion>,
    buffered_lines: VecDeque<String>,
    async_waiters: VecDeque<JsPromiseCap>,
    handle_id: Option<u64>,
}

enum EitherQuestion {
    Callback(JsRoot),
    Promise(JsPromiseCap),
}

fn deliver_line(vm: &JsVm, iface: JsValue, st_rc: &Rc<RefCell<RlState>>, line: String) {
    let waiter = {
        let mut st = st_rc.borrow_mut();
        if st.closed {
            return;
        }
        st.pending_questions.pop_front()
    };
    match waiter {
        Some(EitherQuestion::Callback(cb)) => {
            let _ = vm.call(cb.value(), iface, &[vm.string(&line)]);
            vm.drain_microtasks();
        }
        Some(EitherQuestion::Promise(cap)) => {
            let _ = cap.resolve(vm, vm.string(&line));
            vm.drain_microtasks();
        }
        None => {
            let async_w = st_rc.borrow_mut().async_waiters.pop_front();
            if let Some(cap) = async_w {
                let res = vm.create_object();
                let _ = vm.set_str(res, "value", &line);
                let _ = vm.set(res, "done", vm.bool(false));
                let _ = cap.resolve(vm, res);
                vm.drain_microtasks();
            } else {
                st_rc.borrow_mut().buffered_lines.push_back(line.clone());
                let _ = emit_native_event(vm, iface, "line", &[vm.string(&line)]);
                vm.drain_microtasks();
            }
        }
    }
}

fn init_readline_interface(
    vm: &JsVm,
    iface: JsValue,
    opts: JsValue,
    _promises_mode: bool,
) -> Result<JsValue, JsValue> {
    attach_emitter_methods(vm, iface)?;
    let input = vm
        .get(opts, "input")
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null());
    let output = vm
        .get(opts, "output")
        .ok()
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| v.root());
    let prompt_str = vm
        .get(opts, "prompt")
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "> ".to_string());

    let state = Rc::new(RefCell::new(RlState {
        prompt: prompt_str,
        closed: false,
        paused: false,
        pending_questions: VecDeque::new(),
        buffered_lines: VecDeque::new(),
        async_waiters: VecDeque::new(),
        handle_id: None,
    }));

    let st_sp = state.clone();
    vm.set_method(iface, "setPrompt", 1, move |vm, _, args| {
        st_sp.borrow_mut().prompt = vm.to_utf8(args[0])?;
        Ok(vm.undefined())
    })?;

    let st_gp = state.clone();
    vm.set_method(iface, "getPrompt", 0, move |vm, _, _| {
        Ok(vm.string(&st_gp.borrow().prompt))
    })?;

    let st_pr = state.clone();
    let out_pr = output.clone();
    vm.set_method(iface, "prompt", 0, move |vm, _, _| {
        let p = st_pr.borrow().prompt.clone();
        write_output(vm, out_pr.as_ref().map(|r| r.value()), &p);
        Ok(vm.undefined())
    })?;

    let st_q = state.clone();
    let out_q = output.clone();
    vm.set_method(iface, "question", 1, move |vm, _, args| {
        let query = args.first().map(|v| vm.to_utf8(*v)).transpose()?.unwrap_or_default();
        write_output(vm, out_q.as_ref().map(|r| r.value()), &query);
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            st_q.borrow_mut()
                .pending_questions
                .push_back(EitherQuestion::Callback(cb.root()));
            Ok(vm.undefined())
        } else {
            let cap = vm.create_promise()?;
            let p = cap.promise();
            st_q.borrow_mut()
                .pending_questions
                .push_back(EitherQuestion::Promise(cap));
            Ok(p)
        }
    })?;

    let st_pause = state.clone();
    vm.set_method(iface, "pause", 0, move |vm, this, _| {
        st_pause.borrow_mut().paused = true;
        emit_native_event(vm, this, "pause", &[])?;
        Ok(this)
    })?;

    let st_res = state.clone();
    vm.set_method(iface, "resume", 0, move |vm, this, _| {
        st_res.borrow_mut().paused = false;
        emit_native_event(vm, this, "resume", &[])?;
        Ok(this)
    })?;

    let st_close = state.clone();
    vm.set_method(iface, "close", 0, move |vm, this, _| {
        let (h_opt, waiters) = {
            let mut st = st_close.borrow_mut();
            if st.closed {
                return Ok(vm.undefined());
            }
            st.closed = true;
            let ws: Vec<JsPromiseCap> = st.async_waiters.drain(..).collect();
            (st.handle_id.take(), ws)
        };
        if let (Some(id), Some(host)) = (h_opt, runtime_host(vm)) {
            host.release_handle(id);
        }
        for cap in waiters {
            let res = vm.create_object();
            let _ = vm.set(res, "value", vm.undefined());
            let _ = vm.set(res, "done", vm.bool(true));
            let _ = cap.resolve(vm, res);
        }
        emit_native_event(vm, this, "close", &[])?;
        Ok(vm.undefined())
    })?;

    let st_write = state.clone();
    let iface_w = iface.root();
    vm.set_method(iface, "write", 1, move |vm, _, args| {
        if let Some(s) = args.first().and_then(|v| v.as_string()) {
            for line in s.split('\n').filter(|l| !l.is_empty()) {
                deliver_line(vm, iface_w.value(), &st_write, line.trim_end_matches('\r').to_string());
            }
        }
        Ok(vm.undefined())
    })?;

    // [Symbol.asyncIterator] support for `for await (const line of rl)`
    let st_iter = state.clone();
    let iter_fn = vm.create_function("asyncIter", 0, move |vm, _, _| {
        let it = vm.create_object();
        let st_n = st_iter.clone();
        vm.set_method(it, "next", 0, move |vm, _, _| {
            let cap = vm.create_promise()?;
            let p = cap.promise();
            let line_opt = st_n.borrow_mut().buffered_lines.pop_front();
            if let Some(line) = line_opt {
                let res = vm.create_object();
                vm.set_str(res, "value", &line)?;
                vm.set(res, "done", vm.bool(false))?;
                let _ = cap.resolve(vm, res);
            } else if st_n.borrow().closed {
                let res = vm.create_object();
                vm.set(res, "value", vm.undefined())?;
                vm.set(res, "done", vm.bool(true))?;
                let _ = cap.resolve(vm, res);
            } else {
                st_n.borrow_mut().async_waiters.push_back(cap);
            }
            Ok(p)
        })?;
        Ok(it)
    })?;
    let attach_sym = vm.eval_script("(function(o, f){ o[Symbol.asyncIterator] = f; })", "<rl_iter>")?;
    vm.call(attach_sym, vm.undefined(), &[iface, iter_fn])?;

    // Hook custom JS input stream (`on('data')` & `on('end')`) OR real stdin if TTY/stdin
    if let Some(inp) = input {
        if let Ok(on_fn) = vm.get(inp, "on") {
            if on_fn.is_function() {
                let partial = Rc::new(RefCell::new(String::new()));
                let st_d = state.clone();
                let p_d = partial.clone();
                let if_d = iface.root();
                let on_data = vm.create_function("rlData", 1, move |vm, _, args| {
                    let Some(&chunk) = args.first() else {
                        return Ok(vm.undefined());
                    };
                    let txt = if let Some(bytes) = vm.extract_bytes(chunk) {
                        String::from_utf8_lossy(&bytes).into_owned()
                    } else {
                        vm.to_utf8(chunk)?
                    };
                    let mut buf = p_d.borrow_mut();
                    buf.push_str(&txt);
                    while let Some(pos) = buf.find('\n') {
                        let line = buf[..pos].trim_end_matches('\r').to_string();
                        buf.drain(..=pos);
                        deliver_line(vm, if_d.value(), &st_d, line);
                    }
                    Ok(vm.undefined())
                })?;

                let st_e = state.clone();
                let p_e = partial;
                let if_e = iface.root();
                let on_end = vm.create_function("rlEnd", 0, move |vm, _, _| {
                    let rem = std::mem::take(&mut *p_e.borrow_mut());
                    if !rem.is_empty() {
                        deliver_line(vm, if_e.value(), &st_e, rem.trim_end_matches('\r').to_string());
                    }
                    if let Ok(c_fn) = vm.get(if_e.value(), "close") {
                        let _ = vm.call(c_fn, if_e.value(), &[]);
                    }
                    Ok(vm.undefined())
                })?;

                let _ = vm.call(on_fn, inp, &[vm.string("data"), on_data]);
                let _ = vm.call(on_fn, inp, &[vm.string("end"), on_end]);
                return Ok(iface);
            }
        }
    }

    // Fallback: spawn async tokio::io::stdin reader (wait: ref when listeners or questions attached)
    if let Some(host) = runtime_host(vm) {
        let h_id = host.alloc_handle(false);
        state.borrow_mut().handle_id = Some(h_id);
        let vm_c = vm.clone();
        let host_c = host.clone();
        let st_r = state.clone();
        let if_r = iface.root();
        host.spawn_local(Box::pin(async move {
            let mut lines = BufReader::new(tokio::io::stdin()).lines();
            loop {
                if st_r.borrow().closed {
                    break;
                }
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        deliver_line(&vm_c, if_r.value(), &st_r, line);
                    }
                    Ok(None) | Err(_) => {
                        if let Ok(c_fn) = vm_c.get(if_r.value(), "close") {
                            let _ = vm_c.call(c_fn, if_r.value(), &[]);
                        }
                        break;
                    }
                }
            }
            host_c.release_handle(h_id);
        }));
    }

    Ok(iface)
}

pub fn register_readline(vm: &JsVm, promises_mode: bool) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    let ctor = vm.create_constructor("Interface", 1, move |vm, this, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        init_readline_interface(vm, this, opts, promises_mode)
    })?;
    vm.set(obj, "Interface", ctor)?;

    vm.set_method(obj, "createInterface", 1, move |vm, _, args| {
        let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
        let inst = vm.create_object();
        init_readline_interface(vm, inst, opts, promises_mode)
    })?;

    vm.set_method(obj, "clearLine", 2, |vm, _, args| {
        let stream = args.first().copied().unwrap_or_else(JsValue::undefined);
        let dir = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        let code = match dir {
            -1 => "\x1b[1K",
            1 => "\x1b[0K",
            _ => "\x1b[2K",
        };
        write_output(vm, Some(stream), code);
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    vm.set_method(obj, "clearScreenDown", 1, |vm, _, args| {
        let stream = args.first().copied().unwrap_or_else(JsValue::undefined);
        write_output(vm, Some(stream), "\x1b[0J");
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    vm.set_method(obj, "cursorTo", 2, |vm, _, args| {
        let stream = args.first().copied().unwrap_or_else(JsValue::undefined);
        let x = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as i32 + 1;
        let y_opt = args.get(2).filter(|v| v.is_number()).and_then(|v| v.as_f64()).map(|n| n.max(0.0) as i32 + 1);
        let seq = match y_opt {
            Some(y) => format!("\x1b[{y};{x}H"),
            None => format!("\x1b[{x}G"),
        };
        write_output(vm, Some(stream), &seq);
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    vm.set_method(obj, "moveCursor", 3, |vm, _, args| {
        let stream = args.first().copied().unwrap_or_else(JsValue::undefined);
        let dx = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        let dy = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        let mut seq = String::new();
        if dx > 0 { seq.push_str(&format!("\x1b[{dx}C")); }
        else if dx < 0 { seq.push_str(&format!("\x1b[{}D", -dx)); }
        if dy > 0 { seq.push_str(&format!("\x1b[{dy}B")); }
        else if dy < 0 { seq.push_str(&format!("\x1b[{}A", -dy)); }
        write_output(vm, Some(stream), &seq);
        if let Some(cb) = args.last().filter(|v| v.is_function()) {
            let _ = vm.call(*cb, vm.undefined(), &[]);
        }
        Ok(vm.bool(true))
    })?;

    vm.set_method(obj, "emitKeypressEvents", 1, |vm, _, _| Ok(vm.undefined()))?;

    Ok(obj)
}
