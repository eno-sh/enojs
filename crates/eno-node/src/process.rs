use crate::events::attach_emitter_methods;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm};
use std::io::Write;

pub struct EnoNodeVersion;

impl EnoNodeVersion {
    pub const MAJOR: u32 = 22;
    pub const MINOR: u32 = 23;
    pub const PATCH: u32 = 4;
}

pub fn register_process(vm: &JsVm) -> Result<JsValue, JsValue> {
    let g = vm.global();
    if let Ok(existing) = vm.get(g, "process") {
        if !existing.is_undefined() {
            return Ok(existing);
        }
    }

    let proc_obj = vm.create_object();
    attach_emitter_methods(vm, proc_obj)?;

    let cli_args = runtime_host(vm).map(|h| h.cli_args()).unwrap_or_default();
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "eno".to_string());

    let mut argv = vec![vm.string(&exe)];
    for a in cli_args {
        argv.push(vm.string(&a));
    }
    vm.set(proc_obj, "argv", vm.create_array(&argv))?;
    vm.set_str(proc_obj, "argv0", &exe)?;
    vm.set_str(proc_obj, "execPath", &exe)?;
    vm.set(proc_obj, "execArgv", vm.create_array(&[]))?;
    vm.set(proc_obj, "pid", vm.int32(std::process::id() as i32))?;
    #[cfg(unix)]
    vm.set(proc_obj, "ppid", vm.int32(unsafe { libc::getppid() }))?;
    #[cfg(not(unix))]
    vm.set(proc_obj, "ppid", vm.int32(0))?;

    vm.set_str(proc_obj, "platform", crate::os::platform_name())?;
    vm.set_str(proc_obj, "arch", crate::os::arch_name())?;
    vm.set_str(proc_obj, "version", "v22.23.4")?;
    vm.set_str(proc_obj, "title", "eno")?;

    let versions = vm.create_object();
    vm.set_str(versions, "eno", env!("CARGO_PKG_VERSION"))?;
    vm.set_str(versions, "libjs", "ladybird")?;
    vm.set_str(versions, "node", "22.23.4")?;
    vm.set_str(versions, "napi", "10")?;
    vm.set_str(versions, "openssl", "3.5.7")?;
    vm.set(proc_obj, "versions", versions)?;

    let release = vm.create_object();
    vm.set_str(release, "name", "node")?;
    vm.set(proc_obj, "release", release)?;

    let env_obj = vm.create_object();
    for (k, v) in std::env::vars() {
        vm.set_str(env_obj, &k, &v)?;
    }
    vm.set(proc_obj, "env", env_obj)?;
    vm.set(proc_obj, "exitCode", vm.undefined())?;

    vm.set_method(proc_obj, "cwd", 0, |vm, _, _| {
        let p = std::env::current_dir()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.string(&p.to_string_lossy()))
    })?;

    vm.set_method(proc_obj, "chdir", 1, |vm, _, args| {
        let dir = vm.to_utf8(args[0])?;
        std::env::set_current_dir(&dir)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("{e}: '{dir}'"), None))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(proc_obj, "exit", 0, |vm, this, args| {
        let code = args
            .first()
            .filter(|v| !v.is_undefined())
            .and_then(|v| v.as_f64())
            .map(|n| n as i32)
            .or_else(|| vm.get(this, "exitCode").ok().and_then(|v| v.as_f64()).map(|n| n as i32))
            .unwrap_or(0);
        if let Some(host) = runtime_host(vm) {
            host.request_exit(code);
        }
        std::process::exit(code);
    })?;

    vm.set_method(proc_obj, "nextTick", 1, |vm, _, args| {
        let Some(&cb) = args.first() else {
            return vm.throw_type_error("Callback must be a function");
        };
        if !cb.is_function() {
            return vm.throw_type_error("Callback must be a function");
        }
        let cb_root = cb.root();
        let rest: Vec<eno_js::JsRoot> = args[1..].iter().map(|v| v.root()).collect();
        let captured_ctx = vm.async_context_id();
        if let Some(host) = runtime_host(vm) {
            host.post_task(Box::new(move |vm| {
                let prev_ctx = vm.async_context_id();
                vm.set_async_context_id(captured_ctx);
                let vals: Vec<JsValue> = rest.iter().map(|r| r.value()).collect();
                let _ = vm.call(cb_root.value(), vm.undefined(), &vals);
                vm.set_async_context_id(prev_ctx);
            }));
        }
        Ok(vm.undefined())
    })?;

    let hrtime_fn = vm.create_function("hrtime", 0, |vm, _, args| {
        let ns = runtime_host(vm).map_or(0u128, |h| h.start_time_instant().elapsed().as_nanos());
        let secs = (ns / 1_000_000_000) as f64;
        let rem_ns = (ns % 1_000_000_000) as f64;
        if let Some(&prev) = args.first() {
            if prev.is_array() {
                let ps = vm.get_index(prev, 0)?.as_f64().unwrap_or(0.0);
                let pns = vm.get_index(prev, 1)?.as_f64().unwrap_or(0.0);
                let mut ds = secs - ps;
                let mut dns = rem_ns - pns;
                if dns < 0.0 {
                    ds -= 1.0;
                    dns += 1_000_000_000.0;
                }
                return Ok(vm.create_array(&[vm.number(ds), vm.number(dns)]));
            }
        }
        Ok(vm.create_array(&[vm.number(secs), vm.number(rem_ns)]))
    })?;
    vm.set_method(hrtime_fn, "bigint", 0, |vm, _, _| {
        let ns = runtime_host(vm).map_or(0u64, |h| h.start_time_instant().elapsed().as_nanos() as u64);
        Ok(vm.bigint_u64(ns))
    })?;
    vm.set(proc_obj, "hrtime", hrtime_fn)?;

    vm.set_method(proc_obj, "uptime", 0, |vm, _, _| {
        let s = runtime_host(vm).map_or(0.0, |h| h.start_time_instant().elapsed().as_secs_f64());
        Ok(vm.number(s))
    })?;

    vm.set_method(proc_obj, "memoryUsage", 0, |vm, _, _| {
        let m = vm.create_object();
        let rss = read_rss();
        vm.set(m, "rss", vm.number(rss as f64))?;
        vm.set(m, "heapTotal", vm.number(0.0))?;
        vm.set(m, "heapUsed", vm.number(0.0))?;
        vm.set(m, "external", vm.number(0.0))?;
        Ok(m)
    })?;

    vm.set_method(proc_obj, "cpuUsage", 0, |vm, _, args| {
        let (user, system) = read_cpu_usage();
        let (previous_user, previous_system) = args
            .first()
            .filter(|value| value.is_object_like())
            .map(|previous| {
                let user = vm
                    .get(*previous, "user")
                    .ok()
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0);
                let system = vm
                    .get(*previous, "system")
                    .ok()
                    .and_then(|value| value.as_f64())
                    .unwrap_or(0.0);
                (user, system)
            })
            .unwrap_or((0.0, 0.0));
        let usage = vm.create_object();
        vm.set(usage, "user", vm.number(user - previous_user))?;
        vm.set(usage, "system", vm.number(system - previous_system))?;
        Ok(usage)
    })?;

    vm.set_method(proc_obj, "dlopen", 2, |vm, _, args| {
        let Some(&module_obj) = args.first() else {
            return vm.throw_type_error("process.dlopen requires (module, filename)");
        };
        let filename_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let filename = vm.to_utf8(filename_val)?;
        crate::napi::load_napi_module(vm, module_obj, &filename)
    })?;

    vm.set_method(proc_obj, "kill", 1, |vm, _, args| {
        let pid = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
        #[cfg(unix)]
        let sig = args
            .get(1)
            .and_then(|v| v.as_f64())
            .map_or(libc::SIGTERM, |n| n as i32);
        #[cfg(unix)]
        {
            let rc = unsafe { libc::kill(pid, sig) };
            if rc != 0 {
                return vm.throw_error("Failed to send signal to process");
            }
        }
        Ok(vm.bool(true))
    })?;

    // stdout / stderr / stdin minimal streams
    let stdout_obj = make_stdio_stream(vm, false)?;
    let stderr_obj = make_stdio_stream(vm, true)?;
    let stdin_obj = vm.create_object();
    attach_emitter_methods(vm, stdin_obj)?;
    vm.set(stdin_obj, "fd", vm.int32(0))?;
    vm.set(stdin_obj, "isTTY", vm.bool(std::io::IsTerminal::is_terminal(&std::io::stdin())))?;

    vm.set(proc_obj, "stdout", stdout_obj)?;
    vm.set(proc_obj, "stderr", stderr_obj)?;
    vm.set(proc_obj, "stdin", stdin_obj)?;

    vm.set(g, "process", proc_obj)?;
    #[cfg(unix)]
    crate::fork_ipc::install_process_channel(vm, proc_obj)?;
    Ok(proc_obj)
}

fn make_stdio_stream(vm: &JsVm, is_stderr: bool) -> Result<JsValue, JsValue> {
    let s = vm.create_object();
    attach_emitter_methods(vm, s)?;
    vm.set(s, "fd", vm.int32(if is_stderr { 2 } else { 1 }))?;
    let is_tty = if is_stderr {
        std::io::IsTerminal::is_terminal(&std::io::stderr())
    } else {
        std::io::IsTerminal::is_terminal(&std::io::stdout())
    };
    vm.set(s, "isTTY", vm.bool(is_tty))?;
    vm.set(s, "columns", vm.int32(80))?;
    vm.set(s, "rows", vm.int32(24))?;

    vm.set_method(s, "write", 1, move |vm, _, args| {
        let Some(&chunk) = args.first() else {
            return Ok(vm.bool(true));
        };
        let bytes = if let Some(b) = vm.extract_bytes(chunk) {
            b
        } else {
            vm.to_utf8(chunk)?.into_bytes()
        };
        if is_stderr {
            let mut lock = std::io::stderr().lock();
            let _ = lock.write_all(&bytes);
            let _ = lock.flush();
        } else {
            let mut lock = std::io::stdout().lock();
            let _ = lock.write_all(&bytes);
            let _ = lock.flush();
        }
        Ok(vm.bool(true))
    })?;
    vm.set_method(s, "end", 0, |vm, _, _| Ok(vm.undefined()))?;
    Ok(s)
}

fn read_rss() -> u64 {
    #[cfg(target_os = "linux")]
    if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
        let pages: u64 = statm
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) as u64 };
        return pages.saturating_mul(page_size.max(4096));
    }
    0
}

fn read_cpu_usage() -> (f64, f64) {
    #[cfg(unix)]
    {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } == 0 {
            let usage = unsafe { usage.assume_init() };
            let micros = |time: libc::timeval| {
                time.tv_sec as f64 * 1_000_000.0 + time.tv_usec as f64
            };
            return (micros(usage.ru_utime), micros(usage.ru_stime));
        }
    }
    (0.0, 0.0)
}
