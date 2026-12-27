use anyhow::{Context, Result, bail};
use eno_core::eno_file::detect_mime_from_bytes_and_path;
use eno_core::loader::{prepare_file_source, resolve_file_specifier_with_mode};
use eno_core::vfs::{
    COMPRESSION_LZ4, COMPRESSION_NONE, ENOCMP_MAGIC, ENOCMP_TRAILER_LEN, ENTRY_KIND_ASSET,
    ENTRY_KIND_CODE, ENTRY_KIND_CONFIG, VfsEntry, VfsManifest, normalize_vfs_path,
};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileTarget {
    LinuxX64,
    LinuxArm64,
    WindowsX64,
    MacosArm64,
    MacosX64,
}

impl CompileTarget {
    pub fn current_host() -> Self {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "aarch64") => Self::LinuxArm64,
            ("linux", _) => Self::LinuxX64,
            ("windows", _) => Self::WindowsX64,
            ("macos", "aarch64") => Self::MacosArm64,
            ("macos", _) => Self::MacosX64,
            _ => Self::LinuxX64,
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "linux-x64" | "linux-x86_64" | "x86_64-unknown-linux-gnu" => Ok(Self::LinuxX64),
            "linux-arm64" | "linux-aarch64" | "aarch64-unknown-linux-gnu" => Ok(Self::LinuxArm64),
            "windows-x64" | "win-x64" | "x86_64-pc-windows-gnu" | "x86_64-pc-windows-msvc" => {
                Ok(Self::WindowsX64)
            }
            "macos-arm64" | "darwin-arm64" | "aarch64-apple-darwin" => Ok(Self::MacosArm64),
            "macos-x64" | "darwin-x64" | "x86_64-apple-darwin" => Ok(Self::MacosX64),
            other => bail!(
                "Unsupported compile target '{other}'. Expected linux-x64, linux-arm64, windows-x64, macos-arm64, or macos-x64."
            ),
        }
    }

    pub fn slug(&self) -> &'static str {
        match self {
            Self::LinuxX64 => "linux-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::WindowsX64 => "windows-x64",
            Self::MacosArm64 => "macos-arm64",
            Self::MacosX64 => "macos-x64",
        }
    }

    pub fn is_windows(&self) -> bool {
        matches!(self, Self::WindowsX64)
    }

    pub fn is_macos(&self) -> bool {
        matches!(self, Self::MacosArm64 | Self::MacosX64)
    }
}

#[derive(Clone, Debug)]
pub struct CompileOptions {
    pub entry: PathBuf,
    pub output: PathBuf,
    pub target: CompileTarget,
    pub embed: Vec<PathBuf>,
    pub minify: bool,
    pub features: Vec<String>,
    pub stub: Option<PathBuf>,
    pub verbose: bool,
}

#[derive(Clone, Debug)]
pub struct BundleEntrySummary {
    pub virtual_path: String,
    pub raw_size: u64,
    pub compressed_size: u64,
    pub mime_type: String,
    pub compression: &'static str,
}

#[derive(Clone, Debug)]
pub struct CompileReport {
    pub output_path: PathBuf,
    pub entry_virtual_path: String,
    pub total_binary_bytes: u64,
    pub vfs_bytes: u64,
    pub entries: Vec<BundleEntrySummary>,
}

pub fn resolve_output_path(output: &Path, target: CompileTarget) -> PathBuf {
    if target.is_windows() {
        let s = output.to_string_lossy();
        if s.to_ascii_lowercase().ends_with(".exe") {
            output.to_path_buf()
        } else {
            PathBuf::from(format!("{s}.exe"))
        }
    } else {
        output.to_path_buf()
    }
}

pub fn resolve_stub_binary(opts: &CompileOptions) -> Result<PathBuf> {
    if let Some(ref custom) = opts.stub {
        if custom.is_file() {
            return Ok(custom.clone());
        }
        bail!("Specified stub binary does not exist: {}", custom.display());
    }

    let env_key = format!(
        "ENO_COMPILE_STUB_{}",
        opts.target.slug().to_ascii_uppercase().replace('-', "_")
    );
    if let Ok(p) = std::env::var(&env_key) {
        let pb = PathBuf::from(&p);
        if pb.is_file() {
            return Ok(pb);
        }
    }

    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let ext = if opts.target.is_windows() { ".exe" } else { "" };
        let candidate = PathBuf::from(home)
            .join(".eno")
            .join("stubs")
            .join(opts.target.slug())
            .join(format!("eno{ext}"));
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    if opts.target == CompileTarget::current_host() {
        return std::env::current_exe().context("Failed to locate current eno executable");
    }

    bail!(
        "No runtime stub found for target '{}'. Provide --stub <path> or place a slim stub at ~/.eno/stubs/{}/eno{}",
        opts.target.slug(),
        opts.target.slug(),
        if opts.target.is_windows() { ".exe" } else { "" }
    );
}

pub fn compile_binary(opts: &CompileOptions) -> Result<CompileReport> {
    let entry_abs = std::fs::canonicalize(&opts.entry)
        .with_context(|| format!("Entry file not found: {}", opts.entry.display()))?;
    if !entry_abs.is_file() {
        bail!("Entry path is not a file: {}", entry_abs.display());
    }

    let stub_path = resolve_stub_binary(opts)?;
    let out_path = resolve_output_path(&opts.output, opts.target);

    let collected = collect_bundle_files(&entry_abs, &opts.embed)?;
    let root_dir = common_ancestor_dir(&collected);

    let mut raw_entries: Vec<(String, Vec<u8>, String, u8, bool)> = Vec::new();
    for disk_path in &collected {
        let rel = disk_path
            .strip_prefix(&root_dir)
            .unwrap_or(disk_path.as_path());
        let vpath = normalize_vfs_path(&rel.to_string_lossy());
        let raw_bytes = std::fs::read(disk_path)
            .with_context(|| format!("Failed reading {}", disk_path.display()))?;

        let (final_bytes, kind, compressible) = classify_and_prepare(disk_path, raw_bytes, opts.minify)?;
        let mime = detect_mime_from_bytes_and_path(disk_path, &final_bytes);
        raw_entries.push((vpath, final_bytes, mime, kind, compressible));
    }

    let entry_rel = entry_abs
        .strip_prefix(&root_dir)
        .unwrap_or(entry_abs.as_path());
    let entry_virtual_path = normalize_vfs_path(&entry_rel.to_string_lossy());

    // Pack VFS payload
    let mut payload = Vec::new();
    let mut vfs_entries = Vec::with_capacity(raw_entries.len());
    let mut summaries = Vec::with_capacity(raw_entries.len());

    for (vpath, bytes, mime, kind, compressible) in raw_entries {
        let raw_size = bytes.len() as u64;
        let hash_sha256 = hex_sha256(&bytes);

        let (stored_bytes, compression) = if compressible && bytes.len() >= 64 {
            let compressed = lz4_flex::compress(&bytes);
            if compressed.len() < bytes.len() {
                (compressed, COMPRESSION_LZ4)
            } else {
                (bytes, COMPRESSION_NONE)
            }
        } else {
            (bytes, COMPRESSION_NONE)
        };

        let offset = payload.len() as u64;
        let compressed_size = stored_bytes.len() as u64;
        payload.extend_from_slice(&stored_bytes);

        vfs_entries.push(VfsEntry {
            virtual_path: vpath.clone(),
            offset,
            compressed_size,
            raw_size,
            compression,
            mime_type: mime.clone(),
            hash_sha256,
            kind,
        });
        summaries.push(BundleEntrySummary {
            virtual_path: vpath,
            raw_size,
            compressed_size,
            mime_type: mime,
            compression: if compression == COMPRESSION_LZ4 { "lz4" } else { "raw" },
        });
    }

    let manifest = VfsManifest {
        version: 1,
        entry_point: entry_virtual_path.clone(),
        entries: vfs_entries,
    };
    let manifest_bytes = serde_json::to_vec(&manifest)?;
    payload.extend_from_slice(&manifest_bytes);
    payload.extend_from_slice(&(manifest_bytes.len() as u64).to_le_bytes());

    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&payload);
    let crc = hasher.finalize();

    // Read stub binary (stripping any pre-existing ENOCMP01 trailer).
    let stub_bytes = read_clean_stub(&stub_path)?;
    let is_macho = is_macho_binary(&stub_bytes);
    let vfs_offset = stub_bytes.len() as u64;
    let vfs_len = payload.len() as u64;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let mut out_file = File::create(&out_path)
        .with_context(|| format!("Failed to create output binary: {}", out_path.display()))?;
    out_file.write_all(&stub_bytes)?;
    out_file.write_all(&payload)?;
    out_file.write_all(ENOCMP_MAGIC)?;
    out_file.write_all(&vfs_offset.to_le_bytes())?;
    out_file.write_all(&vfs_len.to_le_bytes())?;
    out_file.write_all(&crc.to_le_bytes())?;
    out_file.flush()?;
    drop(out_file);

    #[cfg(unix)]
    if !opts.target.is_windows() {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&out_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&out_path, perms)?;
    }

    if is_macho && cfg!(target_os = "macos") {
        let status = std::process::Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&out_path)
            .status()
            .context("Failed launching `codesign` for ad-hoc macOS signing")?;
        if !status.success() {
            anyhow::bail!("`codesign --force --sign -` failed with status {status}");
        }
    }

    let total_binary_bytes = std::fs::metadata(&out_path)?.len();
    Ok(CompileReport {
        output_path: out_path,
        entry_virtual_path,
        total_binary_bytes,
        vfs_bytes: vfs_len,
        entries: summaries,
    })
}

fn collect_bundle_files(entry_abs: &Path, embed: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    let mut ordered: Vec<PathBuf> = Vec::new();

    queue.push_back(entry_abs.to_path_buf());
    for emb in embed {
        let abs = std::fs::canonicalize(emb)
            .with_context(|| format!("--embed path not found: {}", emb.display()))?;
        if abs.is_dir() {
            walk_dir_recursive(&abs, &mut queue)?;
        } else if abs.is_file() {
            queue.push_back(abs);
        }
    }

    let import_re = Regex::new(
        r#"(?:import|export)\s+(?:[^"']*?\s+from\s+)?["']([^"']+)["']|import\s*\(\s*["']([^"']+)["']\s*\)|require\s*\(\s*["']([^"']+)["']\s*\)"#,
    )
    .unwrap();

    while let Some(file) = queue.pop_front() {
        let canon = std::fs::canonicalize(&file).unwrap_or(file);
        if !visited.insert(canon.clone()) {
            continue;
        }
        ordered.push(canon.clone());

        if is_code_ext(&canon) {
            if let Ok(src) = std::fs::read_to_string(&canon) {
                let parent = canon.parent().unwrap_or_else(|| Path::new("."));
                for caps in import_re.captures_iter(&src) {
                    let spec = caps
                        .get(1)
                        .or_else(|| caps.get(2))
                        .or_else(|| caps.get(3))
                        .map(|m| m.as_str());
                    let Some(spec_raw) = spec else { continue };
                    let spec_clean = spec_raw
                        .split('?')
                        .next()
                        .unwrap_or(spec_raw)
                        .split('#')
                        .next()
                        .unwrap_or(spec_raw);
                    if spec_clean.starts_with("./")
                        || spec_clean.starts_with("../")
                        || spec_clean.starts_with('/')
                    {
                        if let Some(dep) = resolve_file_specifier_with_mode(parent, spec_clean, false) {
                            if dep.is_file() && !visited.contains(&dep) {
                                queue.push_back(dep);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(ordered)
}

fn walk_dir_recursive(dir: &Path, queue: &mut VecDeque<PathBuf>) -> Result<()> {
    let mut seen_dirs = HashSet::new();
    walk_dir_recursive_inner(dir, queue, &mut seen_dirs)
}

fn walk_dir_recursive_inner(
    dir: &Path,
    queue: &mut VecDeque<PathBuf>,
    seen_dirs: &mut HashSet<PathBuf>,
) -> Result<()> {
    let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if !seen_dirs.insert(canon) {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ftype = entry.file_type()?;
        if ftype.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ftype.is_dir() {
            walk_dir_recursive_inner(&p, queue, seen_dirs)?;
        } else if ftype.is_file() {
            queue.push_back(p);
        }
    }
    Ok(())
}

fn common_ancestor_dir(paths: &[PathBuf]) -> PathBuf {
    let Some(first) = paths.first().and_then(|p| p.parent()) else {
        return PathBuf::from("/");
    };
    let mut ancestor = first.to_path_buf();
    for p in paths.iter().skip(1) {
        while !p.starts_with(&ancestor) {
            if !ancestor.pop() {
                return PathBuf::from("/");
            }
        }
    }
    ancestor
}

fn is_code_ext(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx")
    )
}

fn classify_and_prepare(path: &Path, raw: Vec<u8>, minify: bool) -> Result<(Vec<u8>, u8, bool)> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    if is_code_ext(path) {
        let text = String::from_utf8(raw)
            .with_context(|| format!("Non-UTF8 code file: {}", path.display()))?;
        let mut js = prepare_file_source(path, &text)
            .map_err(|e| anyhow::anyhow!("Transpile error in {}: {e}", path.display()))?;
        if minify {
            js = minify_js_light(&js);
        }
        return Ok((js.into_bytes(), ENTRY_KIND_CODE, true));
    }

    match ext.as_deref() {
        Some("xml" | "json" | "jsonc" | "json5" | "toml" | "yaml" | "yml" | "ini" | "env" | "conf" | "cfg" | "properties") => {
            Ok((raw, ENTRY_KIND_CONFIG, true))
        }
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "ico" | "mp4" | "webm" | "mp3" | "wav" | "woff2" | "pdf" | "wasm") => {
            Ok((raw, ENTRY_KIND_ASSET, false))
        }
        _ => Ok((raw, ENTRY_KIND_ASSET, true)),
    }
}

fn minify_js_light(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_template = false;
    let mut in_block_comment = false;
    let mut escaped = false;
    for line in src.split_inclusive('\n') {
        if !in_template && !in_block_comment {
            let t = line.trim();
            if t.is_empty() || t.starts_with("//") {
                continue;
            }
            out.push_str(line.trim_start());
        } else {
            out.push_str(line);
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_sq = false;
        let mut in_dq = false;
        while i < bytes.len() {
            let b = bytes[i];
            if escaped {
                escaped = false;
                i += 1;
                continue;
            }
            if in_block_comment {
                if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            if in_template {
                if b == b'\\' {
                    escaped = true;
                } else if b == b'`' {
                    in_template = false;
                }
                i += 1;
                continue;
            }
            if in_sq {
                if b == b'\\' {
                    escaped = true;
                } else if b == b'\'' {
                    in_sq = false;
                }
                i += 1;
                continue;
            }
            if in_dq {
                if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_dq = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'\'' => in_sq = true,
                b'"' => in_dq = true,
                b'`' => in_template = true,
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => break,
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                    in_block_comment = true;
                    i += 2;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }
    out
}

fn read_clean_stub(stub_path: &Path) -> Result<Vec<u8>> {
    let mut f = File::open(stub_path)?;
    let total = f.metadata()?.len();
    let mut trim_len = total;

    if total >= ENOCMP_TRAILER_LEN {
        f.seek(SeekFrom::End(-(ENOCMP_TRAILER_LEN as i64)))?;
        let mut trailer = [0u8; 28];
        f.read_exact(&mut trailer)?;
        if &trailer[0..8] == ENOCMP_MAGIC {
            let vfs_offset = u64::from_le_bytes(trailer[8..16].try_into().unwrap());
            let vfs_len = u64::from_le_bytes(trailer[16..24].try_into().unwrap());
            if vfs_offset
                .checked_add(vfs_len)
                .and_then(|end| end.checked_add(ENOCMP_TRAILER_LEN))
                == Some(total)
            {
                trim_len = vfs_offset;
            }
        }
    }

    f.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; trim_len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn is_macho_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    matches!(
        &bytes[0..4],
        [0xFE, 0xED, 0xFA, 0xCF]
            | [0xCF, 0xFA, 0xED, 0xFE]
            | [0xFE, 0xED, 0xFA, 0xCE]
            | [0xCE, 0xFA, 0xED, 0xFE]
            | [0xCA, 0xFE, 0xBA, 0xBE]
    )
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_target_appends_exe_and_linux_macos_stay_extensionless() {
        assert_eq!(
            resolve_output_path(Path::new("./dist/myapp"), CompileTarget::WindowsX64),
            PathBuf::from("./dist/myapp.exe")
        );
        assert_eq!(
            resolve_output_path(Path::new("./dist/myapp.EXE"), CompileTarget::WindowsX64),
            PathBuf::from("./dist/myapp.EXE")
        );
        assert_eq!(
            resolve_output_path(Path::new("./dist/myapp"), CompileTarget::LinuxX64),
            PathBuf::from("./dist/myapp")
        );
        assert_eq!(
            resolve_output_path(Path::new("./dist/myapp"), CompileTarget::MacosArm64),
            PathBuf::from("./dist/myapp")
        );
    }

    #[test]
    fn compile_binary_with_synthetic_stub_produces_valid_vfs_trailer() {
        let base = std::env::temp_dir().join(format!("eno_compile_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::create_dir_all(base.join("assets")).unwrap();

        std::fs::write(
            base.join("src/main.ts"),
            "import logo from '../assets/logo.svg';\nconst x: number = 42;\nconsole.log(logo.name, x);\n",
        )
        .unwrap();
        std::fs::write(base.join("assets/logo.svg"), "<svg><rect/></svg>").unwrap();

        let stub = base.join("stub.bin");
        std::fs::write(&stub, b"\x7fELF_FAKE_STUB_DATA").unwrap();
        let out = base.join("myapp");

        let report = compile_binary(&CompileOptions {
            entry: base.join("src/main.ts"),
            output: out.clone(),
            target: CompileTarget::LinuxX64,
            embed: vec![],
            minify: true,
            features: vec![],
            stub: Some(stub),
            verbose: false,
        })
        .unwrap();

        assert_eq!(report.entries.len(), 2);
        let vfs = eno_core::vfs::EnoVfs::try_from_file(&out)
            .unwrap()
            .expect("compiled binary should contain valid ENOCMP01 VFS");
        assert_eq!(vfs.entry_point(), "/src/main.ts");
        let main_js = String::from_utf8(vfs.read_bytes("/src/main.ts").unwrap()).unwrap();
        assert!(!main_js.contains(": number"));
        assert!(vfs.exists("/assets/logo.svg"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
