use crate::ssh_api::spawn_api_promise;
use crate::tls_api::ensure_rustls_ring_provider;
use eno_ext::host::runtime_host;
use eno_js::{ErrorKind, JsValue, JsVm, ValueKind};
use kiri_image::{Client as RegistryClient, Image, Platform, Reference, Store, archive};
use serde_json::{Value as JsonValue, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

#[derive(Clone, Debug)]
enum EngineTarget {
    Unix(PathBuf),
    Tcp { host: String, port: u16 },
}

fn default_host_platform() -> Platform {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    Platform {
        os: "linux".to_string(),
        architecture: arch.to_string(),
    }
}

fn detect_socket_target() -> Option<EngineTarget> {
    for env_var in ["ENO_CONTAINER_HOST", "DOCKER_HOST"] {
        if let Ok(val) = std::env::var(env_var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                if let Ok(t) = parse_engine_target(trimmed) {
                    return Some(t);
                }
            }
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        candidates.push(h.join(".kiri/run/docker.sock"));
        candidates.push(h.join(".orbstack/run/docker.sock"));
        candidates.push(h.join(".docker/run/docker.sock"));
        candidates.push(h.join(".docker/desktop/docker.sock"));
    }
    candidates.push(PathBuf::from("/run/kiri/docker.sock"));
    candidates.push(PathBuf::from("/var/run/docker.sock"));
    candidates.push(PathBuf::from("/run/docker.sock"));
    if let Ok(uid) = std::env::var("XDG_RUNTIME_DIR") {
        candidates.push(PathBuf::from(&uid).join("kiri/docker.sock"));
        candidates.push(PathBuf::from(&uid).join("podman/podman.sock"));
        candidates.push(PathBuf::from(&uid).join("docker.sock"));
    }
    for p in candidates {
        if p.exists() {
            return Some(EngineTarget::Unix(p));
        }
    }
    None
}

fn parse_engine_target(raw: &str) -> Result<EngineTarget, String> {
    let s = raw.trim();
    if let Some(p) = s.strip_prefix("unix://") {
        return Ok(EngineTarget::Unix(PathBuf::from(p)));
    }
    if let Some(rest) = s.strip_prefix("tcp://").or_else(|| s.strip_prefix("http://")) {
        let authority = rest.split('/').next().unwrap_or(rest);
        let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
            let port = p
                .parse::<u16>()
                .map_err(|_| format!("Invalid container TCP port in '{s}'"))?;
            (h.to_string(), port)
        } else {
            (authority.to_string(), 2375)
        };
        return Ok(EngineTarget::Tcp { host, port });
    }
    if s.starts_with('/') || s.starts_with('.') {
        return Ok(EngineTarget::Unix(PathBuf::from(s)));
    }
    Err(format!(
        "Unsupported container endpoint '{s}' (expected unix:///path.sock or tcp://host:port)"
    ))
}

fn resolve_target(override_target: Option<&EngineTarget>) -> Result<EngineTarget, String> {
    if let Some(t) = override_target {
        return Ok(t.clone());
    }
    detect_socket_target().ok_or_else(|| {
        "No Kiri or Docker socket found (checked ~/.kiri/run/docker.sock, /run/kiri/docker.sock, /var/run/docker.sock, DOCKER_HOST)".to_string()
    })
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn send_http_over_stream<S>(
    mut stream: S,
    method: &str,
    path: &str,
    host_hdr: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let body_bytes = body.unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_hdr}\r\nUser-Agent: eno-container/0.1\r\nAccept: */*\r\nConnection: close\r\n"
    );
    if !body_bytes.is_empty() || matches!(method, "POST" | "PUT") {
        let ct = content_type.unwrap_or("application/json");
        req.push_str(&format!("Content-Type: {ct}\r\n"));
        req.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("Container socket write failed: {e}"))?;
    if !body_bytes.is_empty() {
        stream
            .write_all(body_bytes)
            .await
            .map_err(|e| format!("Container socket body write failed: {e}"))?;
    }
    let _ = stream.flush().await;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .map_err(|e| format!("Container socket read failed: {e}"))?;

    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Malformed HTTP response from container daemon".to_string())?;
    let head_str = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);

    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    let raw_body = &raw[header_end + 4..];
    let decoded = if is_chunked {
        decode_chunked_body(raw_body)?
    } else {
        raw_body.to_vec()
    };
    Ok((status, decoded))
}

fn decode_chunked_body(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = String::from_utf8_lossy(&data[..pos]);
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex_part, 16)
            .map_err(|_| format!("Invalid chunked HTTP length '{hex_part}'"))?;
        data = &data[pos + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            out.extend_from_slice(data);
            break;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(out)
}

async fn engine_request(
    target: &EngineTarget,
    method: &str,
    path: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), String> {
    match target {
        EngineTarget::Unix(sock) => {
            #[cfg(unix)]
            {
                let stream = UnixStream::connect(sock)
                    .await
                    .map_err(|e| format!("Failed connecting to container socket '{}': {e}", sock.display()))?;
                send_http_over_stream(stream, method, path, "localhost", content_type, body).await
            }
            #[cfg(not(unix))]
            {
                Err(format!(
                    "Unix container sockets ('{}') are not supported on this OS; configure tcp:// or ENO_CONTAINER_HOST",
                    sock.display()
                ))
            }
        }
        EngineTarget::Tcp { host, port } => {
            let stream = TcpStream::connect((host.as_str(), *port))
                .await
                .map_err(|e| format!("Failed connecting to container daemon {host}:{port}: {e}"))?;
            let host_hdr = format!("{host}:{port}");
            send_http_over_stream(stream, method, path, &host_hdr, content_type, body).await
        }
    }
}

async fn engine_json(
    target: &EngineTarget,
    method: &str,
    path: &str,
    body: Option<&JsonValue>,
) -> Result<JsonValue, String> {
    let body_vec = body.map(|v| serde_json::to_vec(v).unwrap_or_default());
    let (status, bytes) =
        engine_request(target, method, path, Some("application/json"), body_vec.as_deref()).await?;
    if status >= 400 {
        let msg = if let Ok(v) = serde_json::from_slice::<JsonValue>(&bytes) {
            v.get("message")
                .and_then(|m| m.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned())
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        return Err(format!("Container API {method} {path} returned HTTP {status}: {msg}"));
    }
    if bytes.is_empty() {
        return Ok(JsonValue::Null);
    }
    serde_json::from_slice(&bytes).or_else(|_| {
        Ok(JsonValue::String(
            String::from_utf8_lossy(&bytes).into_owned(),
        ))
    })
}

/// Demuxes Docker's 8-byte multiplexed stdout/stderr framing when present,
/// or returns raw UTF-8 when attached with `Tty: true`.
fn demux_docker_stream(bytes: &[u8]) -> (String, String, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut pos = 0usize;
    let mut framed = false;
    while pos + 8 <= bytes.len() {
        let stream_type = bytes[pos];
        if !matches!(stream_type, 0 | 1 | 2) || bytes[pos + 1..pos + 4] != [0, 0, 0] {
            break;
        }
        let len = u32::from_be_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
            as usize;
        if pos + 8 + len > bytes.len() {
            break;
        }
        framed = true;
        let slice = &bytes[pos + 8..pos + 8 + len];
        if stream_type == 2 {
            stderr.extend_from_slice(slice);
        } else {
            stdout.extend_from_slice(slice);
        }
        pos += 8 + len;
    }
    if !framed || pos == 0 {
        let raw = String::from_utf8_lossy(bytes).into_owned();
        return (raw.clone(), String::new(), raw);
    }
    if pos < bytes.len() {
        stdout.extend_from_slice(&bytes[pos..]);
    }
    let out_s = String::from_utf8_lossy(&stdout).into_owned();
    let err_s = String::from_utf8_lossy(&stderr).into_owned();
    let combined = if err_s.is_empty() {
        out_s.clone()
    } else if out_s.is_empty() {
        err_s.clone()
    } else {
        format!("{out_s}{err_s}")
    };
    (out_s, err_s, combined)
}

fn reference_to_json(r: &Reference) -> JsonValue {
    json!({
        "registry": r.registry,
        "repository": r.repository,
        "reference": r.reference,
        "short": r.short(),
        "apiHost": r.api_host(),
        "apiBase": r.api_base(),
        "isDigest": r.is_digest(),
    })
}

fn image_to_json(img: &Image) -> JsonValue {
    json!({
        "name": img.name,
        "repo": img.repo(),
        "repoDigest": img.repo_digest(),
        "digest": img.digest,
        "indexDigest": img.index_digest,
        "configDigest": img.config_digest,
        "size": img.size,
        "platform": img.platform,
        "created": img.created,
        "pulledAt": img.pulled_at,
        "mirror": img.mirror,
        "config": {
            "env": img.config.env,
            "entrypoint": img.config.entrypoint,
            "cmd": img.config.cmd,
            "workingDir": img.config.working_dir,
            "user": img.config.user,
        },
        "layers": img.layers.iter().map(|l| json!({
            "digest": l.digest,
            "size": l.size,
            "mediaType": l.media_type,
            "diffId": l.diff_id,
            "unpackedBytes": l.unpacked_bytes,
        })).collect::<Vec<_>>(),
    })
}

fn js_to_json(vm: &JsVm, val: JsValue) -> Result<JsonValue, JsValue> {
    if val.is_undefined() || val.is_null() {
        return Ok(JsonValue::Null);
    }
    let s = vm.to_utf8(vm.json_stringify(val, vm.undefined(), vm.undefined())?)?;
    serde_json::from_str(&s)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("JSON conversion failed: {e}"), None))
}

fn json_to_js(vm: &JsVm, val: &JsonValue) -> Result<JsValue, JsValue> {
    if val.is_null() {
        return Ok(vm.null());
    }
    vm.json_parse(&val.to_string())
}

fn extract_string_array(vm: &JsVm, val: JsValue) -> Result<Vec<String>, JsValue> {
    if val.is_nullish() {
        return Ok(Vec::new());
    }
    if val.is_string() {
        return Ok(vec![vm.to_utf8(val)?]);
    }
    if val.kind() != ValueKind::Array {
        return vm.throw_type_error("Expected string or array of strings");
    }
    let len = vm.array_len(val).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        out.push(vm.to_utf8(vm.get_index(val, i as u32)?)?);
    }
    Ok(out)
}

fn default_kiri_store_root() -> PathBuf {
    Store::default_root()
        .or_else(|_| Store::os_default_root())
        .unwrap_or_else(|_| std::env::temp_dir().join("eno-container-store"))
}

fn build_store_object(vm: &JsVm, store: Arc<Store>) -> Result<JsValue, JsValue> {
    let obj = vm.create_object();
    vm.set_str(obj, "root", &store.root().to_string_lossy())?;

    let s_imgs = store.clone();
    vm.set_method(obj, "images", 0, move |vm, _, _| {
        let imgs = s_imgs
            .images()
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store images failed: {e}"), None))?;
        let arr = JsonValue::Array(imgs.iter().map(image_to_json).collect());
        json_to_js(vm, &arr)
    })?;

    let s_find = store.clone();
    vm.set_method(obj, "find", 1, move |vm, _, args| {
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let found = s_find
            .find(&name)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store find failed: {e}"), None))?;
        match found {
            Some(img) => json_to_js(vm, &image_to_json(&img)),
            None => Ok(vm.null()),
        }
    })?;

    let s_pull = store.clone();
    vm.set_method(obj, "pull", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let ref_str = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let plat_opt = opts
            .is_object_like()
            .then(|| vm.get(opts, "platform").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let st = s_pull.clone();
        spawn_api_promise(vm, &host, async move {
            ensure_rustls_ring_provider();
            let reference = Reference::parse(&ref_str)
                .map_err(|e| format!("Invalid image reference '{ref_str}': {e}"))?;
            let platform = match plat_opt {
                Some(p) => Platform::parse(&p)
                    .ok_or_else(|| format!("Invalid platform '{p}'"))?,
                None => default_host_platform(),
            };
            let img = tokio::task::spawn_blocking(move || {
                let client = RegistryClient::new();
                client
                    .pull(&st, &reference, &platform, &|_| {})
                    .map_err(|e| format!("Container registry pull failed: {e}"))
            })
            .await
            .map_err(|e| format!("Container pull task panicked: {e}"))??;
            let j = image_to_json(&img);
            Ok(move |vm: &JsVm| json_to_js(vm, &j))
        })
    })?;

    let s_tag = store.clone();
    vm.set_method(obj, "tag", 2, move |vm, _, args| {
        let src = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let dst = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let img = s_tag
            .find(&src)
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?
            .ok_or_else(|| vm.create_error(ErrorKind::Error, &format!("Image not found in store: {src}"), None))?;
        let tagged = img.tagged(dst);
        s_tag
            .put_image(tagged.clone())
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store tag failed: {e}"), None))?;
        json_to_js(vm, &image_to_json(&tagged))
    })?;

    let s_rm = store.clone();
    vm.set_method(obj, "remove", 1, move |vm, _, args| {
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let removed = s_rm
            .remove_image(&name)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store remove failed: {e}"), None))?;
        Ok(vm.bool(removed.is_some()))
    })?;

    let s_load = store.clone();
    vm.set_method(obj, "loadTar", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let tar_path = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let st = s_load.clone();
        spawn_api_promise(vm, &host, async move {
            let loaded = tokio::task::spawn_blocking(move || {
                let f = std::fs::File::open(&tar_path)
                    .map_err(|e| format!("Failed opening tar '{tar_path}': {e}"))?;
                archive::load(&st, f).map_err(|e| format!("Container archive::load failed: {e}"))
            })
            .await
            .map_err(|e| format!("Container loadTar task failed: {e}"))??;
            let arr = JsonValue::Array(loaded.iter().map(image_to_json).collect());
            Ok(move |vm: &JsVm| json_to_js(vm, &arr))
        })
    })?;

    let s_save = store.clone();
    vm.set_method(obj, "saveTar", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let names = extract_string_array(vm, args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let tar_path = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let st = s_save.clone();
        spawn_api_promise(vm, &host, async move {
            tokio::task::spawn_blocking(move || {
                let mut imgs = Vec::with_capacity(names.len());
                for n in &names {
                    let img = st
                        .find(n)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("Image not found in store: {n}"))?;
                    imgs.push(img);
                }
                let f = std::fs::File::create(&tar_path)
                    .map_err(|e| format!("Failed creating tar '{tar_path}': {e}"))?;
                archive::save(&st, &imgs, f).map_err(|e| format!("Container archive::save failed: {e}"))
            })
            .await
            .map_err(|e| format!("Container saveTar task failed: {e}"))??;
            Ok(|vm: &JsVm| Ok(vm.undefined()))
        })
    })?;

    let s_check = store.clone();
    vm.set_method(obj, "check", 0, move |vm, _, _| {
        let errs = s_check
            .check()
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store check failed: {e}"), None))?;
        let arr = JsonValue::Array(errs.into_iter().map(JsonValue::String).collect());
        json_to_js(vm, &arr)
    })?;

    let s_prune = store;
    vm.set_method(obj, "prune", 0, move |vm, _, _| {
        let imgs = s_prune
            .images()
            .map_err(|e| vm.create_error(ErrorKind::Error, &e.to_string(), None))?;
        let mut keep: Vec<String> = Vec::new();
        for img in &imgs {
            for d in img.referenced_digests() {
                keep.push(d.to_string());
            }
        }
        let (count, bytes) = s_prune
            .prune_unreferenced_blobs(&keep)
            .map_err(|e| vm.create_error(ErrorKind::Error, &format!("Container store prune failed: {e}"), None))?;
        let out = vm.create_object();
        vm.set(out, "blobsDeleted", vm.number(count as f64))?;
        vm.set(out, "bytesReclaimed", vm.number(bytes as f64))?;
        Ok(out)
    })?;

    Ok(obj)
}

fn find_container_cli() -> Option<String> {
    for bin in ["kiri", "docker", "podman"] {
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(bin);
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

async fn run_cli_command(args: Vec<String>, cwd: Option<PathBuf>) -> Result<JsonValue, String> {
    let bin = find_container_cli()
        .ok_or_else(|| "Neither 'kiri', 'docker', nor 'podman' CLI binary found on PATH".to_string())?;
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.args(&args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .await
        .map_err(|e| format!("Failed spawning '{bin}': {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok(json!({
        "ok": out.status.success(),
        "exitCode": code,
        "stdout": stdout,
        "stderr": stderr,
        "cli": bin,
    }))
}

fn get_opt_prop(vm: &JsVm, obj: JsValue, keys: &[&str]) -> Option<JsValue> {
    if !obj.is_object_like() {
        return None;
    }
    for k in keys {
        if let Ok(v) = vm.get(obj, k) {
            if !v.is_nullish() {
                return Some(v);
            }
        }
    }
    None
}

fn build_create_payload(vm: &JsVm, opts: JsValue) -> Result<(Option<String>, JsonValue), JsValue> {
    let image = get_opt_prop(vm, opts, &["image", "Image"])
        .map(|v| vm.to_utf8(v))
        .transpose()?
        .ok_or_else(|| vm.create_error(ErrorKind::TypeError, "Container options require 'image'", None))?;
    let name = get_opt_prop(vm, opts, &["name"])
        .map(|v| vm.to_utf8(v))
        .transpose()?;

    let mut payload = json!({ "Image": image });
    let map = payload.as_object_mut().unwrap();

    if let Some(cmd_v) = get_opt_prop(vm, opts, &["cmd", "Cmd"]) {
        map.insert("Cmd".into(), json!(extract_string_array(vm, cmd_v)?));
    }
    if let Some(ep_v) = get_opt_prop(vm, opts, &["entrypoint", "Entrypoint"]) {
        map.insert("Entrypoint".into(), json!(extract_string_array(vm, ep_v)?));
    }
    if let Some(env_v) = get_opt_prop(vm, opts, &["env", "Env"]) {
        if env_v.kind() == ValueKind::Array {
            map.insert("Env".into(), json!(extract_string_array(vm, env_v)?));
        } else if env_v.is_object_like() {
            let mut env_arr = Vec::new();
            for k in vm.keys(env_v)? {
                let v = vm.get(env_v, &k)?;
                if !v.is_undefined() {
                    env_arr.push(format!("{k}={}", vm.to_utf8(v)?));
                }
            }
            map.insert("Env".into(), json!(env_arr));
        }
    }
    if let Some(wd) = get_opt_prop(vm, opts, &["workingDir", "WorkingDir"]) {
        map.insert("WorkingDir".into(), JsonValue::String(vm.to_utf8(wd)?));
    }
    if let Some(u) = get_opt_prop(vm, opts, &["user", "User"]) {
        map.insert("User".into(), JsonValue::String(vm.to_utf8(u)?));
    }
    if let Some(lbl) = get_opt_prop(vm, opts, &["labels", "Labels"]) {
        if lbl.is_object_like() {
            map.insert("Labels".into(), js_to_json(vm, lbl)?);
        }
    }
    if vm.get(opts, "tty").ok().is_some_and(|v| v.to_bool()) {
        map.insert("Tty".into(), JsonValue::Bool(true));
    }
    if vm.get(opts, "openStdin").ok().is_some_and(|v| v.to_bool()) {
        map.insert("OpenStdin".into(), JsonValue::Bool(true));
    }

    let mut host_cfg = if let Some(hc) = get_opt_prop(vm, opts, &["hostConfig", "HostConfig"]) {
        if hc.is_object_like() {
            js_to_json(vm, hc)?
        } else {
            json!({})
        }
    } else {
        json!({})
    };
    let hc_map = host_cfg.as_object_mut().unwrap();

    if let Some(binds) = get_opt_prop(vm, opts, &["binds", "volumes"]) {
        if binds.kind() == ValueKind::Array {
            hc_map.insert("Binds".into(), json!(extract_string_array(vm, binds)?));
        }
    }
    if let Some(net) = get_opt_prop(vm, opts, &["networkMode", "network"]) {
        hc_map.insert("NetworkMode".into(), JsonValue::String(vm.to_utf8(net)?));
    }
    if vm.get(opts, "autoRemove").ok().is_some_and(|v| v.to_bool()) {
        hc_map.insert("AutoRemove".into(), JsonValue::Bool(true));
    }
    if vm.get(opts, "privileged").ok().is_some_and(|v| v.to_bool()) {
        hc_map.insert("Privileged".into(), JsonValue::Bool(true));
    }
    if let Ok(mem) = vm.get(opts, "memory") {
        if let Some(n) = mem.as_f64() {
            hc_map.insert("Memory".into(), json!(n as i64));
        }
    }
    if let Ok(ports) = vm.get(opts, "ports") {
        if ports.is_object_like() {
            let mut exposed = serde_json::Map::new();
            let mut port_bindings = serde_json::Map::new();
            for container_port in vm.keys(ports)? {
                let key = if container_port.contains('/') {
                    container_port.clone()
                } else {
                    format!("{container_port}/tcp")
                };
                exposed.insert(key.clone(), json!({}));
                let host_val = vm.get(ports, &container_port)?;
                let hp = if let Some(n) = host_val.as_f64() {
                    (n as u16).to_string()
                } else {
                    vm.to_utf8(host_val)?
                };
                port_bindings.insert(key, json!([{ "HostPort": hp }]));
            }
            map.insert("ExposedPorts".into(), JsonValue::Object(exposed));
            hc_map.insert("PortBindings".into(), JsonValue::Object(port_bindings));
        }
    }
    if !hc_map.is_empty() {
        map.insert("HostConfig".into(), host_cfg);
    }

    Ok((name, payload))
}

fn attach_client_methods(
    vm: &JsVm,
    target_obj: JsValue,
    bound_target: Option<EngineTarget>,
) -> Result<(), JsValue> {
    // System: ping(), version(), info(), df(), prune()
    let t_ping = bound_target.clone();
    vm.set_method(target_obj, "ping", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_ping.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let (status, body) = engine_request(&target, "GET", "/_ping", None, None).await?;
            let text = String::from_utf8_lossy(&body).trim().to_string();
            let ok = status < 400;
            Ok(move |vm: &JsVm| {
                let o = vm.create_object();
                vm.set(o, "ok", vm.bool(ok))?;
                vm.set(o, "status", vm.number(f64::from(status)))?;
                vm.set_str(o, "body", &text)?;
                Ok(o)
            })
        })
    })?;

    for (js_name, api_path) in [
        ("version", "/version"),
        ("info", "/info"),
        ("df", "/system/df"),
    ] {
        let t_sys = bound_target.clone();
        let path_owned = api_path.to_string();
        vm.set_method(target_obj, js_name, 0, move |vm, _, _| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let t = t_sys.clone();
            let p = path_owned.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let val = engine_json(&target, "GET", &p, None).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    // createContainer(opts) / create(opts)
    for m_name in ["createContainer", "create"] {
        let t_create = bound_target.clone();
        vm.set_method(target_obj, m_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
            if !opts.is_object_like() {
                return vm.throw_type_error("createContainer requires an options object");
            }
            let (name, payload) = build_create_payload(vm, opts)?;
            let t = t_create.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let path = match name {
                    Some(n) => format!("/containers/create?name={}", url_encode_component(&n)),
                    None => "/containers/create".to_string(),
                };
                let val = engine_json(&target, "POST", &path, Some(&payload)).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    // run(imageOrOpts, cmd?, opts?)
    let t_run = bound_target.clone();
    vm.set_method(target_obj, "run", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let first = args.first().copied().unwrap_or_else(JsValue::undefined);
        let (name, payload, detach) = if first.is_string() {
            let image = vm.to_utf8(first)?;
            let cmd_arg = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            let third = args.get(2).copied().unwrap_or_else(JsValue::undefined);
            let opts_obj = if third.is_object_like() {
                third
            } else if cmd_arg.is_object_like() && cmd_arg.kind() != ValueKind::Array {
                cmd_arg
            } else {
                vm.create_object()
            };
            if opts_obj.is_object_like() && !vm.get(opts_obj, "image").is_ok_and(|v| !v.is_nullish()) {
                vm.set_str(opts_obj, "image", &image)?;
            }
            if cmd_arg.kind() == ValueKind::Array || cmd_arg.is_string() {
                vm.set(opts_obj, "cmd", cmd_arg)?;
            }
            let det = opts_obj
                .is_object_like()
                .then(|| vm.get(opts_obj, "detach").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let (n, p) = build_create_payload(vm, opts_obj)?;
            (n, p, det)
        } else if first.is_object_like() {
            let det = first
                .is_object_like()
                .then(|| vm.get(first, "detach").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let (n, p) = build_create_payload(vm, first)?;
            (n, p, det)
        } else {
            return vm.throw_type_error("run requires an image string or options object");
        };

        let t = t_run.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let path = match name {
                Some(ref n) => format!("/containers/create?name={}", url_encode_component(n)),
                None => "/containers/create".to_string(),
            };
            let created = match engine_json(&target, "POST", &path, Some(&payload)).await {
                Ok(v) => v,
                Err(err) if err.contains("HTTP 404") => {
                    let img_ref = payload
                        .get("Image")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let pull_path = format!(
                        "/images/create?fromImage={}",
                        url_encode_component(&img_ref)
                    );
                    let _ = engine_request(&target, "POST", &pull_path, None, None).await?;
                    engine_json(&target, "POST", &path, Some(&payload)).await?
                }
                Err(err) => return Err(err),
            };
            let id = created
                .get("Id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Container create response missing Id".to_string())?
                .to_string();
            let _ = engine_json(
                &target,
                "POST",
                &format!("/containers/{}/start", url_encode_component(&id)),
                None,
            )
            .await?;
            let out = if detach {
                json!({ "id": id, "Id": id, "detached": true })
            } else {
                let wait_res = engine_json(
                    &target,
                    "POST",
                    &format!("/containers/{}/wait", url_encode_component(&id)),
                    None,
                )
                .await?;
                let (_, log_bytes) = engine_request(
                    &target,
                    "GET",
                    &format!(
                        "/containers/{}/logs?stdout=true&stderr=true",
                        url_encode_component(&id)
                    ),
                    None,
                    None,
                )
                .await?;
                let (stdout, stderr, output) = demux_docker_stream(&log_bytes);
                let exit_code = wait_res
                    .get("StatusCode")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                json!({
                    "id": id,
                    "Id": id,
                    "exitCode": exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "output": output,
                })
            };
            Ok(move |vm: &JsVm| json_to_js(vm, &out))
        })
    })?;

    // list(opts?) / ps(opts?)
    for m_name in ["list", "ps"] {
        let t_ps = bound_target.clone();
        vm.set_method(target_obj, m_name, 0, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let opts = args.first().copied().unwrap_or_else(JsValue::undefined);
            let all = opts
                .is_object_like()
                .then(|| vm.get(opts, "all").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let limit = opts
                .is_object_like()
                .then(|| vm.get(opts, "limit").ok().and_then(|v| v.as_f64()))
                .flatten()
                .map(|n| n as u64);
            let t = t_ps.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let mut path = format!("/containers/json?all={all}");
                if let Some(l) = limit {
                    path.push_str(&format!("&limit={l}"));
                }
                let val = engine_json(&target, "GET", &path, None).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    // Simple container ID lifecycle methods
    for (m_name, http_method, suffix) in [
        ("inspect", "GET", "/json"),
        ("start", "POST", "/start"),
        ("pause", "POST", "/pause"),
        ("unpause", "POST", "/unpause"),
        ("wait", "POST", "/wait"),
        ("stats", "GET", "/stats?stream=false"),
    ] {
        let t_m = bound_target.clone();
        let hm = http_method.to_string();
        let sfx = suffix.to_string();
        vm.set_method(target_obj, m_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let t = t_m.clone();
            let hm = hm.clone();
            let sfx = sfx.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let path = format!("/containers/{}{sfx}", url_encode_component(&id));
                let val = engine_json(&target, &hm, &path, None).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    for m_name in ["stop", "restart"] {
        let t_sr = bound_target.clone();
        let op = m_name.to_string();
        vm.set_method(target_obj, m_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            let timeout = opts
                .is_object_like()
                .then(|| vm.get(opts, "timeout").ok().and_then(|v| v.as_f64()))
                .flatten()
                .map(|n| n as u64);
            let t = t_sr.clone();
            let op = op.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let mut path = format!("/containers/{}/{op}", url_encode_component(&id));
                if let Some(secs) = timeout {
                    path.push_str(&format!("?t={secs}"));
                }
                let val = engine_json(&target, "POST", &path, None).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    let t_kill = bound_target.clone();
    vm.set_method(target_obj, "kill", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let sig = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let t = t_kill.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let mut path = format!("/containers/{}/kill", url_encode_component(&id));
            if let Some(s) = sig {
                path.push_str(&format!("?signal={}", url_encode_component(&s)));
            }
            let val = engine_json(&target, "POST", &path, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    for m_name in ["remove", "rm"] {
        let t_rm = bound_target.clone();
        vm.set_method(target_obj, m_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
            let force = opts
                .is_object_like()
                .then(|| vm.get(opts, "force").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let volumes = opts
                .is_object_like()
                .then(|| vm.get(opts, "volumes").ok().is_some_and(|v| v.to_bool()))
                .unwrap_or(false);
            let t = t_rm.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let path = format!(
                    "/containers/{}?force={force}&v={volumes}",
                    url_encode_component(&id)
                );
                let val = engine_json(&target, "DELETE", &path, None).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    let t_rename = bound_target.clone();
    vm.set_method(target_obj, "rename", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let new_name = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_rename.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let path = format!(
                "/containers/{}/rename?name={}",
                url_encode_component(&id),
                url_encode_component(&new_name)
            );
            let val = engine_json(&target, "POST", &path, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_top = bound_target.clone();
    vm.set_method(target_obj, "top", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let ps_args = args
            .get(1)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let t = t_top.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let mut path = format!("/containers/{}/top", url_encode_component(&id));
            if let Some(pa) = ps_args {
                path.push_str(&format!("?ps_args={}", url_encode_component(&pa)));
            }
            let val = engine_json(&target, "GET", &path, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_logs = bound_target.clone();
    vm.set_method(target_obj, "logs", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let tail = opts
            .is_object_like()
            .then(|| vm.get(opts, "tail").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| {
                v.as_f64()
                    .map(|n| (n as u64).to_string())
                    .or_else(|| vm.to_utf8(v).ok())
            });
        let timestamps = opts
            .is_object_like()
            .then(|| vm.get(opts, "timestamps").ok().is_some_and(|v| v.to_bool()))
            .unwrap_or(false);
        let t = t_logs.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let mut path = format!(
                "/containers/{}/logs?stdout=true&stderr=true&timestamps={timestamps}",
                url_encode_component(&id)
            );
            if let Some(tl) = tail {
                path.push_str(&format!("&tail={}", url_encode_component(&tl)));
            }
            let (status, bytes) = engine_request(&target, "GET", &path, None, None).await?;
            if status >= 400 {
                return Err(format!(
                    "Container logs failed (HTTP {status}): {}",
                    String::from_utf8_lossy(&bytes)
                ));
            }
            let (stdout, stderr, output) = demux_docker_stream(&bytes);
            let out = json!({ "stdout": stdout, "stderr": stderr, "output": output });
            Ok(move |vm: &JsVm| json_to_js(vm, &out))
        })
    })?;

    let t_exec = bound_target.clone();
    vm.set_method(target_obj, "exec", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let cmd = extract_string_array(vm, args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        if cmd.is_empty() {
            return vm.throw_type_error("exec requires a non-empty command");
        }
        let opts = args.get(2).copied().unwrap_or_else(JsValue::undefined);
        let env = opts
            .is_object_like()
            .then(|| vm.get(opts, "env").ok())
            .flatten()
            .filter(|v| !v.is_nullish())
            .map(|v| extract_string_array(vm, v))
            .transpose()?
            .unwrap_or_default();
        let working_dir = opts
            .is_object_like()
            .then(|| vm.get(opts, "workingDir").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let user = opts
            .is_object_like()
            .then(|| vm.get(opts, "user").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());

        let t = t_exec.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let mut create_body = json!({
                "AttachStdout": true,
                "AttachStderr": true,
                "Cmd": cmd,
            });
            if !env.is_empty() {
                create_body["Env"] = json!(env);
            }
            if let Some(wd) = working_dir {
                create_body["WorkingDir"] = json!(wd);
            }
            if let Some(u) = user {
                create_body["User"] = json!(u);
            }
            let created = engine_json(
                &target,
                "POST",
                &format!("/containers/{}/exec", url_encode_component(&id)),
                Some(&create_body),
            )
            .await?;
            let exec_id = created
                .get("Id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Container exec create response missing Id".to_string())?
                .to_string();
            let start_body = serde_json::to_vec(&json!({ "Detach": false, "Tty": false }))
                .unwrap_or_default();
            let (status, bytes) = engine_request(
                &target,
                "POST",
                &format!("/exec/{}/start", url_encode_component(&exec_id)),
                Some("application/json"),
                Some(&start_body),
            )
            .await?;
            if status >= 400 {
                return Err(format!(
                    "Container exec start failed (HTTP {status}): {}",
                    String::from_utf8_lossy(&bytes)
                ));
            }
            let (stdout, stderr, output) = demux_docker_stream(&bytes);
            let inspect = engine_json(
                &target,
                "GET",
                &format!("/exec/{}/json", url_encode_component(&exec_id)),
                None,
            )
            .await
            .unwrap_or(JsonValue::Null);
            let exit_code = inspect
                .get("ExitCode")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let out = json!({
                "execId": exec_id,
                "exitCode": exit_code,
                "stdout": stdout,
                "stderr": stderr,
                "output": output,
            });
            Ok(move |vm: &JsVm| json_to_js(vm, &out))
        })
    })?;

    // Images (Engine API with kiri-image Store fallback when no socket is present)
    let t_imgs = bound_target.clone();
    vm.set_method(target_obj, "images", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_imgs.clone();
        spawn_api_promise(vm, &host, async move {
            let out = if let Ok(target) = resolve_target(t.as_ref()) {
                engine_json(&target, "GET", "/images/json", None).await?
            } else {
                let store = Store::open(default_kiri_store_root())
                    .map_err(|e| format!("Container store open failed: {e}"))?;
                let imgs = store
                    .images()
                    .map_err(|e| format!("Container store images failed: {e}"))?;
                JsonValue::Array(imgs.iter().map(image_to_json).collect())
            };
            Ok(move |vm: &JsVm| json_to_js(vm, &out))
        })
    })?;

    let t_pull = bound_target.clone();
    vm.set_method(target_obj, "pull", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let ref_str = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let plat_opt = opts
            .is_object_like()
            .then(|| vm.get(opts, "platform").ok().filter(|v| !v.is_nullish()))
            .flatten()
            .and_then(|v| vm.to_utf8(v).ok());
        let t = t_pull.clone();
        spawn_api_promise(vm, &host, async move {
            let out = if let Ok(target) = resolve_target(t.as_ref()) {
                let mut path = format!("/images/create?fromImage={}", url_encode_component(&ref_str));
                if let Some(p) = plat_opt {
                    path.push_str(&format!("&platform={}", url_encode_component(&p)));
                }
                let (status, bytes) = engine_request(&target, "POST", &path, None, None).await?;
                if status >= 400 {
                    return Err(format!(
                        "Container image pull failed (HTTP {status}): {}",
                        String::from_utf8_lossy(&bytes)
                    ));
                }
                let txt = String::from_utf8_lossy(&bytes).into_owned();
                json!({ "image": ref_str, "pulled": true, "log": txt })
            } else {
                ensure_rustls_ring_provider();
                let reference = Reference::parse(&ref_str)
                    .map_err(|e| format!("Invalid image reference '{ref_str}': {e}"))?;
                let platform = match plat_opt {
                    Some(p) => Platform::parse(&p).ok_or_else(|| format!("Invalid platform '{p}'"))?,
                    None => default_host_platform(),
                };
                let img = tokio::task::spawn_blocking(move || {
                    let store = Store::open(default_kiri_store_root())
                        .map_err(|e| format!("Container store open failed: {e}"))?;
                    RegistryClient::new()
                        .pull(&store, &reference, &platform, &|_| {})
                        .map_err(|e| format!("Container registry pull failed: {e}"))
                })
                .await
                .map_err(|e| format!("Container pull task panicked: {e}"))??;
                image_to_json(&img)
            };
            Ok(move |vm: &JsVm| json_to_js(vm, &out))
        })
    })?;

    let t_inspect_img = bound_target.clone();
    vm.set_method(target_obj, "inspectImage", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_inspect_img.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(
                &target,
                "GET",
                &format!("/images/{}/json", url_encode_component(&id)),
                None,
            )
            .await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_tag = bound_target.clone();
    vm.set_method(target_obj, "tag", 2, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let src = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let repo = vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
        let tag = args
            .get(2)
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?;
        let t = t_tag.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let mut path = format!(
                "/images/{}/tag?repo={}",
                url_encode_component(&src),
                url_encode_component(&repo)
            );
            if let Some(tg) = tag {
                path.push_str(&format!("&tag={}", url_encode_component(&tg)));
            }
            let val = engine_json(&target, "POST", &path, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    for m_name in ["removeImage", "rmi"] {
        let t_rmi = bound_target.clone();
        vm.set_method(target_obj, m_name, 1, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let force = args
                .get(1)
                .filter(|v| v.is_object_like())
                .and_then(|v| vm.get(*v, "force").ok())
                .is_some_and(|v| v.to_bool());
            let t = t_rmi.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let val = engine_json(
                    &target,
                    "DELETE",
                    &format!("/images/{}?force={force}", url_encode_component(&id)),
                    None,
                )
                .await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    // Networks
    let t_nets = bound_target.clone();
    vm.set_method(target_obj, "listNetworks", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_nets.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(&target, "GET", "/networks", None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_net_c = bound_target.clone();
    vm.set_method(target_obj, "createNetwork", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let body = if arg.is_string() {
            json!({ "Name": vm.to_utf8(arg)? })
        } else {
            let mut j = js_to_json(vm, arg)?;
            if let Some(obj) = j.as_object_mut() {
                if let Some(n) = obj.remove("name") {
                    obj.insert("Name".into(), n);
                }
                if let Some(d) = obj.remove("driver") {
                    obj.insert("Driver".into(), d);
                }
            }
            j
        };
        let t = t_net_c.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(&target, "POST", "/networks/create", Some(&body)).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_net_i = bound_target.clone();
    vm.set_method(target_obj, "inspectNetwork", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_net_i.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(
                &target,
                "GET",
                &format!("/networks/{}", url_encode_component(&id)),
                None,
            )
            .await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_net_rm = bound_target.clone();
    vm.set_method(target_obj, "removeNetwork", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_net_rm.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(
                &target,
                "DELETE",
                &format!("/networks/{}", url_encode_component(&id)),
                None,
            )
            .await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    for (m_name, action) in [
        ("connectNetwork", "connect"),
        ("disconnectNetwork", "disconnect"),
    ] {
        let t_nc = bound_target.clone();
        let act = action.to_string();
        vm.set_method(target_obj, m_name, 2, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let net_id = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let container_id =
                vm.to_utf8(args.get(1).copied().unwrap_or_else(JsValue::undefined))?;
            let t = t_nc.clone();
            let act = act.clone();
            spawn_api_promise(vm, &host, async move {
                let target = resolve_target(t.as_ref())?;
                let body = json!({ "Container": container_id });
                let val = engine_json(
                    &target,
                    "POST",
                    &format!("/networks/{}/{act}", url_encode_component(&net_id)),
                    Some(&body),
                )
                .await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &val))
            })
        })?;
    }

    // Volumes
    let t_vols = bound_target.clone();
    vm.set_method(target_obj, "listVolumes", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let t = t_vols.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(&target, "GET", "/volumes", None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_vol_c = bound_target.clone();
    vm.set_method(target_obj, "createVolume", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let arg = args.first().copied().unwrap_or_else(JsValue::undefined);
        let body = if arg.is_string() {
            json!({ "Name": vm.to_utf8(arg)? })
        } else {
            let mut j = js_to_json(vm, arg)?;
            if let Some(obj) = j.as_object_mut() {
                if let Some(n) = obj.remove("name") {
                    obj.insert("Name".into(), n);
                }
                if let Some(d) = obj.remove("driver") {
                    obj.insert("Driver".into(), d);
                }
            }
            j
        };
        let t = t_vol_c.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(&target, "POST", "/volumes/create", Some(&body)).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_vol_i = bound_target.clone();
    vm.set_method(target_obj, "inspectVolume", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let t = t_vol_i.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(
                &target,
                "GET",
                &format!("/volumes/{}", url_encode_component(&name)),
                None,
            )
            .await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    let t_vol_rm = bound_target.clone();
    vm.set_method(target_obj, "removeVolume", 1, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let name = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let force = args
            .get(1)
            .filter(|v| v.is_object_like())
            .and_then(|v| vm.get(*v, "force").ok())
            .is_some_and(|v| v.to_bool());
        let t = t_vol_rm.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let val = engine_json(
                &target,
                "DELETE",
                &format!("/volumes/{}?force={force}", url_encode_component(&name)),
                None,
            )
            .await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    // Prune
    let t_prune = bound_target;
    vm.set_method(target_obj, "prune", 0, move |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let kind = args
            .first()
            .filter(|v| !v.is_nullish())
            .map(|v| vm.to_utf8(*v))
            .transpose()?
            .unwrap_or_else(|| "containers".to_string());
        let t = t_prune.clone();
        spawn_api_promise(vm, &host, async move {
            let target = resolve_target(t.as_ref())?;
            let ep = match kind.as_str() {
                "images" => "/images/prune",
                "volumes" => "/volumes/prune",
                "networks" => "/networks/prune",
                _ => "/containers/prune",
            };
            let val = engine_json(&target, "POST", ep, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &val))
        })
    })?;

    Ok(())
}

pub fn register_eno_container(vm: &JsVm) -> Result<JsValue, JsValue> {
    ensure_rustls_ring_provider();
    let obj = vm.create_object();

    vm.set_str(obj, "engine", "eno container")?;
    vm.set(obj, "implemented", vm.bool(true))?;
    vm.set(obj, "available", vm.bool(true))?;
    vm.set(obj, "phase", vm.number(3.0))?;

    for fn_name in ["parseReference", "parseRef"] {
        vm.set_method(obj, fn_name, 1, |vm, _, args| {
            let raw = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
            let parsed = Reference::parse(&raw).map_err(|e| {
                vm.create_error(ErrorKind::TypeError, &format!("{e}"), None)
            })?;
            json_to_js(vm, &reference_to_json(&parsed))
        })?;
    }

    vm.set_method(obj, "detectSocket", 0, |vm, _, _| {
        let out = match detect_socket_target() {
            Some(EngineTarget::Unix(p)) => {
                let s = p.to_string_lossy().into_owned();
                let engine = if s.contains("kiri") { "kiri" } else { "docker" };
                json!({ "found": true, "socketPath": s, "url": format!("unix://{s}"), "engine": engine })
            }
            Some(EngineTarget::Tcp { host, port }) => {
                json!({ "found": true, "host": host, "port": port, "url": format!("tcp://{host}:{port}"), "engine": "docker" })
            }
            None => json!({ "found": false }),
        };
        json_to_js(vm, &out)
    })?;

    vm.set_method(obj, "openStore", 0, |vm, _, args| {
        let root = match args.first().copied().filter(|v| !v.is_nullish()) {
            Some(v) => PathBuf::from(vm.to_utf8(v)?),
            None => default_kiri_store_root(),
        };
        let store = Store::open(&root).map_err(|e| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Failed opening container store '{}': {e}", root.display()),
                None,
            )
        })?;
        build_store_object(vm, Arc::new(store))
    })?;

    vm.set_method(obj, "connect", 0, |vm, _, args| {
        let endpoint = args
            .first()
            .copied()
            .filter(|v| !v.is_nullish())
            .map(|v| -> Result<String, JsValue> {
                if v.is_string() {
                    vm.to_utf8(v)
                } else if v.is_object_like() {
                    let s = get_opt_prop(vm, v, &["socketPath", "url", "host"]).ok_or_else(|| {
                        vm.create_error(
                            ErrorKind::TypeError,
                            "connect options require socketPath, url, or host",
                            None,
                        )
                    })?;
                    vm.to_utf8(s)
                } else {
                    vm.throw_type_error("connect expects socket path, URL, or { socketPath | url }")
                }
            })
            .transpose()?;
        let target = match endpoint {
            Some(ep) => parse_engine_target(&ep)
                .map_err(|e| vm.create_error(ErrorKind::TypeError, &e, None))?,
            None => resolve_target(None)
                .map_err(|e| vm.create_error(ErrorKind::Error, &e, None))?,
        };
        let client = vm.create_object();
        match &target {
            EngineTarget::Unix(p) => {
                vm.set_str(client, "endpoint", &format!("unix://{}", p.display()))?;
            }
            EngineTarget::Tcp { host, port } => {
                vm.set_str(client, "endpoint", &format!("tcp://{host}:{port}"))?;
            }
        }
        attach_client_methods(vm, client, Some(target))?;
        Ok(client)
    })?;

    // CLI helpers: build & compose
    vm.set_method(obj, "build", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let ctx_dir = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let mut cli_args = vec!["build".to_string()];
        if opts.is_object_like() {
            if let Some(t) = get_opt_prop(vm, opts, &["tag", "t"]) {
                cli_args.push("-t".into());
                cli_args.push(vm.to_utf8(t)?);
            }
            if let Some(f) = get_opt_prop(vm, opts, &["file", "dockerfile"]) {
                cli_args.push("-f".into());
                cli_args.push(vm.to_utf8(f)?);
            }
            if let Ok(p) = vm.get(opts, "platform") {
                if !p.is_nullish() {
                    cli_args.push("--platform".into());
                    cli_args.push(vm.to_utf8(p)?);
                }
            }
            if vm.get(opts, "noCache").ok().is_some_and(|v| v.to_bool()) {
                cli_args.push("--no-cache".into());
            }
        }
        cli_args.push(ctx_dir);
        spawn_api_promise(vm, &host, async move {
            let res = run_cli_command(cli_args, None).await?;
            Ok(move |vm: &JsVm| json_to_js(vm, &res))
        })
    })?;

    for (js_name, subcmd) in [
        ("composeUp", "up"),
        ("composeDown", "down"),
        ("composePs", "ps"),
        ("composeLogs", "logs"),
    ] {
        let sub = subcmd.to_string();
        vm.set_method(obj, js_name, 0, move |vm, _, args| {
            let host = runtime_host(vm)
                .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
            let dir_or_file = args
                .first()
                .filter(|v| !v.is_nullish())
                .map(|v| vm.to_utf8(*v))
                .transpose()?;
            let mut cli_args = vec!["compose".to_string()];
            let mut cwd = None;
            if let Some(p) = dir_or_file {
                let pb = PathBuf::from(&p);
                if pb.is_file() {
                    cli_args.push("-f".into());
                    cli_args.push(p);
                } else {
                    cwd = Some(pb);
                }
            }
            cli_args.push(sub.clone());
            if sub == "up" {
                cli_args.push("-d".into());
            }
            spawn_api_promise(vm, &host, async move {
                let res = run_cli_command(cli_args, cwd).await?;
                Ok(move |vm: &JsVm| json_to_js(vm, &res))
            })
        })?;
    }

    attach_client_methods(vm, obj, None)?;
    Ok(obj)
}
