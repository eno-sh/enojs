use crate::import_meta_glob::{match_alias_lhs, normalize_lexical, substitute_alias_rhs};
use crate::parsers::{ConfigFormat, json_value_to_js, parse_config};
use anyhow::{Context, Result};
use eno_ext::{EnoSubsystem, ModuleFnFactory, SubsystemId, SubsystemMetadata};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Supported Eno project configuration filenames in priority order.
pub const CONFIG_FILENAMES: &[&str] = &["eno.json", "eno.jsonc", "eno.toml"];

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompileDefaults {
    pub output: Option<String>,
    pub target: Option<String>,
    pub minify: Option<bool>,
    pub embed: Vec<String>,
    pub features: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnoProjectConfig {
    pub name: Option<String>,
    pub version: Option<String>,
    pub entry: Option<String>,
    pub tasks: BTreeMap<String, String>,
    pub imports: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub preload: Vec<String>,
    pub compile: Option<CompileDefaults>,
    #[serde(alias = "compiler_options")]
    pub compiler_options: Option<Value>,
}

#[derive(Clone, Debug)]
pub struct LoadedProjectConfig {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub raw: Value,
    pub config: EnoProjectConfig,
}

fn format_for_config_path(path: &Path) -> Option<ConfigFormat> {
    match path.extension().and_then(|s| s.to_str()) {
        Some("json") => Some(ConfigFormat::Json),
        Some("jsonc") => Some(ConfigFormat::Jsonc),
        Some("toml") => Some(ConfigFormat::Toml),
        _ => None,
    }
}

/// Walks upward from `start_dir` for `eno.json`, `eno.jsonc`, or `eno.toml`.
pub fn find_project_config_file(start_dir: &Path) -> Option<PathBuf> {
    if crate::vfs::global_vfs().is_some() {
        return None;
    }
    let abs_raw = if start_dir.is_absolute() {
        start_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(start_dir)
    };
    let abs_norm = normalize_lexical(&abs_raw);
    let start = if abs_norm.is_file() {
        abs_norm.parent()?.to_path_buf()
    } else {
        abs_norm
    };
    #[cfg(unix)]
    let owner_uid = std::fs::metadata(&start).ok().map(|m| {
        use std::os::unix::fs::MetadataExt;
        m.uid()
    });
    let mut cur = Some(start.as_path());
    while let Some(dir) = cur {
        for name in CONFIG_FILENAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                #[cfg(unix)]
                if let (Some(expected_uid), Ok(meta)) = (owner_uid, std::fs::metadata(&candidate)) {
                    use std::os::unix::fs::MetadataExt;
                    let uid = meta.uid();
                    if uid != expected_uid && uid != 0 {
                        continue;
                    }
                }
                return Some(candidate);
            }
        }
        cur = dir.parent();
    }
    None
}

/// Parses an explicit `eno.json`, `eno.jsonc`, or `eno.toml` file.
pub fn load_project_config_file(path: &Path) -> Result<LoadedProjectConfig> {
    let format = format_for_config_path(path)
        .with_context(|| format!("Unsupported config extension for '{}'", path.display()))?;
    let source = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read config file '{}'", path.display()))?;
    let raw = parse_config(format, &source)
        .map_err(|msg| anyhow::anyhow!("Invalid config '{}': {msg}", path.display()))?;
    let config: EnoProjectConfig = serde_json::from_value(raw.clone())
        .with_context(|| format!("Invalid Eno config schema in '{}'", path.display()))?;
    let abs = if path.is_absolute() {
        normalize_lexical(path)
    } else {
        normalize_lexical(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path))
    };
    let dir = abs
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(LoadedProjectConfig {
        path: abs,
        dir,
        raw,
        config,
    })
}

/// Discovers and loads the nearest project config from `start_dir` (or `cwd` if `None`).
pub fn discover_project_config(start_dir: Option<&Path>) -> Result<Option<LoadedProjectConfig>> {
    if crate::vfs::global_vfs().is_some() {
        return Ok(None);
    }
    let owned_cwd;
    let base = match start_dir {
        Some(p) => p,
        None => {
            owned_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            &owned_cwd
        }
    };
    if base.is_file() {
        return load_project_config_file(base).map(Some);
    }
    let Some(found) = find_project_config_file(base) else {
        return Ok(None);
    };
    load_project_config_file(&found).map(Some)
}

/// Injects `config.env` entries into the current process environment when unset.
pub fn apply_project_env_defaults(loaded: &LoadedProjectConfig) {
    if crate::vfs::global_vfs().is_some() {
        return;
    }
    for (k, v) in &loaded.config.env {
        let key = k.trim();
        if key.is_empty() || key.contains('=') || key.contains('\0') || v.contains('\0') {
            continue;
        }
        if std::env::var_os(key).is_none() {
            // SAFETY: Applied during CLI dispatch before async fan-out; keys/values validated against NUL and '='.
            unsafe { std::env::set_var(key, v) };
        }
    }
}

fn is_within_project_dir(root: &Path, candidate: &Path) -> bool {
    let root_norm = normalize_lexical(root);
    let cand_norm = normalize_lexical(candidate);
    cand_norm.starts_with(&root_norm)
}

/// Resolves an import specifier against `eno.json`/`eno.jsonc`/`eno.toml` `"imports"` map.
pub fn resolve_project_import_alias(
    referrer_dir: &Path,
    specifier: &str,
    probe: &dyn Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if specifier.contains('\0') {
        return None;
    }
    let loaded = discover_project_config(Some(referrer_dir)).ok().flatten()?;
    if loaded.config.imports.is_empty() {
        return None;
    }

    // 1. Exact key match first
    if let Some(target) = loaded.config.imports.get(specifier) {
        if target.contains('\0') || Path::new(target).is_absolute() {
            return None;
        }
        let candidate = normalize_lexical(&loaded.dir.join(target));
        if is_within_project_dir(&loaded.dir, &candidate) {
            if let Some(found) = probe(&candidate) {
                return Some(found);
            }
        }
    }

    // 2. Prefix / wildcard aliases sorted longest-match-first (`@/components/` before `@/`)
    let mut rules: Vec<(&String, &String)> = loaded.config.imports.iter().collect();
    rules.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(b.0)));

    for (lhs, rhs) in rules {
        if rhs.contains('\0') || Path::new(rhs).is_absolute() {
            continue;
        }
        if let Some(stem) = specifier.strip_prefix(lhs) {
            if lhs.ends_with('/') {
                let joined = format!("{rhs}{stem}");
                let candidate = normalize_lexical(&loaded.dir.join(joined));
                if is_within_project_dir(&loaded.dir, &candidate) {
                    if let Some(found) = probe(&candidate) {
                        return Some(found);
                    }
                }
            }
        }
        if let Some((_, stem)) = match_alias_lhs(lhs, specifier) {
            let target = substitute_alias_rhs(rhs, stem);
            if Path::new(&target).is_absolute() {
                continue;
            }
            let candidate = normalize_lexical(&loaded.dir.join(target));
            if is_within_project_dir(&loaded.dir, &candidate) {
                if let Some(found) = probe(&candidate) {
                    return Some(found);
                }
            }
        }
    }

    None
}

/// Formats a starter config file (`json`, `jsonc`, or `toml`).
pub fn render_starter_config(format: &str, project_name: &str) -> String {
    match format {
        "toml" => format!(
            r#"name = {name_q}
version = "0.1.0"
entry = "src/index.ts"

[tasks]
dev = "eno run src/index.ts"
start = "eno run src/index.ts"
test = "eno test ./tests"
build = "eno compile src/index.ts -o dist/app"

[imports]
"@/" = "./src/"

[env]
NODE_ENV = "development"

[compilerOptions]
jsx = "react-jsx"
"#,
            name_q = serde_json::to_string(project_name).unwrap_or_else(|_| "\"my-eno-app\"".into())
        ),
        "jsonc" => format!(
            r#"{{
  // Eno project configuration (https://eno.js.org)
  "name": {name_q},
  "version": "0.1.0",
  "entry": "src/index.ts",
  "tasks": {{
    "dev": "eno run src/index.ts",
    "start": "eno run src/index.ts",
    "test": "eno test ./tests",
    "build": "eno compile src/index.ts -o dist/app"
  }},
  "imports": {{
    "@/": "./src/"
  }},
  "env": {{
    "NODE_ENV": "development"
  }},
  "compilerOptions": {{
    "jsx": "react-jsx"
  }}
}}
"#,
            name_q = serde_json::to_string(project_name).unwrap_or_else(|_| "\"my-eno-app\"".into())
        ),
        _ => {
            let doc = json!({
                "$schema": "https://eno.js.org/schemas/eno.schema.json",
                "name": project_name,
                "version": "0.1.0",
                "entry": "src/index.ts",
                "tasks": {
                    "dev": "eno run src/index.ts",
                    "start": "eno run src/index.ts",
                    "test": "eno test ./tests",
                    "build": "eno compile src/index.ts -o dist/app"
                },
                "imports": {
                    "@/": "./src/"
                },
                "env": {
                    "NODE_ENV": "development"
                },
                "compilerOptions": {
                    "jsx": "react-jsx"
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into()) + "\n"
        }
    }
}

pub struct EnoConfigSubsystem;

impl EnoSubsystem for EnoConfigSubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        SubsystemMetadata {
            id: SubsystemId::EnoApi,
            name: "eno-config",
            specifier: "eno:config",
            phase: 1,
            engine: "eno-rust",
            feature_flag: Some("eno-std"),
            compile_enabled: true,
            implemented: true,
            summary: "Project configuration loader (eno.json, eno.jsonc, eno.toml)",
        }
    }

    fn modules(&self) -> Vec<Box<dyn eno_ext::BuiltinModuleFactory>> {
        vec![Box::new(ModuleFnFactory::new(
            "eno:config",
            &[],
            register_eno_config,
        ))]
    }
}

fn register_eno_config(vm: &eno_js::JsVm) -> Result<eno_js::JsValue, eno_js::JsValue> {
    let obj = vm.create_object();
    let active = discover_project_config(None).ok().flatten();

    match &active {
        Some(loaded) => {
            vm.set_str(obj, "path", &loaded.path.to_string_lossy())?;
            vm.set_str(obj, "dir", &loaded.dir.to_string_lossy())?;
            let js_data = json_value_to_js(vm, &loaded.raw)?;
            vm.set(obj, "data", js_data)?;
        }
        None => {
            vm.set(obj, "path", vm.null())?;
            vm.set(obj, "dir", vm.null())?;
            vm.set(obj, "data", vm.create_object())?;
        }
    }

    vm.set_method(obj, "find", 0, |vm, _, args| {
        let start = args
            .first()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| vm.to_utf8(*v).ok())
            .map(PathBuf::from);
        let found = match start {
            Some(ref p) => find_project_config_file(p),
            None => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                find_project_config_file(&cwd)
            }
        };
        match found {
            Some(p) => Ok(vm.string(&p.to_string_lossy())),
            None => Ok(vm.null()),
        }
    })?;

    vm.set_method(obj, "load", 0, |vm, _, args| {
        let target = args
            .first()
            .filter(|v| !v.is_undefined() && !v.is_null())
            .and_then(|v| vm.to_utf8(*v).ok())
            .map(PathBuf::from);
        let loaded = discover_project_config(target.as_deref())
            .map_err(|e| vm.create_error(eno_js::ErrorKind::Error, &e.to_string(), None))?;
        let res = vm.create_object();
        match loaded {
            Some(cfg) => {
                vm.set_str(res, "path", &cfg.path.to_string_lossy())?;
                vm.set_str(res, "dir", &cfg.dir.to_string_lossy())?;
                let data = json_value_to_js(vm, &cfg.raw)?;
                vm.set(res, "data", data)?;
            }
            None => {
                vm.set(res, "path", vm.null())?;
                vm.set(res, "dir", vm.null())?;
                vm.set(res, "data", vm.create_object())?;
            }
        }
        Ok(res)
    })?;

    Ok(obj)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_and_loads_jsonc_and_toml_and_aliases() {
        let root = std::env::temp_dir().join(format!("eno-proj-cfg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let nested = root.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let target_file = root.join("src/util.ts");
        std::fs::write(&target_file, "export const x = 1;").unwrap();

        let toml_path = root.join("eno.toml");
        std::fs::write(&toml_path, render_starter_config("toml", "demo-toml")).unwrap();
        let loaded = discover_project_config(Some(&nested)).unwrap().unwrap();
        assert_eq!(loaded.config.name.as_deref(), Some("demo-toml"));
        assert!(loaded.config.tasks.contains_key("dev"));
        let resolved = resolve_project_import_alias(&nested, "@/util.ts", &|p| {
            p.is_file().then(|| p.to_path_buf())
        })
        .unwrap();
        assert_eq!(
            std::fs::canonicalize(resolved).unwrap(),
            std::fs::canonicalize(&target_file).unwrap()
        );

        let jsonc_path = root.join("eno.jsonc");
        std::fs::write(&jsonc_path, render_starter_config("jsonc", "demo-jsonc")).unwrap();
        let loaded2 = discover_project_config(Some(&nested)).unwrap().unwrap();
        assert_eq!(loaded2.config.name.as_deref(), Some("demo-jsonc"));

        // Red-team checks: reject escaping import aliases, verify longest-prefix wins, and check starter test script
        let outside = root.join("../eno_outside_secret.ts");
        std::fs::write(&outside, "export const secret = true;").unwrap();
        std::fs::write(
            &jsonc_path,
            r#"{
              "name": "sec-test",
              "imports": {
                "@/": "./src/",
                "@/special/": "./src/nested/",
                "@bad/": "../",
                "@abs/": "/etc/"
              }
            }"#,
        )
        .unwrap();
        assert!(resolve_project_import_alias(&nested, "@bad/eno_outside_secret.ts", &|p| {
            p.is_file().then(|| p.to_path_buf())
        })
        .is_none());
        assert!(resolve_project_import_alias(&nested, "@abs/passwd", &|_| {
            Some(PathBuf::from("/etc/passwd"))
        })
        .is_none());
        let specific_target = root.join("src/nested/item.ts");
        std::fs::write(&specific_target, "export const item = 1;").unwrap();
        let resolved_spec = resolve_project_import_alias(&nested, "@/special/item.ts", &|p| {
            p.is_file().then(|| p.to_path_buf())
        })
        .unwrap();
        assert_eq!(
            std::fs::canonicalize(resolved_spec).unwrap(),
            std::fs::canonicalize(&specific_target).unwrap()
        );
        let starter_json = render_starter_config("json", "safe");
        let parsed_starter: Value = serde_json::from_str(&starter_json).unwrap();
        assert_ne!(
            parsed_starter.get("tasks").and_then(|t| t.get("test")).and_then(|v| v.as_str()),
            Some("eno test")
        );

        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }
}
