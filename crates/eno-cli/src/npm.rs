use anyhow::{Context, Result, anyhow, bail};
use data_encoding::BASE64;
use eno_console::ColorMode;
use eno_core::{EnoRuntime, RuntimeConfig};
use eno_ext::http_wire::send_http_request;
use flate2::read::GzDecoder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256, Sha512};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use tokio::sync::Semaphore;

static SHIM_COUNTER: AtomicU64 = AtomicU64::new(1);

// ============================================================================
// CLI Entry Points
// ============================================================================

/// Options for `eno init`.
#[derive(Default, Clone, Debug)]
pub struct InitOptions {
    pub yes: bool,
}

/// Options for `eno install` / `eno add`.
#[derive(Default, Clone, Debug)]
pub struct InstallOptions {
    pub specs: Vec<String>,
    pub dev: bool,
    pub optional: bool,
    pub exact: bool,
    pub frozen_lockfile: bool,
}

// ============================================================================
// SemVer Parser & Range Evaluator
// ============================================================================

#[derive(Clone, Debug, Eq, PartialEq)]
enum PreId {
    Num(u64),
    Alpha(String),
}

impl Ord for PreId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreId::Num(a), PreId::Num(b)) => a.cmp(b),
            (PreId::Num(_), PreId::Alpha(_)) => Ordering::Less,
            (PreId::Alpha(_), PreId::Num(_)) => Ordering::Greater,
            (PreId::Alpha(a), PreId::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parsed semantic version (`major.minor.patch[-pre]`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<PreId>,
}

impl SemVer {
    fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    fn base_tuple(&self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.base_tuple()
            .cmp(&other.base_tuple())
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Parses an exact SemVer string (`1.2.3`, `v1.2.3-alpha.1+build`).
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V', '=']);
    let without_build = trimmed.split('+').next()?;
    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let pre = match pre_str {
        Some("") | None => Vec::new(),
        Some(p) => p
            .split('.')
            .map(|id| match id.parse::<u64>() {
                Ok(n) => PreId::Num(n),
                Err(_) => PreId::Alpha(id.to_string()),
            })
            .collect(),
    };
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

#[derive(Clone, Debug)]
struct PartialVer {
    major: Option<u64>,
    minor: Option<u64>,
    patch: Option<u64>,
    pre: Vec<PreId>,
}

fn is_wildcard(s: &str) -> bool {
    matches!(s, "*" | "x" | "X")
}

fn parse_partial_ver(raw: &str) -> Option<PartialVer> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V', '=']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next()?;
    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let parse_part = |s: &str| -> Option<Option<u64>> {
        if is_wildcard(s) {
            Some(None)
        } else {
            s.parse::<u64>().ok().map(Some)
        }
    };
    let major = parse_part(parts[0])?;
    let minor = if parts.len() > 1 { parse_part(parts[1])? } else { None };
    let patch = if parts.len() > 2 { parse_part(parts[2])? } else { None };
    let pre = match pre_str {
        Some("") | None => Vec::new(),
        Some(p) => p
            .split('.')
            .map(|id| match id.parse::<u64>() {
                Ok(n) => PreId::Num(n),
                Err(_) => PreId::Alpha(id.to_string()),
            })
            .collect(),
    };
    Some(PartialVer {
        major,
        minor,
        patch,
        pre,
    })
}

#[derive(Clone, Debug)]
enum CmpOp {
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
}

#[derive(Clone, Debug)]
struct Comparator {
    op: CmpOp,
    ver: SemVer,
}

impl Comparator {
    fn matches(&self, v: &SemVer) -> bool {
        match self.op {
            CmpOp::Lt => v < &self.ver,
            CmpOp::Lte => v <= &self.ver,
            CmpOp::Gt => v > &self.ver,
            CmpOp::Gte => v >= &self.ver,
            CmpOp::Eq => v == &self.ver,
        }
    }
}

fn lower_bound(p: &PartialVer) -> SemVer {
    match (p.major, p.minor, p.patch) {
        (None, _, _) => SemVer {
            major: 0,
            minor: 0,
            patch: 0,
            pre: Vec::new(),
        },
        (Some(maj), None, _) => SemVer {
            major: maj,
            minor: 0,
            patch: 0,
            pre: Vec::new(),
        },
        (Some(maj), Some(min), None) => SemVer {
            major: maj,
            minor: min,
            patch: 0,
            pre: Vec::new(),
        },
        (Some(maj), Some(min), Some(pat)) => SemVer {
            major: maj,
            minor: min,
            patch: pat,
            pre: p.pre.clone(),
        },
    }
}

fn upper_exclusive_for_partial(p: &PartialVer) -> Option<SemVer> {
    let pre = vec![PreId::Num(0)];
    match (p.major, p.minor, p.patch) {
        (None, _, _) => None,
        (Some(maj), None, _) => Some(SemVer {
            major: maj + 1,
            minor: 0,
            patch: 0,
            pre,
        }),
        (Some(maj), Some(min), None) => Some(SemVer {
            major: maj,
            minor: min + 1,
            patch: 0,
            pre,
        }),
        (Some(maj), Some(min), Some(pat)) => Some(SemVer {
            major: maj,
            minor: min,
            patch: pat + 1,
            pre,
        }),
    }
}

fn expand_token(tok: &str, out: &mut Vec<Comparator>) -> bool {
    let tok = tok.trim();
    if tok.is_empty() || tok == "*" || tok == "latest" {
        return true;
    }
    if let Some(rest) = tok.strip_prefix('^') {
        let Some(p) = parse_partial_ver(rest) else {
            return false;
        };
        let lo = lower_bound(&p);
        out.push(Comparator { op: CmpOp::Gte, ver: lo });
        let pre = vec![PreId::Num(0)];
        let hi = match (p.major, p.minor, p.patch) {
            (None, _, _) => None,
            (Some(0), None, _) => Some(SemVer { major: 1, minor: 0, patch: 0, pre }),
            (Some(0), Some(0), None) => Some(SemVer { major: 0, minor: 1, patch: 0, pre }),
            (Some(0), Some(0), Some(pat)) => Some(SemVer { major: 0, minor: 0, patch: pat + 1, pre }),
            (Some(0), Some(min), _) => Some(SemVer { major: 0, minor: min + 1, patch: 0, pre }),
            (Some(maj), _, _) => Some(SemVer { major: maj + 1, minor: 0, patch: 0, pre }),
        };
        if let Some(u) = hi {
            out.push(Comparator { op: CmpOp::Lt, ver: u });
        }
        return true;
    }
    if let Some(rest) = tok.strip_prefix('~') {
        let Some(p) = parse_partial_ver(rest) else {
            return false;
        };
        out.push(Comparator {
            op: CmpOp::Gte,
            ver: lower_bound(&p),
        });
        let pre = vec![PreId::Num(0)];
        let hi = match (p.major, p.minor) {
            (None, _) => None,
            (Some(maj), None) => Some(SemVer { major: maj + 1, minor: 0, patch: 0, pre }),
            (Some(maj), Some(min)) => Some(SemVer { major: maj, minor: min + 1, patch: 0, pre }),
        };
        if let Some(u) = hi {
            out.push(Comparator { op: CmpOp::Lt, ver: u });
        }
        return true;
    }

    let (op_opt, rest) = if let Some(r) = tok.strip_prefix(">=") {
        (Some(CmpOp::Gte), r)
    } else if let Some(r) = tok.strip_prefix("<=") {
        (Some(CmpOp::Lte), r)
    } else if let Some(r) = tok.strip_prefix('>') {
        (Some(CmpOp::Gt), r)
    } else if let Some(r) = tok.strip_prefix('<') {
        (Some(CmpOp::Lt), r)
    } else if let Some(r) = tok.strip_prefix('=') {
        (None, r)
    } else {
        (None, tok)
    };

    let Some(p) = parse_partial_ver(rest) else {
        return false;
    };
    let is_partial = p.major.is_none() || p.minor.is_none() || p.patch.is_none();
    match op_opt {
        Some(CmpOp::Gt) => {
            if is_partial {
                if let Some(u) = upper_exclusive_for_partial(&p) {
                    out.push(Comparator { op: CmpOp::Gte, ver: u });
                }
            } else {
                out.push(Comparator { op: CmpOp::Gt, ver: lower_bound(&p) });
            }
        }
        Some(CmpOp::Gte) => {
            out.push(Comparator { op: CmpOp::Gte, ver: lower_bound(&p) });
        }
        Some(CmpOp::Lt) => {
            out.push(Comparator { op: CmpOp::Lt, ver: lower_bound(&p) });
        }
        Some(CmpOp::Lte) => {
            if is_partial {
                if let Some(u) = upper_exclusive_for_partial(&p) {
                    out.push(Comparator { op: CmpOp::Lt, ver: u });
                }
            } else {
                out.push(Comparator { op: CmpOp::Lte, ver: lower_bound(&p) });
            }
        }
        Some(CmpOp::Eq) | None => {
            if is_partial {
                out.push(Comparator { op: CmpOp::Gte, ver: lower_bound(&p) });
                if let Some(u) = upper_exclusive_for_partial(&p) {
                    out.push(Comparator { op: CmpOp::Lt, ver: u });
                }
            } else {
                out.push(Comparator { op: CmpOp::Eq, ver: lower_bound(&p) });
            }
        }
    }
    true
}

fn satisfies_comparator_set(v: &SemVer, set_str: &str) -> bool {
    let trimmed = set_str.trim();
    if trimmed.is_empty() || trimmed == "*" || trimmed == "latest" {
        return !v.is_prerelease();
    }
    let mut comps = Vec::new();
    if let Some((left, right)) = trimmed.split_once(" - ") {
        let (Some(lp), Some(rp)) = (parse_partial_ver(left), parse_partial_ver(right)) else {
            return false;
        };
        comps.push(Comparator {
            op: CmpOp::Gte,
            ver: lower_bound(&lp),
        });
        let right_partial = rp.major.is_none() || rp.minor.is_none() || rp.patch.is_none();
        if right_partial {
            if let Some(u) = upper_exclusive_for_partial(&rp) {
                comps.push(Comparator { op: CmpOp::Lt, ver: u });
            }
        } else {
            comps.push(Comparator {
                op: CmpOp::Lte,
                ver: lower_bound(&rp),
            });
        }
    } else {
        // Rejoin spaces between operator and version (e.g. `>= 1.2.3` -> `>=1.2.3`).
        let mut raw_tokens = trimmed.split_whitespace().peekable();
        let mut norm_tokens = Vec::new();
        while let Some(t) = raw_tokens.next() {
            if matches!(t, ">=" | "<=" | ">" | "<" | "=" | "^" | "~") {
                if let Some(next) = raw_tokens.next() {
                    norm_tokens.push(format!("{t}{next}"));
                    continue;
                }
            }
            norm_tokens.push(t.to_string());
        }
        for tok in &norm_tokens {
            if !expand_token(tok, &mut comps) {
                return false;
            }
        }
    }

    if !comps.iter().all(|c| c.matches(v)) {
        return false;
    }

    if v.is_prerelease() {
        let base = v.base_tuple();
        return comps
            .iter()
            .any(|c| c.ver.is_prerelease() && c.ver.base_tuple() == base);
    }
    true
}

/// Checks whether a parsed SemVer matches an npm range expression.
pub fn semver_satisfies(v: &SemVer, range_raw: &str) -> bool {
    let range = strip_workspace_or_npm_prefix(range_raw);
    if range.trim().is_empty() || range.trim() == "*" || range.trim() == "latest" {
        return !v.is_prerelease();
    }
    range
        .split("||")
        .any(|part| satisfies_comparator_set(v, part))
}

fn strip_workspace_or_npm_prefix(raw: &str) -> &str {
    let r = raw.trim();
    if let Some(rest) = r.strip_prefix("workspace:") {
        if rest == "*" || rest.is_empty() {
            return "*";
        }
        return rest;
    }
    if let Some(rest) = r.strip_prefix("npm:") {
        if let Some((_, ver)) = split_pkg_spec(rest) {
            if let Some(idx) = r.rfind('@') {
                let _ = ver;
                return &r[idx + 1..];
            }
        }
        return "*";
    }
    r
}

/// Validated package name check (`pkg` or `@scope/pkg`, no traversal/separators).
pub fn is_valid_npm_pkg_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 214
        || name.contains('\0')
        || name.contains('\\')
        || name.chars().any(char::is_whitespace)
    {
        return false;
    }
    let is_seg = |seg: &str| !seg.is_empty() && seg != "." && seg != ".." && !seg.contains('/');
    if let Some(rest) = name.strip_prefix('@') {
        let Some((scope, pkg)) = rest.split_once('/') else {
            return false;
        };
        !scope.is_empty() && scope != "." && scope != ".." && is_seg(pkg)
    } else {
        !name.starts_with('.') && is_seg(name)
    }
}

fn is_safe_node_modules_rel_path(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') || rel.starts_with('/') {
        return false;
    }
    let mut parts = rel.split('/');
    let Some(first) = parts.next() else {
        return false;
    };
    if first != "node_modules" {
        return false;
    }
    let mut saw_pkg = false;
    loop {
        let Some(seg) = parts.next() else {
            return saw_pkg;
        };
        if seg == "node_modules" {
            saw_pkg = false;
            continue;
        }
        let pkg_name = if seg.starts_with('@') {
            let Some(sub) = parts.next() else {
                return false;
            };
            format!("{seg}/{sub}")
        } else {
            seg.to_string()
        };
        if !is_valid_npm_pkg_name(&pkg_name) {
            return false;
        }
        saw_pkg = true;
    }
}

fn is_valid_bin_cmd(cmd: &str) -> bool {
    !cmd.is_empty()
        && cmd != "."
        && cmd != ".."
        && !cmd.contains('/')
        && !cmd.contains('\\')
        && !cmd.contains('\0')
}

fn sanitize_rel_subpath(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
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

/// Splits a specifier like `@scope/pkg@^1.2.3` or `astro@latest` into `(name, Option<range>)`.
pub fn split_pkg_spec(spec: &str) -> Option<(String, Option<String>)> {
    let s = spec.trim();
    if s.is_empty() {
        return None;
    }
    let (name, ver) = if let Some(rest) = s.strip_prefix('@') {
        if let Some(slash) = rest.find('/') {
            let after_slash = &rest[slash + 1..];
            if let Some(at_pos) = after_slash.find('@') {
                let name_len = 1 + slash + 1 + at_pos;
                (s[..name_len].to_string(), Some(s[name_len + 1..].to_string()))
            } else {
                (s.to_string(), None)
            }
        } else {
            return None;
        }
    } else if let Some((name, ver)) = s.split_once('@') {
        (name.to_string(), Some(ver.to_string()))
    } else {
        (s.to_string(), None)
    };
    if !is_valid_npm_pkg_name(&name) {
        return None;
    }
    Some((name, ver))
}

/// Resolves an npm alias specifier (`alias@npm:real@^1.0.0`) or normal spec into `(install_name, registry_name, range)`.
fn resolve_spec_target(install_name: &str, range: &str) -> (String, String, String) {
    let trimmed = range.trim();
    if let Some(after_npm) = trimmed.strip_prefix("npm:") {
        if let Some((real_name, real_ver)) = split_pkg_spec(after_npm) {
            return (
                install_name.to_string(),
                real_name,
                real_ver.unwrap_or_else(|| "*".to_string()),
            );
        }
    }
    (
        install_name.to_string(),
        install_name.to_string(),
        trimmed.to_string(),
    )
}

// ============================================================================
// Project Discovery, Scripts, `.bin`, and `node`/`bun` Shim Runner
// ============================================================================

/// RAII guard restoring `PATH` and removing temporary `node`/`bun` shim directory on drop.
pub struct ShimGuard {
    shim_dir: PathBuf,
    prev_path: Option<OsString>,
}

impl Drop for ShimGuard {
    fn drop(&mut self) {
        if let Some(prev) = &self.prev_path {
            unsafe { std::env::set_var("PATH", prev) };
        } else {
            unsafe { std::env::remove_var("PATH") };
        }
        let _ = fs::remove_dir_all(&self.shim_dir);
    }
}

/// Error wrapper preserving child process exit code while allowing RAII drops (`ShimGuard`).
#[derive(Debug)]
pub struct ChildExitError(pub i32);

impl std::fmt::Display for ChildExitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Command exited with status {}", self.0)
    }
}

impl std::error::Error for ChildExitError {}

fn create_exclusive_temp_dir(prefix: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..64 {
        let id = SHIM_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let candidate = base.join(format!("{prefix}-{pid}-{id}"));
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
    bail!("Failed to create exclusive temporary directory under {}", base.display())
}

/// Prepends `extra_bin_dirs` and a temporary `node` / `bun` -> `eno` symlink directory to `PATH`.
pub fn install_runtime_path_shims(extra_bin_dirs: &[PathBuf]) -> Result<ShimGuard> {
    let shim_dir = create_exclusive_temp_dir("eno-shim")?;

    let exe = std::env::current_exe()?;
    for shim_name in ["eno", "node", "bun"] {
        let link_path = shim_dir.join(shim_name);
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&link_path);
            std::os::unix::fs::symlink(&exe, &link_path)?;
        }
        #[cfg(not(unix))]
        {
            fs::copy(&exe, shim_dir.join(format!("{shim_name}.exe")))?;
        }
    }

    let prev_path = std::env::var_os("PATH");
    let mut parts: Vec<PathBuf> = Vec::with_capacity(1 + extra_bin_dirs.len());
    parts.push(shim_dir.clone());
    for d in extra_bin_dirs {
        if d.is_dir() && !parts.contains(d) {
            parts.push(d.clone());
        }
    }
    if let Some(ref existing) = prev_path {
        parts.extend(std::env::split_paths(existing));
    }
    let joined = std::env::join_paths(parts)?;
    unsafe { std::env::set_var("PATH", &joined) };

    Ok(ShimGuard {
        shim_dir,
        prev_path,
    })
}

/// Walks upward from `start_dir` to find the nearest `package.json` directory and parsed JSON.
pub fn find_upward_package_json(start_dir: &Path) -> Option<(PathBuf, Value)> {
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let pkg = dir.join("package.json");
        if pkg.is_file() {
            if let Ok(raw) = fs::read_to_string(&pkg) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    return Some((dir.to_path_buf(), val));
                }
            }
        }
        cur = dir.parent();
    }
    None
}

/// Collects all existing ancestor `node_modules/.bin` directories, closest first.
pub fn collect_ancestor_bin_dirs(start_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut cur = Some(start_dir);
    while let Some(dir) = cur {
        let bin_dir = dir.join("node_modules").join(".bin");
        if bin_dir.is_dir() {
            dirs.push(bin_dir);
        }
        cur = dir.parent();
    }
    dirs
}

/// Searches ancestor `node_modules/.bin` directories for an installed executable named `name`.
pub fn find_bin_in_ancestors(start_dir: &Path, name: &str) -> Option<PathBuf> {
    for bin_dir in collect_ancestor_bin_dirs(start_dir) {
        let cand = bin_dir.join(name);
        if cand.exists() {
            return Some(cand);
        }
    }
    None
}

/// Reads `scripts.<name>` from a parsed `package.json`.
pub fn get_package_script(pkg_json: &Value, name: &str) -> Option<String> {
    pkg_json
        .get("scripts")?
        .get(name)?
        .as_str()
        .map(ToString::to_string)
}

/// Returns true when a `.bin` target can be run natively inside `EnoRuntime` (JS/TS/shebang).
pub fn is_eno_executable_script(bin_path: &Path) -> bool {
    let target = fs::canonicalize(bin_path).unwrap_or_else(|_| bin_path.to_path_buf());
    if let Some(ext) = target.extension().and_then(|e| e.to_str()) {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx"
        ) {
            return true;
        }
    }
    let Ok(mut file) = fs::File::open(&target) else {
        return false;
    };
    let mut head = [0u8; 256];
    let n = file.read(&mut head).unwrap_or(0);
    if n >= 4 && head[..4] == [0x7f, b'E', b'L', b'F'] {
        return false;
    }
    let prefix = String::from_utf8_lossy(&head[..n]);
    let first_line = prefix.lines().next().unwrap_or("");
    if let Some(shebang) = first_line.strip_prefix("#!") {
        return shebang.contains("node")
            || shebang.contains("bun")
            || shebang.contains("deno")
            || shebang.contains("eno")
            || shebang.contains("tsx");
    }
    false
}

/// Executes a resolved `.bin` executable either directly in `EnoRuntime` or as a subprocess.
pub async fn exec_bin_target(
    bin_path: &Path,
    extra_args: &[String],
    force_module: Option<bool>,
    check_only: bool,
    color_mode: ColorMode,
) -> Result<()> {
    let canonical = fs::canonicalize(bin_path).unwrap_or_else(|_| bin_path.to_path_buf());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let _shim = install_runtime_path_shims(&collect_ancestor_bin_dirs(&cwd))?;

    if is_eno_executable_script(&canonical) {
        let mut full_args = vec![canonical.to_string_lossy().into_owned()];
        full_args.extend(extra_args.iter().cloned());
        let runtime = EnoRuntime::new(RuntimeConfig {
            args: full_args,
            color_mode,
        })?;
        let res = if check_only {
            runtime.check_file(&canonical, force_module)
        } else {
            runtime.run_file(&canonical, force_module).await
        };
        runtime.shutdown().await;
        return res;
    }

    let mut cmd = Command::new(bin_path);
    cmd.args(extra_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = cmd
        .status()
        .with_context(|| format!("Failed to execute '{}'", bin_path.display()))?;
    if !status.success() {
        return Err(anyhow!(ChildExitError(status.code().unwrap_or(1))));
    }
    Ok(())
}

/// Runs a `package.json` `"scripts.<name>"` lifecycle (including `pre`/`post` hooks) with Eno shims.
pub async fn run_package_script(
    pkg_dir: &Path,
    pkg_json: &Value,
    name: &str,
    extra_args: &[String],
) -> Result<()> {
    let Some(script) = get_package_script(pkg_json, name) else {
        bail!("Missing script '{name}' in '{}'", pkg_dir.join("package.json").display());
    };

    let init_cwd = std::env::current_dir().unwrap_or_else(|_| pkg_dir.to_path_buf());
    let bin_dirs = collect_ancestor_bin_dirs(pkg_dir);
    let _shim = install_runtime_path_shims(&bin_dirs)?;

    let pre_name = format!("pre{name}");
    if let Some(pre) = get_package_script(pkg_json, &pre_name) {
        run_shell_step(pkg_dir, pkg_json, &pre_name, &pre, &[], &init_cwd)?;
    }

    run_shell_step(pkg_dir, pkg_json, name, &script, extra_args, &init_cwd)?;

    let post_name = format!("post{name}");
    if let Some(post) = get_package_script(pkg_json, &post_name) {
        run_shell_step(pkg_dir, pkg_json, &post_name, &post, &[], &init_cwd)?;
    }

    Ok(())
}

/// Executes a command defined in `eno.json` / `eno.jsonc` / `eno.toml` `"tasks"` with Eno PATH shims.
pub fn run_project_task(
    project_dir: &Path,
    task_name: &str,
    command_str: &str,
    extra_args: &[String],
) -> Result<()> {
    let init_cwd = std::env::current_dir().unwrap_or_else(|_| project_dir.to_path_buf());
    let bin_dirs = collect_ancestor_bin_dirs(project_dir);
    let _shim = install_runtime_path_shims(&bin_dirs)?;
    run_shell_step_inner(
        project_dir,
        &Value::Null,
        task_name,
        command_str,
        extra_args,
        &init_cwd,
        Some(task_name),
    )
}

#[cfg(not(windows))]
fn shell_quote_arg(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(&b))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn shell_quote_arg(s: &str) -> String {
    let cleaned = s.replace(['\0', '\r', '\n'], " ");
    if !cleaned.is_empty()
        && cleaned
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"./_-:".contains(&b))
    {
        return cleaned;
    }
    let mut out = String::with_capacity(cleaned.len() + 8);
    for ch in cleaned.chars() {
        if matches!(
            ch,
            '&' | '|' | '<' | '>' | '^' | '(' | ')' | '%' | '!' | ';' | '"' | ' ' | '\t'
        ) {
            out.push('^');
        }
        out.push(ch);
    }
    out
}

fn run_shell_step(
    pkg_dir: &Path,
    pkg_json: &Value,
    event: &str,
    script: &str,
    extra_args: &[String],
    init_cwd: &Path,
) -> Result<()> {
    run_shell_step_inner(pkg_dir, pkg_json, event, script, extra_args, init_cwd, None)
}

fn run_shell_step_inner(
    pkg_dir: &Path,
    pkg_json: &Value,
    event: &str,
    script: &str,
    extra_args: &[String],
    init_cwd: &Path,
    active_task: Option<&str>,
) -> Result<()> {
    let mut full_cmd = script.to_string();
    for a in extra_args {
        full_cmd.push(' ');
        full_cmd.push_str(&shell_quote_arg(a));
    }

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", &full_cmd]);
        c
    } else {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", &full_cmd]);
        c
    };

    cmd.current_dir(pkg_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .env("npm_lifecycle_event", event)
        .env("npm_lifecycle_script", script)
        .env("INIT_CWD", init_cwd);

    if let Some(task) = active_task {
        cmd.env("ENO_ACTIVE_TASK", task);
    }
    if let Ok(exe) = std::env::current_exe() {
        cmd.env("npm_execpath", exe);
    }
    if let Some(name) = pkg_json.get("name").and_then(|v| v.as_str()) {
        cmd.env("npm_package_name", name);
    }
    if let Some(ver) = pkg_json.get("version").and_then(|v| v.as_str()) {
        cmd.env("npm_package_version", ver);
    }

    let status = cmd
        .status()
        .with_context(|| format!("Failed to run script '{event}'"))?;
    if !status.success() {
        return Err(anyhow!(ChildExitError(status.code().unwrap_or(1))));
    }
    Ok(())
}

// ============================================================================
// Tarball (.tgz) Extractor & Integrity Verification
// ============================================================================

const MAX_TAR_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TAR_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

fn parse_tar_num(field: &[u8]) -> u64 {
    if !field.is_empty() && (field[0] & 0x80) != 0 {
        let mut acc: u64 = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            acc = acc.saturating_mul(256) | u64::from(b);
        }
        return acc;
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
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn parse_pax_records(data: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let rest = &data[pos..];
        let Some(space) = rest.iter().position(|&b| b == b' ') else {
            break;
        };
        let len_str = std::str::from_utf8(&rest[..space]).unwrap_or("0");
        let rec_len = len_str.parse::<usize>().unwrap_or(0);
        if rec_len <= space + 1 || rec_len > rest.len() {
            break;
        }
        let body = &rest[space + 1..rec_len];
        let trimmed = body.strip_suffix(b"\n").unwrap_or(body);
        if let Some((k, v)) = String::from_utf8_lossy(trimmed).split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
        pos += rec_len;
    }
    map
}

fn sanitize_tar_rel_path(raw: &str) -> Option<PathBuf> {
    if raw.contains('\0') {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    let mut stripped = normalized.as_str();
    while let Some(next) = stripped.strip_prefix("./") {
        stripped = next;
    }
    if stripped.starts_with('/') {
        return None;
    }
    let (_, rest) = stripped.split_once('/')?;
    if rest.is_empty() {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(rest).components() {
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

fn ensure_no_symlink_components(dest_dir: &Path, rel: &Path) -> Result<()> {
    let mut cur = dest_dir.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                bail!(
                    "Refusing tarball write through symlinked path '{}'",
                    cur.display()
                );
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Validates that a symlink `linkname` placed at `link_rel` stays strictly inside `dest_dir`.
fn is_safe_relative_symlink(link_rel: &Path, linkname: &str) -> bool {
    if linkname.is_empty() || linkname.contains('\0') || linkname.starts_with('/') || linkname.starts_with('\\') {
        return false;
    }
    let normalized = linkname.replace('\\', "/");
    let mut depth: i32 = link_rel
        .parent()
        .map(|p| p.components().count() as i32)
        .unwrap_or(0);
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Extracts an npm `.tgz` archive into `dest_dir`, stripping the leading `package/` component.
pub fn extract_npm_tarball(tgz_bytes: &[u8], dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir)?;
    let mut decoder = GzDecoder::new(Cursor::new(tgz_bytes));
    let mut hdr = [0u8; 512];
    let mut total_bytes: u64 = 0;
    let mut next_long_name: Option<String> = None;
    let mut next_long_link: Option<String> = None;
    let mut next_pax: HashMap<String, String> = HashMap::new();

    loop {
        if let Err(e) = decoder.read_exact(&mut hdr) {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                break;
            }
            return Err(e.into());
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }

        let name_part = trim_nul_str(&hdr[0..100]);
        let prefix_part = trim_nul_str(&hdr[345..500]);
        let mode = parse_tar_num(&hdr[100..108]) as u32;
        let mut size = parse_tar_num(&hdr[124..136]);
        let typeflag = hdr[156];
        let mut linkname = trim_nul_str(&hdr[157..257]);

        let mut full_name = if prefix_part.is_empty() {
            name_part
        } else {
            format!("{prefix_part}/{name_part}")
        };
        if let Some(ln) = next_long_name.take() {
            full_name = ln;
        }
        if let Some(ll) = next_long_link.take() {
            linkname = ll;
        }
        if let Some(pax_path) = next_pax.get("path") {
            full_name = pax_path.clone();
        }
        if let Some(pax_link) = next_pax.get("linkpath") {
            linkname = pax_link.clone();
        }
        if let Some(pax_size) = next_pax.get("size").and_then(|s| s.parse::<u64>().ok()) {
            size = pax_size;
        }

        if size > MAX_TAR_ENTRY_BYTES {
            bail!("Tarball entry '{full_name}' exceeds maximum entry size ({size} bytes)");
        }
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or_else(|| anyhow!("Tarball size overflow"))?;
        if total_bytes > MAX_TAR_TOTAL_BYTES {
            bail!("Tarball exceeds maximum decompressed size ({MAX_TAR_TOTAL_BYTES} bytes)");
        }

        let mut content = Vec::with_capacity(size.min(64 * 1024) as usize);
        if size > 0 {
            let read_n = (&mut decoder).take(size).read_to_end(&mut content)?;
            if read_n as u64 != size {
                bail!("Unexpected EOF reading tarball entry '{full_name}'");
            }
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
                next_long_link = Some(trim_nul_str(&content));
                continue;
            }
            _ => {
                next_pax.clear();
            }
        }

        let Some(rel) = sanitize_tar_rel_path(&full_name) else {
            continue;
        };
        ensure_no_symlink_components(dest_dir, &rel)?;
        let target_path = dest_dir.join(&rel);

        match typeflag {
            b'5' => {
                fs::create_dir_all(&target_path)?;
            }
            b'2' => {
                if !is_safe_relative_symlink(&rel, &linkname) {
                    bail!(
                        "Refusing unsafe tarball symlink '{full_name}' -> '{linkname}'"
                    );
                }
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                #[cfg(unix)]
                {
                    let _ = fs::remove_file(&target_path);
                    std::os::unix::fs::symlink(&linkname, &target_path)?;
                }
            }
            b'1' => {
                let Some(link_rel) = sanitize_tar_rel_path(&linkname) else {
                    bail!("Refusing unsafe tarball hardlink '{full_name}' -> '{linkname}'");
                };
                ensure_no_symlink_components(dest_dir, &link_rel)?;
                let src = dest_dir.join(link_rel);
                if let Ok(meta) = fs::symlink_metadata(&src) {
                    if !meta.file_type().is_symlink() && meta.is_file() {
                        if let Some(parent) = target_path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let _ = fs::remove_file(&target_path);
                        let _ = fs::hard_link(&src, &target_path);
                    }
                }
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

/// Verifies an npm SRI integrity digest (`sha512-...` or `sha256-...`) against tarball bytes.
pub fn verify_sri_integrity(bytes: &[u8], integrity: &str) -> Result<()> {
    let tokens: Vec<&str> = integrity.split_whitespace().collect();
    if tokens.is_empty() {
        bail!("Missing SRI integrity checksum for tarball");
    }
    let mut saw_supported = false;
    let mut any_error: Option<anyhow::Error> = None;
    for token in &tokens {
        if let Some(b64) = token.strip_prefix("sha512-") {
            saw_supported = true;
            match BASE64.decode(b64.as_bytes()) {
                Ok(expected) if Sha512::digest(bytes).as_slice() == expected.as_slice() => {
                    return Ok(());
                }
                Ok(_) => any_error = Some(anyhow!("Tarball sha512 integrity mismatch")),
                Err(e) => {
                    any_error = Some(anyhow!("Invalid sha512 integrity encoding: {e}"))
                }
            }
        } else if let Some(b64) = token.strip_prefix("sha256-") {
            saw_supported = true;
            match BASE64.decode(b64.as_bytes()) {
                Ok(expected) if Sha256::digest(bytes).as_slice() == expected.as_slice() => {
                    return Ok(());
                }
                Ok(_) => any_error = Some(anyhow!("Tarball sha256 integrity mismatch")),
                Err(e) => {
                    any_error = Some(anyhow!("Invalid sha256 integrity encoding: {e}"))
                }
            }
        }
    }
    if let Some(err) = any_error {
        return Err(err);
    }
    if !saw_supported {
        bail!("No supported SRI digest (sha512/sha256) found in '{integrity}'");
    }
    unreachable!()
}

// ============================================================================
// Npm Registry Client, Platform Filter, Lockfile, and Dependency Installer
// ============================================================================

fn current_npm_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

fn current_npm_cpu() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

fn matches_npm_filter_list(list: Option<&Value>, actual: &str) -> bool {
    let Some(arr) = list.and_then(|v| v.as_array()) else {
        return true;
    };
    let strs: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
    if strs.is_empty() {
        return true;
    }
    let has_pos = strs.iter().any(|s| !s.starts_with('!'));
    for item in &strs {
        if let Some(neg) = item.strip_prefix('!') {
            if neg == actual {
                return false;
            }
        }
    }
    if !has_pos {
        return true;
    }
    strs.iter().any(|&s| s == actual)
}

fn platform_matches(meta: &Value) -> bool {
    matches_npm_filter_list(meta.get("os"), current_npm_os())
        && matches_npm_filter_list(meta.get("cpu"), current_npm_cpu())
}

fn resolve_registry_url(project_dir: &Path) -> String {
    if let Ok(env_reg) = std::env::var("ENO_NPM_REGISTRY").or_else(|_| std::env::var("npm_config_registry")) {
        if !env_reg.trim().is_empty() {
            return env_reg.trim_end_matches('/').to_string();
        }
    }
    let mut candidates = vec![project_dir.join(".npmrc")];
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".npmrc"));
    }
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(path) {
            for line in raw.lines() {
                let line = line.trim();
                if line.starts_with('#') || line.starts_with(';') {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("registry=") {
                    let trimmed = rest.trim().trim_matches('"').trim_end_matches('/');
                    if !trimmed.is_empty() {
                        return trimmed.to_string();
                    }
                }
            }
        }
    }
    "https://registry.npmjs.org".to_string()
}

fn eno_cache_root() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("eno");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache").join("eno");
    }
    std::env::temp_dir().join("eno-cache")
}

async fn http_get_bytes(url: &str, accept: Option<&str>) -> Result<Vec<u8>> {
    let mut headers = vec![("User-Agent".to_string(), "eno-cli/0.1.0".to_string())];
    if let Some(acc) = accept {
        headers.push(("Accept".to_string(), acc.to_string()));
    }
    let resp = send_http_request(url, "GET", &headers, &[])
        .await
        .map_err(|e| anyhow!("{e}"))?;
    if resp.status >= 400 {
        bail!("HTTP {} fetching {}", resp.status, url);
    }
    let is_gzip = resp
        .headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-encoding") && v.to_ascii_lowercase().contains("gzip"));
    if is_gzip {
        let mut gz = GzDecoder::new(Cursor::new(&resp.body));
        let mut out = Vec::new();
        gz.read_to_end(&mut out)?;
        Ok(out)
    } else {
        Ok(resp.body)
    }
}

fn encode_registry_pkg_name(name: &str) -> String {
    if name.starts_with('@') {
        name.replace('/', "%2f")
    } else {
        name.to_string()
    }
}

async fn fetch_packument(
    registry: &str,
    pkg_name: &str,
    cache: &RefCell<HashMap<String, Value>>,
) -> Result<Value> {
    if let Some(cached) = cache.borrow().get(pkg_name) {
        return Ok(cached.clone());
    }
    let encoded = encode_registry_pkg_name(pkg_name);
    let url = format!("{registry}/{encoded}");
    let bytes = http_get_bytes(&url, Some("application/vnd.npm.install-v1+json, application/json")).await?;
    let val: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("Invalid registry JSON for '{pkg_name}'"))?;
    cache.borrow_mut().insert(pkg_name.to_string(), val.clone());
    Ok(val)
}

#[derive(Clone, Debug)]
struct PlannedPkg {
    rel_path: String,
    name: String,
    version: String,
    resolved: String,
    integrity: String,
    dev: bool,
    optional: bool,
    dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
    bin: BTreeMap<String, String>,
    os: Option<Value>,
    cpu: Option<Value>,
}

fn extract_bin_map(pkg_name: &str, bin_val: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    match bin_val {
        Some(Value::String(path)) => {
            let cmd_name = pkg_name
                .rsplit('/')
                .next()
                .unwrap_or(pkg_name)
                .to_string();
            out.insert(cmd_name, path.clone());
        }
        Some(Value::Object(map)) => {
            for (k, v) in map {
                if let Some(p) = v.as_str() {
                    out.insert(k.clone(), p.to_string());
                }
            }
        }
        _ => {}
    }
    out
}

fn string_map_from_value(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

fn pkg_name_from_lock_key(key: &str) -> String {
    match key.rsplit_once("node_modules/") {
        Some((_, name)) => name.to_string(),
        None => key.to_string(),
    }
}

/// Checks if `package-lock.json` root `packages[""]` matches `package.json` dependency specs.
fn lockfile_matches_package_json(lock: &Value, pkg_json: &Value) -> bool {
    let Some(root_entry) = lock.get("packages").and_then(|p| p.get("")) else {
        return lock.get("dependencies").is_some();
    };
    for section in ["dependencies", "devDependencies", "optionalDependencies"] {
        let pkg_sec = string_map_from_value(pkg_json.get(section));
        let lock_sec = string_map_from_value(root_entry.get(section));
        if pkg_sec != lock_sec {
            return false;
        }
    }
    true
}

fn collect_v1_deps(
    deps_obj: &Map<String, Value>,
    prefix: &str,
    out: &mut BTreeMap<String, PlannedPkg>,
) {
    for (name, entry) in deps_obj {
        if !is_valid_npm_pkg_name(name) {
            continue;
        }
        let rel = if prefix.is_empty() {
            format!("node_modules/{name}")
        } else {
            format!("{prefix}/node_modules/{name}")
        };
        if !is_safe_node_modules_rel_path(&rel) {
            continue;
        }
        let version = entry
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let resolved = entry
            .get("resolved")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let integrity = entry
            .get("integrity")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let dev = entry.get("dev").and_then(|v| v.as_bool()).unwrap_or(false);
        let optional = entry
            .get("optional")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !resolved.is_empty() {
            out.insert(
                rel.clone(),
                PlannedPkg {
                    rel_path: rel.clone(),
                    name: name.clone(),
                    version,
                    resolved,
                    integrity,
                    dev,
                    optional,
                    dependencies: string_map_from_value(entry.get("requires")),
                    optional_dependencies: BTreeMap::new(),
                    bin: BTreeMap::new(),
                    os: None,
                    cpu: None,
                },
            );
        }
        if let Some(nested) = entry.get("dependencies").and_then(|v| v.as_object()) {
            collect_v1_deps(nested, &rel, out);
        }
    }
}

fn plan_from_lockfile(lock: &Value) -> BTreeMap<String, PlannedPkg> {
    let mut plan = BTreeMap::new();
    if let Some(packages) = lock.get("packages").and_then(|v| v.as_object()) {
        for (key, entry) in packages {
            if key.is_empty() || !is_safe_node_modules_rel_path(key) {
                continue;
            }
            if entry.get("link").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(resolved) = entry.get("resolved").and_then(|v| v.as_str()) else {
                continue;
            };
            let optional = entry
                .get("optional")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if optional && !platform_matches(entry) {
                continue;
            }
            let name = entry
                .get("name")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| pkg_name_from_lock_key(key));
            let version = entry
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let integrity = entry
                .get("integrity")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            plan.insert(
                key.clone(),
                PlannedPkg {
                    rel_path: key.clone(),
                    name: name.clone(),
                    version,
                    resolved: resolved.to_string(),
                    integrity,
                    dev: entry.get("dev").and_then(|v| v.as_bool()).unwrap_or(false),
                    optional,
                    dependencies: string_map_from_value(entry.get("dependencies")),
                    optional_dependencies: string_map_from_value(entry.get("optionalDependencies")),
                    bin: extract_bin_map(&name, entry.get("bin")),
                    os: entry.get("os").cloned(),
                    cpu: entry.get("cpu").cloned(),
                },
            );
        }
        return plan;
    }

    if let Some(deps) = lock.get("dependencies").and_then(|v| v.as_object()) {
        collect_v1_deps(deps, "", &mut plan);
    }
    plan
}

fn select_version<'a>(packument: &'a Value, range: &str) -> Result<(String, &'a Value)> {
    let trimmed = strip_workspace_or_npm_prefix(range);
    let versions = packument
        .get("versions")
        .and_then(|v| v.as_object())
        .ok_or_else(|| anyhow!("Packument missing 'versions' map"))?;

    // Exact dist-tag match (`latest`, `next`, `beta`, etc.)
    if let Some(tag_ver) = packument
        .get("dist-tags")
        .and_then(|d| d.get(trimmed))
        .and_then(|v| v.as_str())
    {
        if let Some(obj) = versions.get(tag_ver) {
            return Ok((tag_ver.to_string(), obj));
        }
    }

    if matches!(trimmed, "" | "*" | "latest") {
        if let Some(latest_ver) = packument
            .get("dist-tags")
            .and_then(|d| d.get("latest"))
            .and_then(|v| v.as_str())
        {
            if let Some(obj) = versions.get(latest_ver) {
                return Ok((latest_ver.to_string(), obj));
            }
        }
    }

    let mut best: Option<(SemVer, String, &'a Value)> = None;
    for (ver_str, meta) in versions {
        let Some(sv) = parse_semver(ver_str) else {
            continue;
        };
        if semver_satisfies(&sv, trimmed) {
            let take = best
                .as_ref()
                .is_none_or(|(cur, _, _)| sv > *cur);
            if take {
                best = Some((sv, ver_str.clone(), meta));
            }
        }
    }

    best.map(|(_, s, m)| (s, m))
        .ok_or_else(|| anyhow!("No matching version for range '{range}'"))
}

fn ancestor_nm_keys(parent_rel: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if !parent_rel.is_empty() {
        let mut cur = parent_rel;
        loop {
            paths.push(format!("{cur}/node_modules"));
            if let Some(idx) = cur.rfind("/node_modules/") {
                cur = &cur[..idx];
            } else {
                break;
            }
        }
    }
    paths.push("node_modules".to_string());
    paths
}

fn find_compatible_placed(
    placed: &BTreeMap<String, PlannedPkg>,
    parent_rel: &str,
    pkg_name: &str,
    range: &str,
) -> Option<String> {
    for nm in ancestor_nm_keys(parent_rel) {
        let key = format!("{nm}/{pkg_name}");
        if let Some(existing) = placed.get(&key) {
            if let Some(sv) = parse_semver(&existing.version) {
                if semver_satisfies(&sv, range) {
                    return Some(key);
                }
            }
        }
    }
    None
}

async fn resolve_dependency_graph(
    registry: &str,
    pkg_json: &Value,
    pack_cache: &RefCell<HashMap<String, Value>>,
) -> Result<BTreeMap<String, PlannedPkg>> {
    let mut placed: BTreeMap<String, PlannedPkg> = BTreeMap::new();
    let mut expanded: BTreeSet<(String, String)> = BTreeSet::new();

    #[derive(Clone)]
    struct Edge {
        parent_rel: String,
        install_name: String,
        range: String,
        dev: bool,
        optional: bool,
    }

    let mut queue: VecDeque<Edge> = VecDeque::new();
    for (name, range) in string_map_from_value(pkg_json.get("dependencies")) {
        queue.push_back(Edge {
            parent_rel: String::new(),
            install_name: name,
            range,
            dev: false,
            optional: false,
        });
    }
    for (name, range) in string_map_from_value(pkg_json.get("optionalDependencies")) {
        queue.push_back(Edge {
            parent_rel: String::new(),
            install_name: name,
            range,
            dev: false,
            optional: true,
        });
    }
    for (name, range) in string_map_from_value(pkg_json.get("devDependencies")) {
        queue.push_back(Edge {
            parent_rel: String::new(),
            install_name: name,
            range,
            dev: true,
            optional: false,
        });
    }

    while let Some(edge) = queue.pop_front() {
        let (install_name, reg_name, real_range) = resolve_spec_target(&edge.install_name, &edge.range);

        if let Some(existing_key) =
            find_compatible_placed(&placed, &edge.parent_rel, &install_name, &real_range)
        {
            if let Some(p) = placed.get_mut(&existing_key) {
                if !edge.dev {
                    p.dev = false;
                }
                if !edge.optional {
                    p.optional = false;
                }
            }
            continue;
        }

        let packument = match fetch_packument(registry, &reg_name, pack_cache).await {
            Ok(p) => p,
            Err(e) if edge.optional => {
                let _ = e;
                continue;
            }
            Err(e) => return Err(e),
        };

        let (version, meta) = match select_version(&packument, &real_range) {
            Ok(pair) => pair,
            Err(e) if edge.optional => {
                let _ = e;
                continue;
            }
            Err(e) => return Err(anyhow!("{reg_name}@{real_range}: {e}")),
        };

        if edge.optional && !platform_matches(meta) {
            continue;
        }

        let resolved = meta
            .get("dist")
            .and_then(|d| d.get("tarball"))
            .and_then(|t| t.as_str())
            .ok_or_else(|| anyhow!("Missing dist.tarball for {reg_name}@{version}"))?
            .to_string();
        let integrity = meta
            .get("dist")
            .and_then(|d| d.get("integrity"))
            .and_then(|i| i.as_str())
            .unwrap_or("")
            .to_string();

        let root_key = format!("node_modules/{install_name}");
        let target_key = if !placed.contains_key(&root_key) {
            root_key
        } else if edge.parent_rel.is_empty() {
            root_key
        } else {
            format!("{}/node_modules/{install_name}", edge.parent_rel)
        };

        let deps = string_map_from_value(meta.get("dependencies"));
        let opt_deps = string_map_from_value(meta.get("optionalDependencies"));
        let peer_deps = string_map_from_value(meta.get("peerDependencies"));
        let peer_meta = meta.get("peerDependenciesMeta").and_then(|v| v.as_object());

        let entry = PlannedPkg {
            rel_path: target_key.clone(),
            name: install_name.clone(),
            version: version.clone(),
            resolved,
            integrity,
            dev: edge.dev,
            optional: edge.optional,
            dependencies: deps.clone(),
            optional_dependencies: opt_deps.clone(),
            bin: extract_bin_map(&install_name, meta.get("bin")),
            os: meta.get("os").cloned(),
            cpu: meta.get("cpu").cloned(),
        };
        placed.insert(target_key.clone(), entry);

        if expanded.insert((target_key.clone(), version)) {
            for (dep_name, dep_range) in deps {
                let is_opt = opt_deps.contains_key(&dep_name);
                queue.push_back(Edge {
                    parent_rel: target_key.clone(),
                    install_name: dep_name,
                    range: dep_range,
                    dev: edge.dev,
                    optional: edge.optional || is_opt,
                });
            }
            for (opt_name, opt_range) in opt_deps {
                queue.push_back(Edge {
                    parent_rel: target_key.clone(),
                    install_name: opt_name,
                    range: opt_range,
                    dev: edge.dev,
                    optional: true,
                });
            }
            for (peer_name, peer_range) in peer_deps {
                let peer_optional = peer_meta
                    .and_then(|m| m.get(&peer_name))
                    .and_then(|o| o.get("optional"))
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                if peer_optional {
                    continue;
                }
                if find_compatible_placed(&placed, &target_key, &peer_name, &peer_range).is_none() {
                    queue.push_back(Edge {
                        parent_rel: target_key.clone(),
                        install_name: peer_name,
                        range: peer_range,
                        dev: edge.dev,
                        optional: false,
                    });
                }
            }
        }
    }

    Ok(placed)
}

fn format_lockfile(pkg_json: &Value, plan: &BTreeMap<String, PlannedPkg>) -> Value {
    let mut packages = Map::new();

    let mut root_entry = Map::new();
    if let Some(n) = pkg_json.get("name") {
        root_entry.insert("name".into(), n.clone());
    }
    if let Some(v) = pkg_json.get("version") {
        root_entry.insert("version".into(), v.clone());
    }
    for sec in ["dependencies", "devDependencies", "optionalDependencies"] {
        if let Some(obj) = pkg_json.get(sec).filter(|v| v.as_object().is_some_and(|m| !m.is_empty())) {
            root_entry.insert(sec.into(), obj.clone());
        }
    }
    packages.insert(String::new(), Value::Object(root_entry));

    for (rel, pkg) in plan {
        let mut obj = Map::new();
        obj.insert("version".into(), Value::String(pkg.version.clone()));
        obj.insert("resolved".into(), Value::String(pkg.resolved.clone()));
        if !pkg.integrity.is_empty() {
            obj.insert("integrity".into(), Value::String(pkg.integrity.clone()));
        }
        if pkg.dev {
            obj.insert("dev".into(), Value::Bool(true));
        }
        if pkg.optional {
            obj.insert("optional".into(), Value::Bool(true));
        }
        if !pkg.dependencies.is_empty() {
            obj.insert("dependencies".into(), json!(pkg.dependencies));
        }
        if !pkg.optional_dependencies.is_empty() {
            obj.insert(
                "optionalDependencies".into(),
                json!(pkg.optional_dependencies),
            );
        }
        if !pkg.bin.is_empty() {
            obj.insert("bin".into(), json!(pkg.bin));
        }
        if let Some(os) = &pkg.os {
            obj.insert("os".into(), os.clone());
        }
        if let Some(cpu) = &pkg.cpu {
            obj.insert("cpu".into(), cpu.clone());
        }
        packages.insert(rel.clone(), Value::Object(obj));
    }

    let mut root = Map::new();
    if let Some(n) = pkg_json.get("name") {
        root.insert("name".into(), n.clone());
    }
    if let Some(v) = pkg_json.get("version") {
        root.insert("version".into(), v.clone());
    }
    root.insert("lockfileVersion".into(), json!(3));
    root.insert("requires".into(), json!(true));
    root.insert("packages".into(), Value::Object(packages));
    Value::Object(root)
}

fn is_already_installed(dest: &Path, expected_name: &str, expected_ver: &str) -> bool {
    let pj = dest.join("package.json");
    let Ok(raw) = fs::read_to_string(pj) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let ver_ok = val.get("version").and_then(|v| v.as_str()) == Some(expected_ver);
    if !ver_ok {
        return false;
    }
    if let Some(name) = val.get("name").and_then(|v| v.as_str()) {
        // Alias packages keep their real upstream name in extracted package.json.
        let _ = (name, expected_name);
    }
    true
}

fn cached_tarball_path(url: &str) -> PathBuf {
    let digest = hex::encode(Sha256::digest(url.as_bytes()));
    eno_cache_root().join("tarballs").join(format!("{digest}.tgz"))
}

async fn download_and_install_one(pkg: &PlannedPkg, project_dir: &Path) -> Result<()> {
    if !is_safe_node_modules_rel_path(&pkg.rel_path) {
        bail!("Unsafe package install path '{}'", pkg.rel_path);
    }
    let dest = project_dir.join(&pkg.rel_path);
    if is_already_installed(&dest, &pkg.name, &pkg.version) {
        return Ok(());
    }

    let cache_path = cached_tarball_path(&pkg.resolved);
    let tgz_bytes = if cache_path.is_file() {
        let cached = fs::read(&cache_path)?;
        if verify_sri_integrity(&cached, &pkg.integrity).is_ok() {
            cached
        } else {
            let fresh = http_get_bytes(&pkg.resolved, None).await?;
            verify_sri_integrity(&fresh, &pkg.integrity)?;
            if let Some(p) = cache_path.parent() {
                let _ = fs::create_dir_all(p);
            }
            let _ = fs::write(&cache_path, &fresh);
            fresh
        }
    } else {
        let fresh = http_get_bytes(&pkg.resolved, None).await?;
        verify_sri_integrity(&fresh, &pkg.integrity)?;
        if let Some(p) = cache_path.parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::write(&cache_path, &fresh);
        fresh
    };

    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    extract_npm_tarball(&tgz_bytes, &dest)?;
    Ok(())
}

fn link_bin_entries(project_dir: &Path, plan: &BTreeMap<String, PlannedPkg>) -> Result<()> {
    for (rel, pkg) in plan {
        let pkg_dir = project_dir.join(rel);
        if !pkg_dir.is_dir() {
            continue;
        }
        let mut bins = pkg.bin.clone();
        if bins.is_empty() {
            if let Ok(raw) = fs::read_to_string(pkg_dir.join("package.json")) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    bins = extract_bin_map(&pkg.name, val.get("bin"));
                }
            }
        }
        if bins.is_empty() {
            continue;
        }
        let Some((nm_prefix, _)) = rel.rsplit_once('/') else {
            continue;
        };
        let nm_dir = if let Some(idx) = rel.rfind("node_modules/") {
            let _ = nm_prefix;
            project_dir.join(&rel[..idx]).join("node_modules")
        } else {
            project_dir.join("node_modules")
        };
        let bin_dir = nm_dir.join(".bin");
        fs::create_dir_all(&bin_dir)?;

        for (cmd, rel_target) in bins {
            if !is_valid_bin_cmd(&cmd) {
                continue;
            }
            let Some(clean_target) = sanitize_rel_subpath(&rel_target) else {
                continue;
            };
            let abs_target = pkg_dir.join(&clean_target);
            if !abs_target.exists() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&abs_target) {
                    let mut perms = meta.permissions();
                    perms.set_mode(perms.mode() | 0o111);
                    let _ = fs::set_permissions(&abs_target, perms);
                }
                let link_path = bin_dir.join(&cmd);
                let _ = fs::remove_file(&link_path);
                let rel_link = if let Some(pkg_rel_from_nm) = pkg_dir.strip_prefix(&nm_dir).ok() {
                    Path::new("..").join(pkg_rel_from_nm).join(&clean_target)
                } else {
                    abs_target.clone()
                };
                std::os::unix::fs::symlink(rel_link, &link_path)?;
            }
        }
    }
    Ok(())
}

fn collect_installed_package_dirs(nm_dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(nm_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if name.starts_with('@') {
            if let Ok(scoped) = fs::read_dir(&path) {
                for sub in scoped.flatten() {
                    let sub_name = sub.file_name().to_string_lossy().into_owned();
                    let sub_path = sub.path();
                    if sub_path.is_dir() {
                        let rel = format!("{prefix}/{name}/{sub_name}");
                        out.push((rel.clone(), sub_path.clone()));
                        let nested = sub_path.join("node_modules");
                        if nested.is_dir() {
                            collect_installed_package_dirs(
                                &nested,
                                &format!("{rel}/node_modules"),
                                out,
                            );
                        }
                    }
                }
            }
        } else {
            let rel = format!("{prefix}/{name}");
            out.push((rel.clone(), path.clone()));
            let nested = path.join("node_modules");
            if nested.is_dir() {
                collect_installed_package_dirs(&nested, &format!("{rel}/node_modules"), out);
            }
        }
    }
}

fn prune_extraneous(project_dir: &Path, plan: &BTreeMap<String, PlannedPkg>) {
    let nm = project_dir.join("node_modules");
    if !nm.is_dir() {
        return;
    }
    let _ = fs::remove_dir_all(nm.join(".bin"));
    let mut existing = Vec::new();
    collect_installed_package_dirs(&nm, "node_modules", &mut existing);
    for (rel, path) in existing.into_iter().rev() {
        if !plan.contains_key(&rel) {
            let _ = fs::remove_dir_all(path);
        }
    }
}

async fn apply_install_plan(
    project_dir: &Path,
    plan: &BTreeMap<String, PlannedPkg>,
) -> Result<()> {
    prune_extraneous(project_dir, plan);
    let sem = std::rc::Rc::new(Semaphore::new(8));
    let mut handles = Vec::with_capacity(plan.len());
    for pkg in plan.values().cloned() {
        let dir = project_dir.to_path_buf();
        let sem_c = sem.clone();
        handles.push(tokio::task::spawn_local(async move {
            let _permit = sem_c.acquire().await.map_err(|e| anyhow!("{e}"))?;
            match download_and_install_one(&pkg, &dir).await {
                Ok(()) => Ok(()),
                Err(_) if pkg.optional => Ok(()),
                Err(e) => Err(e),
            }
        }));
    }
    for h in handles {
        h.await.map_err(|e| anyhow!("{e}"))??;
    }
    link_bin_entries(project_dir, plan)?;
    Ok(())
}

fn read_or_create_package_json(dir: &Path) -> Result<(Value, bool)> {
    let pj_path = dir.join("package.json");
    if pj_path.is_file() {
        let raw = fs::read_to_string(&pj_path)?;
        let val = serde_json::from_str(&raw)
            .with_context(|| format!("Invalid JSON in '{}'", pj_path.display()))?;
        return Ok((val, false));
    }
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app")
        .to_string();
    Ok((
        json!({
            "name": name,
            "version": "1.0.0",
            "type": "module",
            "scripts": {}
        }),
        true,
    ))
}

fn write_json_pretty(path: &Path, val: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(val)?;
    text.push('\n');
    fs::write(path, text)?;
    Ok(())
}

/// Initializes a minimal `package.json` in the current working directory.
pub fn cmd_init(opts: InitOptions) -> Result<()> {
    let _ = opts.yes;
    let cwd = std::env::current_dir()?;
    let pj_path = cwd.join("package.json");
    if pj_path.exists() {
        println!("package.json already exists at {}", pj_path.display());
        return Ok(());
    }
    let (pj, _) = read_or_create_package_json(&cwd)?;
    write_json_pretty(&pj_path, &pj)?;
    println!("Wrote {}", pj_path.display());
    Ok(())
}

/// Executes `eno install` / `eno add`.
pub async fn cmd_install(opts: InstallOptions) -> Result<()> {
    let start = std::time::Instant::now();
    let cwd = std::env::current_dir()?;
    let project_dir = find_upward_package_json(&cwd)
        .map(|(d, _)| d)
        .unwrap_or_else(|| cwd.clone());

    let (mut pkg_json, created_pj) = read_or_create_package_json(&project_dir)?;
    let registry = resolve_registry_url(&project_dir);
    let pack_cache = RefCell::new(HashMap::new());
    let mut pkg_json_modified = created_pj;

    if !opts.specs.is_empty() {
        let target_section = if opts.dev {
            "devDependencies"
        } else if opts.optional {
            "optionalDependencies"
        } else {
            "dependencies"
        };

        let obj = pkg_json
            .as_object_mut()
            .ok_or_else(|| anyhow!("package.json must be a JSON object"))?;
        if !obj.contains_key(target_section) {
            obj.insert(target_section.into(), Value::Object(Map::new()));
        }

        for raw_spec in &opts.specs {
            let (pkg_name, range_opt) = split_pkg_spec(raw_spec)
                .ok_or_else(|| anyhow!("Invalid package specifier '{raw_spec}'"))?;
            let (_, reg_name, real_range) =
                resolve_spec_target(&pkg_name, range_opt.as_deref().unwrap_or("latest"));
            let pack = fetch_packument(&registry, &reg_name, &pack_cache).await?;
            let (selected_ver, _) = select_version(&pack, &real_range)?;
            let stored_range = if let Some(ref explicit) = range_opt {
                if explicit.starts_with("npm:") || explicit.starts_with('^') || explicit.starts_with('~') {
                    explicit.clone()
                } else if opts.exact {
                    selected_ver.clone()
                } else if parse_semver(explicit).is_some() {
                    explicit.clone()
                } else {
                    format!("^{selected_ver}")
                }
            } else if opts.exact {
                selected_ver.clone()
            } else {
                format!("^{selected_ver}")
            };

            let sec_map = obj
                .get_mut(target_section)
                .and_then(|v| v.as_object_mut())
                .ok_or_else(|| anyhow!("package.json '{target_section}' must be an object"))?;
            sec_map.insert(pkg_name, Value::String(stored_range));
            pkg_json_modified = true;
        }
    }

    let lock_path = project_dir.join("package-lock.json");
    let existing_lock: Option<Value> = if lock_path.is_file() {
        fs::read_to_string(&lock_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };

    let mut lock_in_sync = false;
    let plan = if let Some(ref lock) = existing_lock {
        if !pkg_json_modified && lockfile_matches_package_json(lock, &pkg_json) {
            lock_in_sync = true;
            plan_from_lockfile(lock)
        } else if opts.frozen_lockfile {
            bail!("package-lock.json is out of sync with package.json (--frozen-lockfile)");
        } else {
            resolve_dependency_graph(&registry, &pkg_json, &pack_cache).await?
        }
    } else if opts.frozen_lockfile {
        bail!("Missing package-lock.json (--frozen-lockfile)");
    } else {
        resolve_dependency_graph(&registry, &pkg_json, &pack_cache).await?
    };

    apply_install_plan(&project_dir, &plan).await?;

    if pkg_json_modified {
        write_json_pretty(&project_dir.join("package.json"), &pkg_json)?;
    }

    if !lock_in_sync {
        let lock_val = format_lockfile(&pkg_json, &plan);
        write_json_pretty(&lock_path, &lock_val)?;
    }
    let nm_lock = project_dir.join("node_modules").join(".package-lock.json");
    if let Some(p) = nm_lock.parent() {
        let _ = fs::create_dir_all(p);
    }
    let lock_val = format_lockfile(&pkg_json, &plan);
    let _ = write_json_pretty(&nm_lock, &lock_val);

    let elapsed = start.elapsed().as_secs_f32();
    println!(
        "eno install: installed {} package{} in {:.2}s",
        plan.len(),
        if plan.len() == 1 { "" } else { "s" },
        elapsed
    );
    Ok(())
}

/// Executes `eno ci` strictly from `package-lock.json`.
pub async fn cmd_ci() -> Result<()> {
    let start = std::time::Instant::now();
    let cwd = std::env::current_dir()?;
    let (project_dir, pkg_json) = find_upward_package_json(&cwd)
        .ok_or_else(|| anyhow!("eno ci requires a package.json"))?;
    let lock_path = project_dir.join("package-lock.json");
    if !lock_path.is_file() {
        bail!("eno ci requires a package-lock.json file at {}", lock_path.display());
    }
    let lock_raw = fs::read_to_string(&lock_path)?;
    let lock: Value = serde_json::from_str(&lock_raw)?;
    if !lockfile_matches_package_json(&lock, &pkg_json) {
        bail!("package-lock.json does not match package.json");
    }

    let nm = project_dir.join("node_modules");
    if nm.exists() {
        fs::remove_dir_all(&nm)?;
    }
    let plan = plan_from_lockfile(&lock);
    apply_install_plan(&project_dir, &plan).await?;
    let _ = write_json_pretty(&nm.join(".package-lock.json"), &lock);

    println!(
        "eno ci: installed {} package{} in {:.2}s",
        plan.len(),
        if plan.len() == 1 { "" } else { "s" },
        start.elapsed().as_secs_f32()
    );
    Ok(())
}

/// Removes one or more packages from `package.json`, `package-lock.json`, and `node_modules/`.
pub async fn cmd_remove(pkgs: &[String]) -> Result<()> {
    if pkgs.is_empty() {
        bail!("Specify at least one package name to remove");
    }
    let cwd = std::env::current_dir()?;
    let (project_dir, mut pkg_json) = find_upward_package_json(&cwd)
        .ok_or_else(|| anyhow!("No package.json found"))?;

    let mut removed_any = false;
    if let Some(obj) = pkg_json.as_object_mut() {
        for sec in ["dependencies", "devDependencies", "optionalDependencies"] {
            if let Some(map) = obj.get_mut(sec).and_then(|v| v.as_object_mut()) {
                for p in pkgs {
                    if map.remove(p).is_some() {
                        removed_any = true;
                    }
                }
            }
        }
    }
    if !removed_any {
        println!("No matching packages found in package.json");
        return Ok(());
    }

    write_json_pretty(&project_dir.join("package.json"), &pkg_json)?;
    let registry = resolve_registry_url(&project_dir);
    let pack_cache = RefCell::new(HashMap::new());
    let plan = resolve_dependency_graph(&registry, &pkg_json, &pack_cache).await?;
    apply_install_plan(&project_dir, &plan).await?;
    let lock_val = format_lockfile(&pkg_json, &plan);
    write_json_pretty(&project_dir.join("package-lock.json"), &lock_val)?;
    let _ = write_json_pretty(&project_dir.join("node_modules/.package-lock.json"), &lock_val);

    println!("eno remove: updated dependencies ({} remaining)", plan.len());
    Ok(())
}

/// Updates dependencies matching `package.json` ranges and rewrites `package-lock.json`.
pub async fn cmd_update(pkgs: &[String]) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let (project_dir, mut pkg_json) = find_upward_package_json(&cwd)
        .ok_or_else(|| anyhow!("No package.json found"))?;
    let registry = resolve_registry_url(&project_dir);
    let pack_cache = RefCell::new(HashMap::new());

    if !pkgs.is_empty() {
        if let Some(obj) = pkg_json.as_object_mut() {
            for sec in ["dependencies", "devDependencies", "optionalDependencies"] {
                if let Some(map) = obj.get_mut(sec).and_then(|v| v.as_object_mut()) {
                    for p in pkgs {
                        if let Some(existing) = map.get(p).and_then(|v| v.as_str()).map(ToString::to_string) {
                            let (_, reg_name, range) = resolve_spec_target(p, &existing);
                            let pack = fetch_packument(&registry, &reg_name, &pack_cache).await?;
                            let (ver, _) = select_version(&pack, &range)?;
                            let _ = ver;
                        }
                    }
                }
            }
        }
    }

    let plan = resolve_dependency_graph(&registry, &pkg_json, &pack_cache).await?;
    apply_install_plan(&project_dir, &plan).await?;
    let lock_val = format_lockfile(&pkg_json, &plan);
    write_json_pretty(&project_dir.join("package-lock.json"), &lock_val)?;
    let _ = write_json_pretty(&project_dir.join("node_modules/.package-lock.json"), &lock_val);

    println!("eno update: updated {} packages", plan.len());
    Ok(())
}

/// Executes a package binary (`eno x <pkg-or-bin> [args...]`), fetching into cache if needed.
pub async fn cmd_exec(
    package: &str,
    args: &[String],
    force_module: Option<bool>,
    color_mode: ColorMode,
) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let (pkg_name, ver_opt) = split_pkg_spec(package)
        .ok_or_else(|| anyhow!("Invalid package specifier '{package}'"))?;

    if ver_opt.is_none() {
        if let Some(local_bin) = find_bin_in_ancestors(&cwd, &pkg_name) {
            return exec_bin_target(&local_bin, args, force_module, false, color_mode).await;
        }
    }

    let project_dir = find_upward_package_json(&cwd)
        .map(|(d, _)| d)
        .unwrap_or_else(|| cwd.clone());
    let registry = resolve_registry_url(&project_dir);
    let pack_cache = RefCell::new(HashMap::new());
    let (_, reg_name, range) = resolve_spec_target(&pkg_name, ver_opt.as_deref().unwrap_or("latest"));
    let pack = fetch_packument(&registry, &reg_name, &pack_cache).await?;
    let (selected_ver, _) = select_version(&pack, &range)?;

    if !is_valid_npm_pkg_name(&reg_name)
        || selected_ver.contains("..")
        || selected_ver.contains('/')
        || selected_ver.contains('\\')
        || selected_ver.contains('\0')
    {
        bail!("Unsafe package version or name for dlx cache: '{reg_name}@{selected_ver}'");
    }
    let dlx_key = format!(
        "{}@{}",
        reg_name.replace('/', "_"),
        selected_ver
    );
    let dlx_dir = eno_cache_root().join("dlx").join(dlx_key);
    let synthetic_pj = json!({
        "name": "eno-dlx-tmp",
        "version": "1.0.0",
        "dependencies": {
            reg_name.clone(): selected_ver.clone()
        }
    });

    fs::create_dir_all(&dlx_dir)?;
    let plan = resolve_dependency_graph(&registry, &synthetic_pj, &pack_cache).await?;
    apply_install_plan(&dlx_dir, &plan).await?;

    let bin_cmd = pkg_name.rsplit('/').next().unwrap_or(&pkg_name);
    let bin_dir = dlx_dir.join("node_modules/.bin");
    let chosen_bin = if bin_dir.join(bin_cmd).exists() {
        bin_dir.join(bin_cmd)
    } else if let Some(first_bin) = fs::read_dir(&bin_dir)
        .ok()
        .and_then(|mut it| it.next())
        .and_then(|r| r.ok())
        .map(|e| e.path())
    {
        first_bin
    } else {
        bail!("Package '{reg_name}@{selected_ver}' exposes no executables in bin");
    };

    exec_bin_target(&chosen_bin, args, force_module, false, color_mode).await
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    #[test]
    fn semver_ordering_and_ranges() {
        let v123 = parse_semver("v1.2.3").unwrap();
        let v124 = parse_semver("1.2.4").unwrap();
        let v130 = parse_semver("1.3.0").unwrap();
        let v200 = parse_semver("2.0.0").unwrap();
        let v200_pre = parse_semver("2.0.0-alpha.1").unwrap();
        let v025 = parse_semver("0.2.5").unwrap();
        let v030 = parse_semver("0.3.0").unwrap();

        assert!(v200_pre < v200);
        assert!(semver_satisfies(&v124, "^1.2.3"));
        assert!(!semver_satisfies(&v200, "^1.2.3"));
        assert!(!semver_satisfies(&v200_pre, "^1.2.3"));
        assert!(semver_satisfies(&v124, "~1.2.3"));
        assert!(!semver_satisfies(&v130, "~1.2.3"));
        assert!(semver_satisfies(&v025, "^0.2.3"));
        assert!(!semver_satisfies(&v030, "^0.2.3"));
        assert!(semver_satisfies(&v123, "1.x || 2.0.0"));
        assert!(semver_satisfies(&v124, "1.2.0 - 1.3.0"));
        assert!(semver_satisfies(&v200_pre, ">=2.0.0-alpha.0 <2.0.1"));
    }

    #[test]
    fn split_spec_scoped_and_unscoped() {
        assert_eq!(
            split_pkg_spec("@astrojs/node@^9.0.0"),
            Some(("@astrojs/node".into(), Some("^9.0.0".into())))
        );
        assert_eq!(
            split_pkg_spec("@astrojs/node"),
            Some(("@astrojs/node".into(), None))
        );
        assert_eq!(
            split_pkg_spec("express@4.21.0"),
            Some(("express".into(), Some("4.21.0".into())))
        );
    }

    #[test]
    fn lockfile_v3_parsing_and_matching() {
        let pj = json!({
            "name": "demo",
            "version": "1.0.0",
            "dependencies": { "express": "^4.21.0" }
        });
        let lock = json!({
            "name": "demo",
            "version": "1.0.0",
            "lockfileVersion": 3,
            "packages": {
                "": {
                    "name": "demo",
                    "version": "1.0.0",
                    "dependencies": { "express": "^4.21.0" }
                },
                "node_modules/express": {
                    "version": "4.21.2",
                    "resolved": "https://registry.npmjs.org/express/-/express-4.21.2.tgz",
                    "integrity": "sha512-abc=",
                    "dependencies": { "accepts": "~1.3.8" }
                }
            }
        });
        assert!(lockfile_matches_package_json(&lock, &pj));
        let plan = plan_from_lockfile(&lock);
        assert_eq!(plan.len(), 1);
        let exp = plan.get("node_modules/express").unwrap();
        assert_eq!(exp.version, "4.21.2");
        assert_eq!(exp.dependencies.get("accepts").map(String::as_str), Some("~1.3.8"));
    }

    #[test]
    fn extract_ustar_tarball_strips_package_dir() {
        fn push_tar_entry(buf: &mut Vec<u8>, name: &str, mode: u32, body: &[u8]) {
            let mut hdr = [0u8; 512];
            hdr[..name.len()].copy_from_slice(name.as_bytes());
            let m = format!("{mode:07o}\0");
            hdr[100..108].copy_from_slice(m.as_bytes());
            hdr[108..116].copy_from_slice(b"0000000\0");
            hdr[116..124].copy_from_slice(b"0000000\0");
            let sz = format!("{:011o}\0", body.len());
            hdr[124..136].copy_from_slice(sz.as_bytes());
            hdr[136..148].copy_from_slice(b"00000000000\0");
            hdr[148..156].fill(b' ');
            hdr[156] = b'0';
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[263..265].copy_from_slice(b"00");
            let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
            let csum = format!("{sum:06o}\0 ");
            hdr[148..156].copy_from_slice(csum.as_bytes());
            buf.extend_from_slice(&hdr);
            buf.extend_from_slice(body);
            let rem = body.len() % 512;
            if rem != 0 {
                buf.resize(buf.len() + (512 - rem), 0);
            }
        }

        let mut tar = Vec::new();
        push_tar_entry(&mut tar, "package/package.json", 0o644, br#"{"name":"tiny"}"#);
        push_tar_entry(&mut tar, "package/bin/cli.js", 0o755, b"#!/usr/bin/env node\nconsole.log('hi');\n");
        tar.resize(tar.len() + 1024, 0);

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let tgz = gz.finish().unwrap();

        let out_dir = std::env::temp_dir().join(format!("eno-tar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        extract_npm_tarball(&tgz, &out_dir).unwrap();
        assert!(out_dir.join("package.json").is_file());
        assert!(out_dir.join("bin/cli.js").is_file());
        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn redteam_rejects_tar_slip_and_sri_bypass() {
        fn push_raw_tar(buf: &mut Vec<u8>, name: &str, typeflag: u8, linkname: &str, body: &[u8]) {
            let mut hdr = [0u8; 512];
            hdr[..name.len()].copy_from_slice(name.as_bytes());
            hdr[100..108].copy_from_slice(b"0000644\0");
            hdr[108..116].copy_from_slice(b"0000000\0");
            hdr[116..124].copy_from_slice(b"0000000\0");
            let sz = format!("{:011o}\0", body.len());
            hdr[124..136].copy_from_slice(sz.as_bytes());
            hdr[136..148].copy_from_slice(b"00000000000\0");
            hdr[148..156].fill(b' ');
            hdr[156] = typeflag;
            hdr[157..157 + linkname.len()].copy_from_slice(linkname.as_bytes());
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[263..265].copy_from_slice(b"00");
            let sum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
            let csum = format!("{sum:06o}\0 ");
            hdr[148..156].copy_from_slice(csum.as_bytes());
            buf.extend_from_slice(&hdr);
            buf.extend_from_slice(body);
            let rem = body.len() % 512;
            if rem != 0 {
                buf.resize(buf.len() + (512 - rem), 0);
            }
        }

        let mut tar = Vec::new();
        push_raw_tar(&mut tar, "package/escape", b'2', "../../../etc", b"");
        tar.resize(tar.len() + 1024, 0);
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let tgz = gz.finish().unwrap();

        let out_dir = std::env::temp_dir().join(format!("eno-tarslip-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out_dir);
        assert!(extract_npm_tarball(&tgz, &out_dir).is_err());
        let _ = fs::remove_dir_all(&out_dir);

        // SRI bypass regression checks
        assert!(verify_sri_integrity(b"hello", "").is_err());
        assert!(verify_sri_integrity(b"hello", "sha1-deadbeef").is_err());
        let real_sha256 = format!("sha256-{}", BASE64.encode(&Sha256::digest(b"hello")));
        assert!(verify_sri_integrity(b"hello", &real_sha256).is_ok());
        assert!(verify_sri_integrity(b"hello", &format!("sha512-AAAA {real_sha256}")).is_ok());

        // Lockfile & package path traversal checks
        assert!(!is_safe_node_modules_rel_path("node_modules/../../../evil"));
        assert!(!is_safe_node_modules_rel_path("../node_modules/foo"));
        assert!(is_safe_node_modules_rel_path("node_modules/@scope/pkg"));
        assert!(!is_valid_bin_cmd("../evil"));
    }
}
