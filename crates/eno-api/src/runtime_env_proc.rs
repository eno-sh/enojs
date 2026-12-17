use eno_console::{ColorMode, should_color_stderr, should_color_stdout, strip_ansi, style_with};
use eno_ext::{host::runtime_host, spawn_promise};
use eno_js::{ErrorKind, JsValue, JsVm};
use owo_colors::Style;

pub fn register_eno_runtime(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set_str(obj, "version", env!("CARGO_PKG_VERSION"))?;
    vm.set(obj, "phase", vm.int32(1))?;
    vm.set_str(obj, "engine", "LibJS")?;
    vm.set_str(obj, "os", std::env::consts::OS)?;
    vm.set_str(obj, "arch", std::env::consts::ARCH)?;

    let mut active_features = Vec::new();
    if let Some(host) = runtime_host(vm) {
        let meta_list = host.subsystem_metadata();
        let mut feature_vals = Vec::new();
        for m in &meta_list {
            if m.compile_enabled {
                if let Some(f) = m.feature_flag {
                    feature_vals.push(vm.string(f));
                    active_features.push(f.to_string());
                }
            }
        }
        vm.set(obj, "features", vm.create_array(&feature_vals))?;
    }

    vm.set_method(obj, "subsystems", 0, |vm, _this, _args| {
        let Some(host) = runtime_host(vm) else {
            return Ok(vm.create_array(&[]));
        };
        let list = host.subsystem_metadata();
        let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_string());
        vm.json_parse(&json)
    })?;

    vm.set_method(obj, "hasSubsystem", 1, |vm, _this, args| {
        let spec = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        let Some(host) = runtime_host(vm) else {
            return Ok(vm.bool(false));
        };
        let meta_match = host
            .subsystem_metadata()
            .iter()
            .any(|m| (m.specifier == spec || m.name == spec) && m.implemented);
        let is_unimplemented_stub = host
            .subsystem_metadata()
            .iter()
            .any(|m| m.specifier == spec && !m.implemented);
        let builtin_match = !is_unimplemented_stub
            && host.builtin_specifiers().iter().any(|b| b == &spec);
        Ok(vm.bool(meta_match || builtin_match))
    })?;

    vm.set_method(obj, "builtins", 0, |vm, _this, _args| {
        let Some(host) = runtime_host(vm) else {
            return Ok(vm.create_array(&[]));
        };
        let vals: Vec<JsValue> = host
            .builtin_specifiers()
            .into_iter()
            .map(|s| vm.string(&s))
            .collect();
        Ok(vm.create_array(&vals))
    })?;

    vm.set_method(obj, "gc", 0, |vm, _this, _args| {
        vm.collect_garbage();
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "uptimeMs", 0, |vm, _this, _args| {
        let ms = runtime_host(vm).map_or(0.0, |h| h.start_time_instant().elapsed().as_secs_f64() * 1000.0);
        Ok(vm.number(ms))
    })?;

    vm.set_method(obj, "memoryUsage", 0, |vm, _this, _args| {
        let mem = vm.create_object();
        let rss = read_proc_rss_bytes();
        vm.set(mem, "rss", vm.number(rss as f64))?;
        Ok(mem)
    })?;

    Ok(obj)
}

pub fn register_eno_color(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let mode = runtime_host(vm)
        .map(|h| match h.color_mode_code() {
            1 => ColorMode::Always,
            2 => ColorMode::Never,
            _ => ColorMode::Auto,
        })
        .unwrap_or(ColorMode::Auto);

    let styles: &[(&str, Style)] = &[
        ("red", Style::new().red()),
        ("green", Style::new().green()),
        ("yellow", Style::new().yellow()),
        ("blue", Style::new().blue()),
        ("cyan", Style::new().cyan()),
        ("magenta", Style::new().magenta()),
        ("gray", Style::new().bright_black()),
        ("white", Style::new().white()),
        ("dim", Style::new().dimmed()),
        ("bold", Style::new().bold()),
        ("italic", Style::new().italic()),
        ("underline", Style::new().underline()),
    ];

    for &(name, style) in styles {
        vm.set_method(obj, name, 1, move |vm, _this, args| {
            let input = args
                .first()
                .map(|v| vm.to_utf8(*v))
                .transpose()?
                .unwrap_or_default();
            let use_color = should_color_stdout(mode);
            Ok(vm.string(&style_with(&input, style, use_color)))
        })?;
    }

    vm.set_method(obj, "strip", 1, |vm, _this, args| {
        let input = args
            .first()
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_default();
        Ok(vm.string(&strip_ansi(&input)))
    })?;

    let supports = vm.create_object();
    vm.set(supports, "stdout", vm.bool(should_color_stdout(mode)))?;
    vm.set(supports, "stderr", vm.bool(should_color_stderr(mode)))?;
    vm.set(obj, "supportsColor", supports)?;

    Ok(obj)
}

pub fn register_eno_env(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_method(obj, "get", 1, |vm, _this, args| {
        let Some(&key_val) = args.first() else {
            return vm.throw_type_error("env.get(key) requires a key");
        };
        let key = vm.to_utf8(key_val)?;
        match std::env::var(&key) {
            Ok(val) => Ok(vm.string(&val)),
            Err(_) => Ok(vm.undefined()),
        }
    })?;

    vm.set_method(obj, "set", 2, |vm, _this, args| {
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let val = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        // Single-threaded JS main thread; mutation isolated to process environment by user request.
        unsafe { std::env::set_var(&key, &val) };
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "delete", 1, |vm, _this, args| {
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        unsafe { std::env::remove_var(&key) };
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "has", 1, |vm, _this, args| {
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        Ok(vm.bool(std::env::var_os(&key).is_some()))
    })?;

    vm.set_method(obj, "require", 1, |vm, _this, args| {
        let key = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        match std::env::var(&key) {
            Ok(val) => Ok(vm.string(&val)),
            Err(_) => vm.throw_code_error(
                "ERR_ENO_ENV_MISSING",
                &format!("Required environment variable '{key}' is not set"),
            ),
        }
    })?;

    vm.set_method(obj, "toObject", 0, |vm, _this, _args| {
        let out = vm.create_object();
        for (k, v) in std::env::vars() {
            vm.set_str(out, &k, &v)?;
        }
        Ok(out)
    })?;

    Ok(obj)
}

pub fn register_eno_process(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    let args = runtime_host(vm).map(|h| h.cli_args()).unwrap_or_default();
    let arg_vals: Vec<JsValue> = args.into_iter().map(|s| vm.string(&s)).collect();
    vm.set(obj, "argv", vm.create_array(&arg_vals))?;
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    vm.set_str(obj, "execPath", &exe)?;
    vm.set(obj, "pid", vm.int32(std::process::id() as i32))?;
    #[cfg(unix)]
    vm.set(obj, "ppid", vm.int32(unsafe { libc::getppid() }))?;
    vm.set_str(obj, "platform", node_platform_name())?;
    vm.set_str(obj, "arch", node_arch_name())?;

    vm.set_method(obj, "cwd", 0, |vm, _this, _args| {
        let cwd = std::env::current_dir()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        Ok(vm.string(&cwd.to_string_lossy()))
    })?;

    vm.set_method(obj, "chdir", 1, |vm, _this, args| {
        let dir = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        std::env::set_current_dir(&dir)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("{e}: '{dir}'"), None))?;
        Ok(vm.undefined())
    })?;

    vm.set_method(obj, "exit", 0, |vm, _this, args| {
        let code = args
            .first()
            .and_then(|v| v.as_f64())
            .map_or(0, |n| n as i32);
        if let Some(host) = runtime_host(vm) {
            host.request_exit(code);
        }
        std::process::exit(code);
    })?;

    vm.set_method(obj, "uptimeMs", 0, |vm, _this, _args| {
        let ms = runtime_host(vm).map_or(0.0, |h| h.start_time_instant().elapsed().as_secs_f64() * 1000.0);
        Ok(vm.number(ms))
    })?;

    vm.set_method(obj, "spawn", 1, |vm, _this, args| {
        let cmd = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let mut cmd_args = Vec::new();
        if let Some(&arg_list) = args.get(1) {
            if arg_list.is_array() {
                let len = vm.array_len(arg_list).unwrap_or(0);
                for i in 0..len {
                    let v = vm.get_index(arg_list, i as u32)?;
                    cmd_args.push(vm.to_utf8(v)?);
                }
            }
        }
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        spawn_promise(vm, &host, async move {
            let output = tokio::process::Command::new(&cmd)
                .args(&cmd_args)
                .output()
                .await
                .map_err(|e| (None, format!("Failed to spawn '{cmd}': {e}")))?;
            Ok(Box::new(move |vm: &JsVm| {
                let out = vm.create_object();
                let code = output.status.code().unwrap_or(-1);
                vm.set(out, "code", vm.int32(code))?;
                vm.set(out, "success", vm.bool(output.status.success()))?;
                vm.set_str(out, "stdout", &String::from_utf8_lossy(&output.stdout))?;
                vm.set_str(out, "stderr", &String::from_utf8_lossy(&output.stderr))?;
                Ok(out)
            }) as _)
        })
    })?;

    Ok(obj)
}

fn read_proc_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            let pages: u64 = statm
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) as u64 };
            return pages.saturating_mul(page_size.max(4096));
        }
    }
    0
}

fn node_platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn node_arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}
