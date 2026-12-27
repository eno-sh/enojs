use anyhow::{Context, Result, anyhow, bail};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const DEFAULT_REPO: &str = "eno-sh/enojs";
const MAX_ARCHIVE_BYTES: usize = 512 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct UpgradeOptions {
    pub version: Option<String>,
    pub edition: Option<String>,
    pub check: bool,
    pub force: bool,
    pub repo: Option<String>,
}

fn validate_repo_slug(repo: &str) -> Result<()> {
    let Some((owner, name)) = repo.split_once('/') else {
        bail!("Invalid GitHub repository slug '{repo}' (expected owner/repo)");
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !valid_part(owner) || !valid_part(name) {
        bail!("Invalid GitHub repository slug '{repo}'");
    }
    Ok(())
}

fn validate_tag(tag: &str) -> Result<()> {
    if tag.is_empty()
        || tag.contains("..")
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        bail!("Invalid release tag '{tag}'");
    }
    Ok(())
}

fn validate_edition(edition: &str) -> Result<()> {
    match edition {
        "go" | "wasm" | "core-ai" | "core-container" | "epic" => Ok(()),
        other => bail!(
            "Unsupported edition '{other}' (expected one of: go, wasm, core-ai, core-container, epic)"
        ),
    }
}

fn current_release_os() -> Result<&'static str> {
    match std::env::consts::OS {
        "linux" => Ok("linux"),
        "macos" => Ok("macos"),
        "windows" => Ok("windows"),
        other => bail!("Unsupported OS for self-upgrade: {other}"),
    }
}

fn current_release_arch() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64"),
        "aarch64" => Ok("aarch64"),
        "riscv64" => Ok("riscv64"),
        "powerpc64" => {
            if cfg!(target_endian = "little") {
                Ok("ppc64le")
            } else {
                bail!("Big-endian powerpc64 is not supported")
            }
        }
        "s390x" => Ok("s390x"),
        "x86" => Ok("x86"),
        other => bail!("Unsupported CPU architecture for self-upgrade: {other}"),
    }
}

async fn https_get_bytes(url: &str, accept: Option<&str>) -> Result<Vec<u8>> {
    if !url.starts_with("https://") {
        bail!("Refusing non-HTTPS upgrade URL: {url}");
    }

    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = Command::new(curl_bin);
    cmd.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--tlsv1.2",
        "--connect-timeout",
        "15",
        "--max-time",
        "300",
        "--user-agent",
        concat!("eno-upgrade/", env!("CARGO_PKG_VERSION")),
    ]);
    if let Some(acc) = accept {
        cmd.args(["-H", &format!("Accept: {acc}")]);
    }
    cmd.arg(url);

    match cmd.output() {
        Ok(out) if out.status.success() => return Ok(out.stdout),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            // On minimal Linux images curl exists or fails clearly; fall back only if executable missing.
            #[cfg(windows)]
            {
                if let Ok(bytes) = powershell_get_bytes(url, accept) {
                    return Ok(bytes);
                }
            }
            bail!("Failed downloading {url}: {stderr}");
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(windows)]
            {
                return powershell_get_bytes(url, accept)
                    .with_context(|| format!("Failed downloading {url} (curl.exe not found)"));
            }
            #[cfg(all(not(windows), feature = "js"))]
            {
                return https_get_bytes_openssl(url, accept).await;
            }
            #[cfg(all(not(windows), not(feature = "js")))]
            {
                bail!("`curl` is required in PATH to download updates ({e})");
            }
        }
        Err(e) => bail!("Failed launching {curl_bin} for {url}: {e}"),
    }
}

#[cfg(all(not(windows), feature = "js"))]
async fn https_get_bytes_openssl(url: &str, accept: Option<&str>) -> Result<Vec<u8>> {
    let mut headers = vec![(
        "User-Agent".to_string(),
        concat!("eno-upgrade/", env!("CARGO_PKG_VERSION")).to_string(),
    )];
    if let Some(acc) = accept {
        headers.push(("Accept".to_string(), acc.to_string()));
    }
    let resp = eno_ext::http_wire::send_http_request(url, "GET", &headers, &[])
        .await
        .map_err(|e| anyhow!("{e}"))?;
    if resp.status >= 400 {
        bail!("HTTP {} fetching {}", resp.status, url);
    }
    let is_gzip = resp.headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-encoding") && v.to_ascii_lowercase().contains("gzip")
    });
    if is_gzip {
        let gz = GzDecoder::new(Cursor::new(&resp.body));
        let mut out = Vec::new();
        gz.take((MAX_ARCHIVE_BYTES + 1) as u64).read_to_end(&mut out)?;
        if out.len() > MAX_ARCHIVE_BYTES {
            bail!("HTTP response exceeded size limit");
        }
        Ok(out)
    } else {
        Ok(resp.body)
    }
}

#[cfg(windows)]
fn powershell_get_bytes(url: &str, accept: Option<&str>) -> Result<Vec<u8>> {
    let tmp = create_unique_temp_dir("eno-ps-dl")?;
    let out_file = tmp.join("payload.bin");
    let escaped_url = url.replace('\'', "''");
    let escaped_out = out_file.to_string_lossy().replace('\'', "''");
    let accept_hdr = accept.unwrap_or("application/octet-stream").replace('\'', "''");
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; \
         [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         Invoke-WebRequest -UseBasicParsing -Uri '{escaped_url}' -Headers @{{'User-Agent'='eno-upgrade';'Accept'='{accept_hdr}'}} -OutFile '{escaped_out}'"
    );
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()?;
    if !status.success() {
        let _ = fs::remove_dir_all(&tmp);
        bail!("PowerShell download failed for {url}");
    }
    let bytes = fs::read(&out_file);
    let _ = fs::remove_dir_all(&tmp);
    Ok(bytes?)
}

fn create_unique_temp_dir(prefix: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64u32 {
        let candidate = base.join(format!("{prefix}-{pid}-{nonce}-{attempt}"));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!("Failed to create temporary directory under {}", base.display())
}

fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file_raw) = parts.next() else {
            continue;
        };
        let file = file_raw.trim().trim_start_matches('*');
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !file.is_empty() {
            map.insert(file.to_string(), hash.to_ascii_lowercase());
        }
    }
    map
}

fn select_asset<'a>(
    sums: &'a HashMap<String, String>,
    ver: &str,
    edition: &str,
    os: &str,
    arch: &str,
) -> Option<&'a str> {
    let candidates: Vec<String> = if os == "windows" {
        vec![
            format!("eno-{ver}-{edition}-windows-{arch}.zip"),
            format!("eno-{ver}-{edition}-experimental-windows-{arch}.zip"),
            format!("eno-{ver}-{edition}-windows-{arch}.exe"),
            format!("eno-{ver}-{edition}-experimental-windows-{arch}.exe"),
        ]
    } else {
        vec![
            format!("eno-{ver}-{edition}-{os}-{arch}.tar.gz"),
            format!("eno-{ver}-{edition}-experimental-{os}-{arch}.tar.gz"),
        ]
    };

    for cand in &candidates {
        if let Some((key, _)) = sums.get_key_value(cand.as_str()) {
            return Some(key.as_str());
        }
    }
    None
}

fn verify_sha256_hex(bytes: &[u8], expected_hex: &str, label: &str) -> Result<()> {
    let actual_hex = hex::encode(Sha256::digest(bytes));
    if actual_hex != expected_hex.to_ascii_lowercase() {
        bail!(
            "SHA256 checksum mismatch for {label}! expected {expected_hex}, got {actual_hex}"
        );
    }
    Ok(())
}

fn sanitize_archive_rel_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let stripped = normalized.trim_start_matches("./");
    if stripped.is_empty() || stripped.starts_with('/') {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(stripped).components() {
        match comp {
            Component::Normal(p) => clean.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn parse_tar_num(field: &[u8]) -> u64 {
    if let Some(&first) = field.first() {
        if (first & 0x80) != 0 {
            let mut val: u64 = (first & 0x7f) as u64;
            for &b in &field[1..] {
                val = val.saturating_mul(256) | (b as u64);
            }
            return val;
        }
    }
    let s = String::from_utf8_lossy(field);
    let trimmed = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    if trimmed.is_empty() {
        0
    } else {
        u64::from_str_radix(trimmed, 8).unwrap_or(0)
    }
}

fn trim_nul_str(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

fn parse_pax_records(data: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut pos = 0;
    while pos < data.len() {
        let rest = &data[pos..];
        let Some(space) = rest.iter().position(|&b| b == b' ') else {
            break;
        };
        let Ok(len_str) = std::str::from_utf8(&rest[..space]) else {
            break;
        };
        let Ok(rec_len) = len_str.parse::<usize>() else {
            break;
        };
        if rec_len <= space + 1 || rec_len > rest.len() {
            break;
        }
        let body = &rest[space + 1..rec_len];
        let record = String::from_utf8_lossy(body);
        let record = record.trim_end_matches('\n');
        if let Some((k, v)) = record.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
        pos += rec_len;
    }
    map
}

fn extract_tar_gz_safely(tgz_bytes: &[u8], dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir)?;
    let mut decoder = GzDecoder::new(Cursor::new(tgz_bytes));
    let mut hdr = [0u8; 512];
    let mut total_bytes: u64 = 0;
    let mut next_long_name: Option<String> = None;
    let mut next_pax: HashMap<String, String> = HashMap::new();

    loop {
        match decoder.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }

        let name_part = trim_nul_str(&hdr[0..100]);
        let prefix_part = trim_nul_str(&hdr[345..500]);
        let mode = parse_tar_num(&hdr[100..108]) as u32;
        let mut size = parse_tar_num(&hdr[124..136]);
        let typeflag = hdr[156];

        let mut full_name = if prefix_part.is_empty() {
            name_part
        } else {
            format!("{prefix_part}/{name_part}")
        };
        if let Some(ln) = next_long_name.take() {
            full_name = ln;
        }
        if let Some(pax_path) = next_pax.get("path") {
            full_name = pax_path.clone();
        }
        if let Some(pax_size) = next_pax.get("size").and_then(|s| s.parse::<u64>().ok()) {
            size = pax_size;
        }

        if size > MAX_ENTRY_BYTES {
            bail!("Archive entry '{full_name}' exceeds maximum size ({size} bytes)");
        }
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| anyhow!("Archive decompressed size overflow"))?;
        if total_bytes > MAX_ARCHIVE_BYTES as u64 {
            bail!("Archive exceeds maximum decompressed size ({MAX_ARCHIVE_BYTES} bytes)");
        }

        let mut content = vec![0u8; size as usize];
        if size > 0 {
            decoder.read_exact(&mut content)?;
            let pad = (512 - (size % 512)) % 512;
            if pad > 0 {
                let mut skip = [0u8; 512];
                decoder.read_exact(&mut skip[..pad as usize])?;
            }
        }

        match typeflag {
            b'x' => {
                next_pax = parse_pax_records(&content);
                continue;
            }
            b'g' => {
                next_pax.clear();
                continue;
            }
            b'L' => {
                next_long_name = Some(trim_nul_str(&content));
                continue;
            }
            b'K' => {
                continue;
            }
            _ => {
                next_pax.clear();
            }
        }

        let Some(rel) = sanitize_archive_rel_path(&full_name) else {
            continue;
        };
        let target_path = dest_dir.join(&rel);

        match typeflag {
            b'5' => {
                fs::create_dir_all(&target_path)?;
            }
            b'1' | b'2' => {
                bail!("Refusing symlink/hardlink entry '{full_name}' in release archive");
            }
            b'0' | 0 => {
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&target_path, &content)?;
                #[cfg(unix)]
                if (mode & 0o111) != 0 {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&target_path, fs::Permissions::from_mode(0o755));
                }
            }
            _ => {}
        }
    }

    Ok(())
}

#[cfg(windows)]
fn extract_windows_zip(zip_path: &Path, stage_dir: &Path) -> Result<()> {
    fs::create_dir_all(stage_dir)?;
    let tar_status = Command::new("tar.exe")
        .arg("-xf")
        .arg(zip_path)
        .arg("-C")
        .arg(stage_dir)
        .status();
    match tar_status {
        Ok(s) if s.success() => return Ok(()),
        _ => {}
    }

    let z = zip_path.to_string_lossy().replace('\'', "''");
    let d = stage_dir.to_string_lossy().replace('\'', "''");
    let ps_status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("Expand-Archive -LiteralPath '{z}' -DestinationPath '{d}' -Force"),
        ])
        .status()?;
    if !ps_status.success() {
        bail!("Failed extracting {}", zip_path.display());
    }
    Ok(())
}

fn copy_dir_recursive_replace(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive_replace(&entry.path(), &target)?;
        } else if file_type.is_file() {
            let tmp = dst.join(format!(
                ".eno-tmp-{}-{}",
                std::process::id(),
                entry.file_name().to_string_lossy()
            ));
            fs::copy(entry.path(), &tmp)?;
            #[cfg(windows)]
            if target.exists() {
                let _ = fs::remove_file(&target);
            }
            fs::rename(&tmp, &target)?;
        }
    }
    Ok(())
}

fn install_staged_release(stage_dir: &Path, current_exe: &Path) -> Result<()> {
    let bin_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Cannot determine directory for {}", current_exe.display()))?;

    let lib_dir = if bin_dir.file_name().and_then(|n| n.to_str()) == Some("bin")
        && bin_dir
            .parent()
            .is_some_and(|p| p.join("lib").join("eno").exists() || p.file_name().and_then(|n| n.to_str()) == Some(".eno"))
    {
        bin_dir.parent().unwrap().join("lib").join("eno")
    } else if stage_dir.join("lib").exists() {
        bin_dir.join("lib")
    } else {
        bin_dir.to_path_buf()
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let staged_bin = stage_dir.join("eno");
        if !staged_bin.is_file() {
            bail!("Release archive did not contain `eno` binary");
        }
        let tmp_bin = bin_dir.join(format!(".eno-upgrade-{}", std::process::id()));
        fs::copy(&staged_bin, &tmp_bin).with_context(|| {
            format!(
                "Cannot write to {} (if installed via .deb/.rpm under /usr/bin, retry with `sudo eno upgrade` or your system package manager)",
                bin_dir.display()
            )
        })?;
        fs::set_permissions(&tmp_bin, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp_bin, current_exe).with_context(|| {
            let _ = fs::remove_file(&tmp_bin);
            format!("Failed replacing {}", current_exe.display())
        })?;

        let enojs_link = bin_dir.join("enojs");
        if current_exe.file_name().and_then(|n| n.to_str()) == Some("eno") && enojs_link.exists() {
            let _ = fs::remove_file(&enojs_link);
            let _ = std::os::unix::fs::symlink("eno", &enojs_link);
        }

        if stage_dir.join("lib").is_dir() {
            copy_dir_recursive_replace(&stage_dir.join("lib"), &lib_dir)?;
        }
        if stage_dir.join("ggml-backends").is_dir() {
            let dst_backends = bin_dir.join("ggml-backends");
            if dst_backends.exists() {
                let _ = fs::remove_dir_all(&dst_backends);
            }
            copy_dir_recursive_replace(&stage_dir.join("ggml-backends"), &dst_backends)?;
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        let staged_exe = stage_dir.join("eno.exe");
        if !staged_exe.is_file() {
            bail!("Release archive did not contain `eno.exe`");
        }
        let old_exe = current_exe.with_extension("exe.old");
        let _ = fs::remove_file(&old_exe);
        fs::rename(current_exe, &old_exe).with_context(|| {
            format!("Cannot replace running executable {}", current_exe.display())
        })?;
        if let Err(e) = fs::copy(&staged_exe, current_exe) {
            let _ = fs::rename(&old_exe, current_exe);
            return Err(e.into());
        }

        let enojs_exe = bin_dir.join("enojs.exe");
        if enojs_exe.exists() {
            let _ = fs::copy(&staged_exe, &enojs_exe);
        }

        for entry in fs::read_dir(stage_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            {
                let dst = bin_dir.join(entry.file_name());
                let _ = fs::copy(&path, &dst);
            }
        }
        if stage_dir.join("ggml-backends").is_dir() {
            let dst_backends = bin_dir.join("ggml-backends");
            if dst_backends.exists() {
                let _ = fs::remove_dir_all(&dst_backends);
            }
            copy_dir_recursive_replace(&stage_dir.join("ggml-backends"), &dst_backends)?;
        }
        let _ = lib_dir;
        Ok(())
    }
}

pub async fn cmd_upgrade(opts: UpgradeOptions) -> Result<()> {
    let repo = opts.repo.as_deref().unwrap_or(DEFAULT_REPO);
    validate_repo_slug(repo)?;

    let current_ver = env!("CARGO_PKG_VERSION");
    let current_edition = option_env!("ENO_EDITION").unwrap_or("go");
    let target_edition = opts.edition.as_deref().unwrap_or(current_edition);
    validate_edition(target_edition)?;

    let os = current_release_os()?;
    let arch = current_release_arch()?;

    let tag = match opts.version.as_deref() {
        None | Some("latest") => {
            let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
            let bytes = https_get_bytes(&api_url, Some("application/vnd.github+json")).await?;
            let v: serde_json::Value = serde_json::from_slice(&bytes)
                .context("Failed parsing GitHub latest release response")?;
            let t = v
                .get("tag_name")
                .and_then(|x| x.as_str())
                .ok_or_else(|| anyhow!("GitHub release JSON missing tag_name"))?
                .to_string();
            validate_tag(&t)?;
            t
        }
        Some(ver) => {
            let t = if ver.starts_with('v') {
                ver.to_string()
            } else {
                format!("v{ver}")
            };
            validate_tag(&t)?;
            t
        }
    };

    let target_ver = tag.trim_start_matches('v');
    let same_target = target_ver == current_ver && target_edition == current_edition;

    let base_url = format!("https://github.com/{repo}/releases/download/{tag}");
    let sums_bytes = https_get_bytes(&format!("{base_url}/SHA256SUMS.txt"), None)
        .await
        .with_context(|| format!("Failed downloading SHA256SUMS.txt for release {tag}"))?;
    let sums_text = String::from_utf8(sums_bytes)
        .context("SHA256SUMS.txt was not valid UTF-8")?;
    let sums = parse_sha256sums(&sums_text);

    let asset_name = select_asset(&sums, target_ver, target_edition, os, arch).ok_or_else(|| {
        anyhow!(
            "No release asset found for edition={target_edition}, os={os}, arch={arch} in {tag}"
        )
    })?;
    let expected_sha = sums
        .get(asset_name)
        .ok_or_else(|| anyhow!("Missing SHA256 checksum for {asset_name}"))?;

    if same_target && !opts.force {
        println!(
            "Eno {current_ver} ({current_edition}) is already up to date ({tag}). Pass --force to reinstall."
        );
        return Ok(());
    }

    if opts.check {
        println!(
            "Update available: eno {current_ver} ({current_edition}) -> {target_ver} ({target_edition}) [{asset_name}]"
        );
        if target_edition != current_edition {
            println!("Run `eno upgrade --version {tag} --edition {target_edition}` to install.");
        } else {
            println!("Run `eno upgrade --version {tag}` to install.");
        }
        return Ok(());
    }

    println!("Downloading https://github.com/{repo}/releases/download/{tag}/{asset_name}...");
    let payload = https_get_bytes(&format!("{base_url}/{asset_name}"), None).await?;
    if payload.len() > MAX_ARCHIVE_BYTES {
        bail!("Downloaded release asset exceeds maximum size limit");
    }
    verify_sha256_hex(&payload, expected_sha, asset_name)?;
    println!("Verified SHA256 ({expected_sha}).");

    let tmp_dir = create_unique_temp_dir("eno-upgrade")?;
    let stage_dir = tmp_dir.join("stage");
    let install_res = (|| -> Result<()> {
        if asset_name.ends_with(".tar.gz") {
            extract_tar_gz_safely(&payload, &stage_dir)?;
        } else if asset_name.ends_with(".zip") {
            #[cfg(windows)]
            {
                let zip_path = tmp_dir.join(asset_name);
                fs::write(&zip_path, &payload)?;
                extract_windows_zip(&zip_path, &stage_dir)?;
            }
            #[cfg(not(windows))]
            {
                bail!("Unexpected .zip asset on non-Windows platform: {asset_name}");
            }
        } else if asset_name.ends_with(".exe") {
            #[cfg(windows)]
            {
                fs::create_dir_all(&stage_dir)?;
                fs::write(stage_dir.join("eno.exe"), &payload)?;
            }
            #[cfg(not(windows))]
            {
                bail!("Unexpected .exe asset on non-Windows platform: {asset_name}");
            }
        } else {
            bail!("Unsupported archive format: {asset_name}");
        }

        let current_exe = std::env::current_exe()
            .context("Failed locating current executable path for upgrade")?;
        install_staged_release(&stage_dir, &current_exe)?;
        println!(
            "Upgraded Eno: {current_ver} ({current_edition}) -> {target_ver} ({target_edition}) at {}",
            current_exe.display()
        );
        println!("Website: https://eno.js.org");
        Ok(())
    })();

    let _ = fs::remove_dir_all(&tmp_dir);
    install_res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sha256sums_and_selects_expected_asset() {
        let txt = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  eno-0.2.0-go-linux-x86_64.tar.gz\n\
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  eno-0.2.0-wasm-experimental-windows-x86_64.zip\n";
        let sums = parse_sha256sums(txt);
        assert_eq!(
            select_asset(&sums, "0.2.0", "go", "linux", "x86_64"),
            Some("eno-0.2.0-go-linux-x86_64.tar.gz")
        );
        assert_eq!(
            select_asset(&sums, "0.2.0", "wasm", "windows", "x86_64"),
            Some("eno-0.2.0-wasm-experimental-windows-x86_64.zip")
        );
        assert_eq!(select_asset(&sums, "0.2.0", "epic", "macos", "aarch64"), None);
    }

    #[test]
    fn rejects_repo_tag_and_path_traversal() {
        assert!(validate_repo_slug("eno-sh/enojs").is_ok());
        assert!(validate_repo_slug("../evil").is_err());
        assert!(validate_repo_slug("eno-sh/enojs/extra").is_err());
        assert!(validate_tag("v0.2.0").is_ok());
        assert!(validate_tag("v0.2.0/../evil").is_err());
        assert!(sanitize_archive_rel_path("../etc/passwd").is_none());
        assert!(sanitize_archive_rel_path("/usr/bin/eno").is_none());
        assert_eq!(sanitize_archive_rel_path("./eno"), Some(PathBuf::from("eno")));
    }
}
