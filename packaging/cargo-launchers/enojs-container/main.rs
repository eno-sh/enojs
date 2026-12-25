// Embed the verified Unix launcher. No runtime downloads happen at compile time.
#[cfg(unix)]
fn main() {
    use std::env;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    if env::var_os("ENO_EDITION").is_none() {
        if let Some(edition) = Some("core-container") {
            env::set_var("ENO_EDITION", edition);
        }
    }

    let err = Command::new("/bin/sh")
        .args(["-c", include_str!("eno.sh"), "eno"])
        .args(std::env::args_os().skip(1))
        .exec();
    eprintln!("eno: could not start /bin/sh: {err}");
    std::process::exit(1);
}

#[cfg(windows)]
const RUNTIME_VERSION: &str = "0.1.0";
#[cfg(windows)]
const RELEASE_URL: &str = "https://github.com/eno-sh/enojs/releases/tag/v0.1.0";
#[cfg(windows)]
const WINDOWS_ARCHIVE: &str = "eno-0.1.0-wasm-experimental-windows-x86_64.exe";
#[cfg(windows)]
const WINDOWS_SHA256: &str = "cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96";
#[cfg(windows)]
const WINDOWS_URL: &str = "https://github.com/eno-sh/enojs/releases/download/v0.1.0/eno-0.1.0-wasm-experimental-windows-x86_64.exe";

#[cfg(windows)]
fn main() {
    use std::env;
    use std::path::PathBuf;
    use std::process::{self, Command};

    if env::var_os("ENO_EDITION").is_none() {
        if let Some(edition) = Some("core-container") {
            env::set_var("ENO_EDITION", edition);
        }
    }

    let arch = env::consts::ARCH;
    if arch != "x86_64" {
        eprintln!(
            "eno: Eno v{RUNTIME_VERSION} has no launcher for windows-{arch} yet. Other platforms are coming soon. See {RELEASE_URL}"
        );
        process::exit(1);
    }

    let raw_edition = env::var("ENO_EDITION").unwrap_or_else(|_| "auto".to_string());
    let edition = raw_edition.to_ascii_lowercase();
    match edition.as_str() {
        "auto" | "wasm" | "core" | "go" => {}
        "core" | "core-ai" | "core-container" | "epic" | "go" => {
            eprintln!(
                "eno: Eno v{RUNTIME_VERSION} has no '{edition}' edition for windows-x86_64. Available editions: wasm. See {RELEASE_URL}"
            );
            process::exit(1);
        }
        _ => {
            eprintln!("eno: Unknown ENO_EDITION '{raw_edition}' (expected: wasm on Windows x64)");
            process::exit(1);
        }
    }

    let base = match env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    {
        Some(path) => path.join("eno-sh"),
        None => {
            eprintln!("eno: LOCALAPPDATA or USERPROFILE must be set");
            process::exit(1);
        }
    };
    let target = base.join(WINDOWS_SHA256).join("eno.exe");
    if !target.is_file() {
        if let Err(err) = download_windows_binary(&target) {
            eprintln!("eno: {err}");
            process::exit(1);
        }
    }

    let status = match Command::new(&target).args(env::args_os().skip(1)).status() {
        Ok(status) => status,
        Err(err) => {
            eprintln!("eno: could not start {}: {err}", target.display());
            process::exit(1);
        }
    };
    process::exit(status.code().unwrap_or(1));
}

#[cfg(windows)]
fn download_windows_binary(target: &std::path::Path) -> Result<(), String> {
    use std::fs;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    let dir = target
        .parent()
        .ok_or_else(|| "invalid cache path".to_string())?;
    fs::create_dir_all(dir)
        .map_err(|err| format!("could not create cache directory {}: {err}", dir.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".download-{}-{stamp}", std::process::id()));
    let script = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$tmp = $env:ENO_LAUNCHER_TMP
$target = $env:ENO_LAUNCHER_TARGET
try {
    Write-Host ("eno: fetching " + $env:ENO_LAUNCHER_ARCHIVE + " from eno-sh/enojs")
    Invoke-WebRequest -Uri $env:ENO_LAUNCHER_URL -OutFile $tmp -UseBasicParsing
    $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath $tmp).Hash.ToLowerInvariant()
    if ($sum -ne $env:ENO_LAUNCHER_SHA256.ToLowerInvariant()) {
        throw ("SHA-256 mismatch for " + $env:ENO_LAUNCHER_ARCHIVE + ": expected " + $env:ENO_LAUNCHER_SHA256 + ", got " + $sum)
    }
    if (Test-Path -LiteralPath $target) {
        Remove-Item -Force -LiteralPath $tmp
    } else {
        Move-Item -Force -LiteralPath $tmp -Destination $target
    }
} catch {
    if (Test-Path -LiteralPath $tmp) { Remove-Item -Force -LiteralPath $tmp -ErrorAction SilentlyContinue }
    throw
}
"#;
    let status = Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "Invoke-Expression $env:ENO_LAUNCHER_SCRIPT",
        ])
        .env("ENO_LAUNCHER_SCRIPT", script)
        .env("ENO_LAUNCHER_URL", WINDOWS_URL)
        .env("ENO_LAUNCHER_SHA256", WINDOWS_SHA256)
        .env("ENO_LAUNCHER_ARCHIVE", WINDOWS_ARCHIVE)
        .env("ENO_LAUNCHER_TMP", &tmp)
        .env("ENO_LAUNCHER_TARGET", target)
        .status()
        .map_err(|err| format!("could not run PowerShell: {err}"))?;
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "download or SHA-256 verification failed for {WINDOWS_ARCHIVE}"
        ));
    }
    if !target.is_file() {
        let _ = fs::remove_file(&tmp);
        return Err(format!("download did not produce {}", target.display()));
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
compile_error!("This Eno.js launcher requires Linux, macOS or Windows x64; other operating systems are coming soon.");
