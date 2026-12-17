use eno_js::{JsValue, JsVm};

pub fn register_os(vm: &JsVm) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();

    vm.set_str(obj, "EOL", if cfg!(windows) { "\r\n" } else { "\n" })?;
    vm.set_str(obj, "devNull", if cfg!(windows) { "\\\\.\\nul" } else { "/dev/null" })?;

    vm.set_method(obj, "platform", 0, |vm, _, _| Ok(vm.string(platform_name())))?;
    vm.set_method(obj, "arch", 0, |vm, _, _| Ok(vm.string(arch_name())))?;
    vm.set_method(obj, "machine", 0, |vm, _, _| Ok(vm.string(std::env::consts::ARCH)))?;
    vm.set_method(obj, "endianness", 0, |vm, _, _| {
        Ok(vm.string(if cfg!(target_endian = "little") { "LE" } else { "BE" }))
    })?;

    vm.set_method(obj, "type", 0, |vm, _, _| {
        let t = match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "Darwin",
            "windows" => "Windows_NT",
            other => other,
        };
        Ok(vm.string(t))
    })?;

    vm.set_method(obj, "release", 0, |vm, _, _| Ok(vm.string(&kernel_release())))?;
    vm.set_method(obj, "version", 0, |vm, _, _| Ok(vm.string(&kernel_version())))?;
    vm.set_method(obj, "hostname", 0, |vm, _, _| Ok(vm.string(&get_hostname())))?;
    vm.set_method(obj, "homedir", 0, |vm, _, _| Ok(vm.string(&get_homedir())))?;
    vm.set_method(obj, "tmpdir", 0, |vm, _, _| {
        let p = std::env::temp_dir().to_string_lossy().into_owned();
        Ok(vm.string(p.trim_end_matches('/')))
    })?;

    vm.set_method(obj, "totalmem", 0, |vm, _, _| Ok(vm.number(read_meminfo_bytes("MemTotal:") as f64)))?;
    vm.set_method(obj, "freemem", 0, |vm, _, _| {
        let avail = read_meminfo_bytes("MemAvailable:");
        let free = if avail > 0 { avail } else { read_meminfo_bytes("MemFree:") };
        Ok(vm.number(free as f64))
    })?;
    vm.set_method(obj, "uptime", 0, |vm, _, _| Ok(vm.number(read_uptime_secs())))?;
    vm.set_method(obj, "loadavg", 0, |vm, _, _| {
        let avg = read_loadavg();
        Ok(vm.create_array(&[vm.number(avg[0]), vm.number(avg[1]), vm.number(avg[2])]))
    })?;

    vm.set_method(obj, "availableParallelism", 0, |vm, _, _| {
        let n = std::thread::available_parallelism().map_or(1, |v| v.get());
        Ok(vm.int32(n as i32))
    })?;

    vm.set_method(obj, "cpus", 0, |vm, _, _| {
        let count = std::thread::available_parallelism().map_or(1, |v| v.get());
        let mut cpus = Vec::with_capacity(count);
        for _ in 0..count {
            let cpu = vm.create_object();
            vm.set_str(cpu, "model", std::env::consts::ARCH)?;
            vm.set(cpu, "speed", vm.int32(2400))?;
            let times = vm.create_object();
            vm.set(times, "user", vm.int32(0))?;
            vm.set(times, "nice", vm.int32(0))?;
            vm.set(times, "sys", vm.int32(0))?;
            vm.set(times, "idle", vm.int32(0))?;
            vm.set(times, "irq", vm.int32(0))?;
            vm.set(cpu, "times", times)?;
            cpus.push(cpu);
        }
        Ok(vm.create_array(&cpus))
    })?;

    vm.set_method(obj, "userInfo", 0, |vm, _, _| {
        let info = vm.create_object();
        let user = std::env::var("USER").unwrap_or_else(|_| "unknown".to_string());
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        vm.set_str(info, "username", &user)?;
        vm.set_str(info, "homedir", &get_homedir())?;
        vm.set_str(info, "shell", &shell)?;
        #[cfg(unix)]
        {
            vm.set(info, "uid", vm.int32(unsafe { libc::getuid() as i32 }))?;
            vm.set(info, "gid", vm.int32(unsafe { libc::getgid() as i32 }))?;
        }
        #[cfg(not(unix))]
        {
            vm.set(info, "uid", vm.int32(-1))?;
            vm.set(info, "gid", vm.int32(-1))?;
        }
        Ok(info)
    })?;

    vm.set_method(obj, "networkInterfaces", 0, |vm, _, _| {
        let res = vm.create_object();
        let lo = vm.create_object();
        vm.set_str(lo, "address", "127.0.0.1")?;
        vm.set_str(lo, "netmask", "255.0.0.0")?;
        vm.set_str(lo, "family", "IPv4")?;
        vm.set_str(lo, "mac", "00:00:00:00:00:00")?;
        vm.set(lo, "internal", vm.bool(true))?;
        vm.set_str(lo, "cidr", "127.0.0.1/8")?;
        vm.set(res, "lo", vm.create_array(&[lo]))?;
        Ok(res)
    })?;

    Ok(obj)
}

pub fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

pub fn arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

fn get_homedir() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| "/tmp".to_string())
}

fn get_hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        if rc == 0 {
            let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..len]).into_owned();
        }
    }
    "localhost".to_string()
}

#[cfg(unix)]
fn uname_fields() -> (String, String) {
    use std::ffi::CStr;
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut u) } == 0 {
        let rel = unsafe { CStr::from_ptr(u.release.as_ptr()) }.to_string_lossy().into_owned();
        let ver = unsafe { CStr::from_ptr(u.version.as_ptr()) }.to_string_lossy().into_owned();
        return (rel, ver);
    }
    ("0.0.0".to_string(), "".to_string())
}

#[cfg(not(unix))]
fn uname_fields() -> (String, String) {
    ("0.0.0".to_string(), "".to_string())
}

fn kernel_release() -> String {
    uname_fields().0
}

fn kernel_version() -> String {
    uname_fields().1
}

fn read_meminfo_bytes(prefix: &str) -> u64 {
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix(prefix) {
                let kb: u64 = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                return kb.saturating_mul(1024);
            }
        }
    }
    0
}

fn read_uptime_secs() -> f64 {
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/uptime") {
        if let Some(first) = text.split_whitespace().next() {
            if let Ok(v) = first.parse::<f64>() {
                return v;
            }
        }
    }
    0.0
}

fn read_loadavg() -> [f64; 3] {
    #[cfg(target_os = "linux")]
    if let Ok(text) = std::fs::read_to_string("/proc/loadavg") {
        let mut nums = text
            .split_whitespace()
            .take(3)
            .filter_map(|s| s.parse::<f64>().ok());
        return [
            nums.next().unwrap_or(0.0),
            nums.next().unwrap_or(0.0),
            nums.next().unwrap_or(0.0),
        ];
    }
    [0.0, 0.0, 0.0]
}
