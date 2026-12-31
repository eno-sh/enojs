use crate::eno_file::{EnoFile, build_eno_file_object};
use crate::import_meta_glob::{
    find_nearest_json, match_alias_lhs, normalize_lexical, pick_condition_str_for,
    substitute_alias_rhs, transform_import_meta_glob,
};
use crate::parsers::{
    ConfigFormat, extract_named_exports, json_value_to_js, parse_config, parse_markdown_to_html,
};
use crate::vfs::{EnoVfs, global_vfs, normalize_vfs_path};
use base64::Engine as _;
use eno_ext::{SubsystemRegistry, build_esm_wrapper_code};
use eno_js::{ErrorKind, JsModule, JsRoot, JsValue, JsVm};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKind {
    Esm,
    Cjs,
    Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetQuery {
    None,
    Raw,
    Url,
}

pub struct ModuleLoader {
    registry: Rc<RefCell<SubsystemRegistry>>,
    builtin_exports: RefCell<HashMap<String, JsRoot>>,
    cjs_cache: RefCell<HashMap<String, JsRoot>>,
    esm_exports_cache: RefCell<HashMap<String, JsRoot>>,
    main_entry: RefCell<Option<String>>,
}

impl ModuleLoader {
    pub fn new(registry: Rc<RefCell<SubsystemRegistry>>) -> Self {
        Self {
            registry,
            builtin_exports: RefCell::new(HashMap::new()),
            cjs_cache: RefCell::new(HashMap::new()),
            esm_exports_cache: RefCell::new(HashMap::new()),
            main_entry: RefCell::new(None),
        }
    }

    pub fn clear(&self) {
        self.builtin_exports.borrow_mut().clear();
        self.cjs_cache.borrow_mut().clear();
        self.esm_exports_cache.borrow_mut().clear();
        *self.main_entry.borrow_mut() = None;
    }

    pub fn set_main_entry(&self, path: Option<&str>) {
        *self.main_entry.borrow_mut() = path.map(ToString::to_string);
    }

    fn is_main_entry(&self, clean_path: &str) -> bool {
        let Some(ref main_p) = *self.main_entry.borrow() else {
            return false;
        };
        if main_p == clean_path {
            return true;
        }
        match (
            std::fs::canonicalize(main_p),
            std::fs::canonicalize(clean_path),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    pub fn populate_import_meta(
        &self,
        vm: &JsVm,
        meta_bag: JsValue,
        raw_filename: &str,
    ) -> Result<(), JsValue> {
        let (clean_path_str, suffix, _) = split_specifier_suffix(raw_filename);
        let path_obj = Path::new(clean_path_str);
        let dir_str = path_obj
            .parent()
            .map(|p| {
                let s = p.to_string_lossy();
                if s.is_empty() {
                    ".".to_string()
                } else {
                    s.into_owned()
                }
            })
            .unwrap_or_else(|| ".".to_string());
        let file_name = path_obj
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();

        let base_url = url::Url::from_file_path(path_obj)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| format!("file://{clean_path_str}"));
        let full_url = if suffix.is_empty() {
            base_url
        } else {
            format!("{base_url}{suffix}")
        };

        vm.set_str(meta_bag, "url", &full_url)?;
        vm.set_str(meta_bag, "dir", &dir_str)?;
        vm.set_str(meta_bag, "dirname", &dir_str)?;
        vm.set_str(meta_bag, "file", &file_name)?;
        vm.set_str(meta_bag, "path", clean_path_str)?;
        vm.set_str(meta_bag, "filename", clean_path_str)?;
        vm.set(meta_bag, "main", vm.bool(self.is_main_entry(clean_path_str)))?;

        // Alias `process.env` when available so `import.meta.env === process.env`
        let env_val = vm
            .get(vm.global(), "process")
            .ok()
            .filter(|p| p.is_object_like())
            .and_then(|p| vm.get(p, "env").ok())
            .filter(|e| e.is_object_like())
            .unwrap_or_else(|| vm.create_object());
        vm.set(meta_bag, "env", env_val)?;

        // import.meta.resolve(specifier, parent?)
        let reg = self.registry.clone();
        let default_referrer = clean_path_str.to_string();
        let resolve_fn = vm.create_function("resolve", 1, move |vm, _, args| {
            let Some(&spec_val) = args.first() else {
                return vm.throw_type_error("import.meta.resolve requires a module specifier");
            };
            if spec_val.is_undefined() {
                return vm.throw_type_error("import.meta.resolve requires a module specifier");
            }
            let spec = vm.to_utf8(spec_val)?;
            let parent_dir = if let Some(&p_val) = args.get(1).filter(|v| !v.is_undefined()) {
                let p_str = vm.to_utf8(p_val)?;
                referrer_directory(&p_str)
            } else {
                referrer_directory(&default_referrer)
            };
            resolve_to_meta_url(vm, &reg, &parent_dir, &spec, &default_referrer)
        })?;
        vm.set(meta_bag, "resolve", resolve_fn)?;

        // Fallback runtime import.meta.glob (valid literal calls are rewritten statically;
        // unreplaceable calls e.g. with variable patterns hit this and throw TypeError).
        let glob_fn = vm.create_function("glob", 1, |vm, _, _| {
            vm.throw_type_error(
                "import.meta.glob() requires string literal pattern arguments that can be resolved statically",
            )
        })?;
        vm.set(meta_bag, "glob", glob_fn)?;

        Ok(())
    }

    pub fn get_or_instantiate_builtin(&self, vm: &JsVm, spec: &str) -> Result<JsValue, JsValue> {
        let canonical = self.canonical_builtin_specifier(spec);
        if let Some(root) = self.builtin_exports.borrow().get(&canonical) {
            return Ok(root.value());
        }
        let inst_opt = self.registry.borrow().instantiate_builtin(vm, &canonical);
        let Some(res) = inst_opt else {
            return vm.throw_code_error(
                "ERR_MODULE_NOT_FOUND",
                &format!("Cannot find built-in module '{spec}'"),
            );
        };
        let inst = res?;
        let val = inst.exports.value();
        self.builtin_exports.borrow_mut().insert(canonical, inst.exports);
        Ok(val)
    }

    fn canonical_builtin_specifier(&self, spec: &str) -> String {
        canonical_builtin_in(&self.registry.borrow(), spec)
    }

    pub fn is_builtin(&self, spec: &str) -> bool {
        is_builtin_in(&self.registry.borrow(), spec)
    }

    pub fn resolve_esm(
        &self,
        vm: &JsVm,
        referrer: &str,
        specifier: &str,
        attr_type: Option<&str>,
    ) -> Result<JsModule, JsValue> {
        let (base_spec, suffix, query_opt) = split_specifier_suffix(specifier);
        if self.is_builtin(base_spec) {
            let canonical = self.canonical_builtin_specifier(base_spec);
            let builtin_key = format!("eno-builtin:{canonical}");
            if let Some(cached) = vm.get_cached_module(&builtin_key) {
                return Ok(cached);
            }
            let exports = self.get_or_instantiate_builtin(vm, &canonical)?;
            let keys = vm.keys(exports)?;
            let code = build_esm_wrapper_code(&keys);
            return vm.parse_builtin_esm_module(&canonical, exports, &code);
        }

        let referrer_dir = referrer_directory(referrer);
        let (path, is_embedded) = resolve_target_path(&referrer_dir, base_spec, false).ok_or_else(|| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Cannot find module '{specifier}' imported from '{referrer}'"),
                Some("ERR_MODULE_NOT_FOUND"),
            )
        })?;
        let path_str = path.to_string_lossy().into_owned();
        let mut cache_key = if suffix.is_empty() {
            path_str.clone()
        } else {
            format!("{path_str}{suffix}")
        };
        if let Some(t) = attr_type {
            cache_key.push_str("#type=");
            cache_key.push_str(t);
        }

        if let Some(cached) = vm.get_cached_module(&cache_key) {
            return Ok(cached);
        }

        let make_eno_file = || {
            if is_embedded {
                EnoFile::from_embedded(&path_str)
            } else {
                EnoFile::from_disk(&path)
            }
        };

        match classify_asset_query(query_opt) {
            AssetQuery::Raw => {
                let bytes = read_target_bytes(&path, is_embedded).map_err(|e| {
                    vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
                })?;
                let text = String::from_utf8_lossy(&bytes);
                let json_lit = serde_json::to_string(text.as_ref()).unwrap_or_else(|_| "\"\"".into());
                let raw_mod = format!("export default {json_lit};\n");
                return vm.parse_source_module(&raw_mod, &cache_key);
            }
            AssetQuery::Url => {
                let url_val = if is_embedded {
                    format!("eno-vfs://{path_str}")
                } else {
                    path_str.clone()
                };
                let path_lit = serde_json::to_string(&url_val).unwrap_or_else(|_| "\"\"".into());
                let url_mod = format!("export default {path_lit};\n");
                return vm.parse_source_module(&url_mod, &cache_key);
            }
            AssetQuery::None => {}
        }

        let action = classify_import_action(&path, attr_type);
        match action {
            ImportAction::NodeAddon => {
                let cjs_exports = self.require_node_file(vm, &path)?;
                return wrap_cjs_exports_as_esm(vm, &cache_key, cjs_exports);
            }
            ImportAction::AssetFile => {
                let _ = make_eno_file;
                let path_lit = serde_json::to_string(&path_str).unwrap_or_else(|_| "\"\"".into());
                let code = format!("export default globalThis.__enoMakeFile({path_lit}, {is_embedded});\n");
                return vm.parse_source_module(&code, &cache_key);
            }
            ImportAction::RawBase64 => {
                let bytes = read_target_bytes(&path, is_embedded).map_err(|e| {
                    vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
                })?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                let lit = serde_json::to_string(&b64).unwrap_or_else(|_| "\"\"".into());
                return vm.parse_source_module(&format!("export default {lit};\n"), &cache_key);
            }
            ImportAction::RawBytes => {
                let path_lit = serde_json::to_string(&path_str).unwrap_or_else(|_| "\"\"".into());
                let code = format!("export default globalThis.__enoMakeFileBytes({path_lit}, {is_embedded});\n");
                return vm.parse_source_module(&code, &cache_key);
            }
            ImportAction::RawText => {
                let bytes = read_target_bytes(&path, is_embedded).map_err(|e| {
                    vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
                })?;
                let text = String::from_utf8_lossy(&bytes);
                let lit = serde_json::to_string(text.as_ref()).unwrap_or_else(|_| "\"\"".into());
                return vm.parse_source_module(&format!("export default {lit};\n"), &cache_key);
            }
            ImportAction::MarkdownHtml => {
                let source = read_target_string(&path, is_embedded).map_err(|e| {
                    vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
                })?;
                let html = parse_markdown_to_html(&source);
                let lit = serde_json::to_string(&html).unwrap_or_else(|_| "\"\"".into());
                return vm.parse_source_module(&format!("export default {lit};\n"), &cache_key);
            }
            ImportAction::Sqlite => {
                let path_lit = serde_json::to_string(&path_str).unwrap_or_else(|_| "\"\"".into());
                let code = format!(
                    "import {{ Database }} from \"bun:sqlite\";\nexport default new Database({path_lit});\n"
                );
                return vm.parse_source_module(&code, &cache_key);
            }
            ImportAction::Config(fmt) => {
                let source = read_target_string(&path, is_embedded).map_err(|e| {
                    vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
                })?;
                let parsed = parse_config(fmt, &source)
                    .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;
                let default_json = serde_json::to_string(&parsed).unwrap_or_else(|_| "null".into());
                let default_lit = serde_json::to_string(&default_json).unwrap_or_else(|_| "\"null\"".into());
                let named = extract_named_exports(&parsed, fmt == ConfigFormat::Xml);
                let mut code = format!("const __default = JSON.parse({default_lit});\nexport default __default;\n");
                for (name, val) in named {
                    let val_json = serde_json::to_string(&val).unwrap_or_else(|_| "null".into());
                    let val_lit = serde_json::to_string(&val_json).unwrap_or_else(|_| "\"null\"".into());
                    code.push_str(&format!("export const {name} = JSON.parse({val_lit});\n"));
                }
                return vm.parse_source_module(&code, &cache_key);
            }
            ImportAction::Code => {}
        }

        let source = read_target_string(&path, is_embedded).map_err(|e| {
            vm.create_error(ErrorKind::Error, &format!("Failed reading '{path_str}': {e}"), None)
        })?;

        let prepared = prepare_file_source(&path, &source)
            .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;

        match detect_module_kind(vm, &path, &prepared) {
            ModuleKind::Esm => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let transformed = transform_import_meta_glob(&prepared, Some(&path), &cwd);
                vm.parse_source_module(&transformed, &cache_key)
            }
            ModuleKind::Json => vm.parse_json_module(&source, &cache_key),
            ModuleKind::Cjs => {
                let cjs_exports = self.require_cjs_file(vm, &path)?;
                wrap_cjs_exports_as_esm(vm, &cache_key, cjs_exports)
            }
        }
    }

    pub fn resolve_require_path(
        &self,
        vm: &JsVm,
        parent_dir: &Path,
        specifier: &str,
    ) -> Result<String, JsValue> {
        let base_spec = specifier.split(['?', '#']).next().unwrap_or(specifier);
        if self.registry.borrow().has_builtin(base_spec) {
            return Ok(base_spec.to_string());
        }
        let (path, _) = resolve_target_path(parent_dir, base_spec, true).ok_or_else(|| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Cannot find module '{specifier}' from '{}'", parent_dir.display()),
                Some("MODULE_NOT_FOUND"),
            )
        })?;
        Ok(path.to_string_lossy().into_owned())
    }

    pub fn require_from_dir(
        &self,
        vm: &JsVm,
        parent_dir: &Path,
        specifier: &str,
    ) -> Result<JsValue, JsValue> {
        let (base_spec, _, _) = split_specifier_suffix(specifier);
        if self.is_builtin(base_spec) {
            return self.get_or_instantiate_builtin(vm, base_spec);
        }
        let (path, is_embedded) = resolve_target_path(parent_dir, base_spec, true).ok_or_else(|| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Cannot find module '{specifier}'"),
                Some("MODULE_NOT_FOUND"),
            )
        })?;

        match classify_import_action(&path, None) {
            ImportAction::NodeAddon => return self.require_node_file(vm, &path),
            ImportAction::AssetFile => {
                let ef = if is_embedded {
                    EnoFile::from_embedded(&path.to_string_lossy())
                } else {
                    EnoFile::from_disk(&path)
                };
                return build_eno_file_object(vm, ef);
            }
            ImportAction::Config(fmt) => {
                let source = read_target_string(&path, is_embedded).map_err(|e| {
                    vm.create_error(
                        ErrorKind::Error,
                        &format!("Cannot read '{}': {e}", path.display()),
                        None,
                    )
                })?;
                let parsed = parse_config(fmt, &source)
                    .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;
                let js_obj = json_value_to_js(vm, &parsed)?;
                if fmt == ConfigFormat::Xml && js_obj.is_object_like() {
                    for (k, v) in extract_named_exports(&parsed, true) {
                        if let Ok(existing) = vm.get(js_obj, &k) {
                            if existing.is_undefined() {
                                let js_v = json_value_to_js(vm, &v)?;
                                vm.set(js_obj, &k, js_v)?;
                            }
                        }
                    }
                }
                return Ok(js_obj);
            }
            _ => {}
        }

        let source = read_target_string(&path, is_embedded).map_err(|e| {
            vm.create_error(
                ErrorKind::Error,
                &format!("Cannot read '{}': {e}", path.display()),
                None,
            )
        })?;

        let prepared = prepare_file_source(&path, &source)
            .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;

        match detect_module_kind(vm, &path, &prepared) {
            ModuleKind::Json => vm.json_parse(&source),
            ModuleKind::Cjs => self.require_cjs_file(vm, &path),
            ModuleKind::Esm => self.require_esm_from_cjs(vm, &path, &prepared),
        }
    }

    fn require_node_file(&self, vm: &JsVm, path: &Path) -> Result<JsValue, JsValue> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let key = canon.to_string_lossy().into_owned();
        if let Some(existing) = self.cjs_cache.borrow().get(&key) {
            if let Ok(exp) = vm.get(existing.value(), "exports") {
                return Ok(exp);
            }
        }

        let exports = vm.create_object();
        let module_obj = vm.create_object();
        vm.set(module_obj, "exports", exports)?;
        vm.set_str(module_obj, "id", &key)?;
        vm.set_str(module_obj, "filename", &key)?;
        vm.set(module_obj, "loaded", vm.bool(false))?;
        self.cjs_cache.borrow_mut().insert(key.clone(), module_obj.root());

        let res = (|| -> Result<JsValue, JsValue> {
            let proc_obj = vm.get(vm.global(), "process")?;
            let dlopen = vm.get(proc_obj, "dlopen")?;
            if !dlopen.is_function() {
                return vm.throw_error("process.dlopen is not available in this build");
            }
            vm.call(dlopen, proc_obj, &[module_obj, vm.string(&key)])?;
            let _ = vm.set(module_obj, "loaded", vm.bool(true));
            vm.get(module_obj, "exports")
        })();

        if res.is_err() {
            self.cjs_cache.borrow_mut().remove(&key);
        }
        res
    }

    fn require_cjs_file(&self, vm: &JsVm, path: &Path) -> Result<JsValue, JsValue> {
        let is_embedded = global_vfs()
            .is_some_and(|v| v.exists(&path.to_string_lossy()));
        let (canon, key) = if is_embedded {
            let norm = normalize_vfs_path(&path.to_string_lossy());
            (PathBuf::from(&norm), norm)
        } else {
            let c = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let k = c.to_string_lossy().into_owned();
            (c, k)
        };
        if let Some(existing) = self.cjs_cache.borrow().get(&key) {
            if let Ok(exp) = vm.get(existing.value(), "exports") {
                return Ok(exp);
            }
        }

        let source = read_target_string(&canon, is_embedded).map_err(|e| {
            vm.create_error(ErrorKind::Error, &format!("Cannot read '{key}': {e}"), None)
        })?;
        let clean = prepare_file_source(&canon, &source)
            .map_err(|msg| vm.create_error(ErrorKind::SyntaxError, &msg, None))?;
        let dir_path = canon
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let dir_str = dir_path.to_string_lossy().into_owned();

        let exports = vm.create_object();
        let module_obj = vm.create_object();
        vm.set(module_obj, "exports", exports)?;
        vm.set_str(module_obj, "id", &key)?;
        vm.set_str(module_obj, "filename", &key)?;
        vm.set(module_obj, "loaded", vm.bool(false))?;
        vm.set(module_obj, "children", vm.create_array(&[]))?;

        let req_fn = eno_ext::create_require_function(vm, dir_str)?;
        let main_module = if self.is_main_entry(&key) {
            Some(module_obj)
        } else {
            self.main_entry
                .borrow()
                .as_ref()
                .and_then(|main_key| self.cjs_cache.borrow().get(main_key).map(|root| root.value()))
        };
        if let Some(main_module) = main_module {
            vm.set(req_fn, "main", main_module)?;
        }
        vm.set(module_obj, "require", req_fn)?;
        self.cjs_cache.borrow_mut().insert(key.clone(), module_obj.root());

        let wrapped = format!(
            "(function(exports, require, module, __filename, __dirname) {{\n{clean}\n}})"
        );
        let res = (|| -> Result<JsValue, JsValue> {
            let wrapper_fn = vm.eval_script(&wrapped, &key)?;
            vm.call(
                wrapper_fn,
                exports,
                &[
                    exports,
                    req_fn,
                    module_obj,
                    vm.string(&key),
                    vm.string(&dir_path.to_string_lossy()),
                ],
            )?;
            vm.set(module_obj, "loaded", vm.bool(true))?;
            vm.get(module_obj, "exports")
        })();

        if res.is_err() {
            self.cjs_cache.borrow_mut().remove(&key);
        }
        res
    }

    fn require_esm_from_cjs(
        &self,
        vm: &JsVm,
        path: &Path,
        source: &str,
    ) -> Result<JsValue, JsValue> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let key = canon.to_string_lossy().into_owned();
        if let Some(cached) = self.esm_exports_cache.borrow().get(&key) {
            return Ok(cached.value());
        }
        let clean = strip_shebang(source);
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let transformed = transform_import_meta_glob(clean, Some(&canon), &cwd);
        let module = if let Some(m) = vm.get_cached_module(&key) {
            m
        } else {
            vm.parse_source_module(&transformed, &key)?
        };
        let _eval_promise = module.run(vm)?;
        let exported_names = collect_module_export_names(&transformed);
        let refs: Vec<&str> = exported_names.iter().map(String::as_str).collect();
        let ns = module.namespace(vm, &refs)?;
        self.esm_exports_cache.borrow_mut().insert(key, ns.root());
        Ok(ns)
    }
}

fn canonical_builtin_in(reg: &SubsystemRegistry, spec: &str) -> String {
    if let Some(canon) = reg.canonical_specifier(spec) {
        return canon.to_string();
    }
    let with_node = format!("node:{spec}");
    if let Some(canon) = reg.canonical_specifier(&with_node) {
        return canon.to_string();
    }
    spec.to_string()
}

fn is_builtin_in(reg: &SubsystemRegistry, spec: &str) -> bool {
    reg.has_builtin(spec) || reg.has_builtin(&format!("node:{spec}"))
}

fn resolve_to_meta_url(
    vm: &JsVm,
    reg: &Rc<RefCell<SubsystemRegistry>>,
    referrer_dir: &Path,
    specifier: &str,
    referrer_display: &str,
) -> Result<JsValue, JsValue> {
    let (base_spec, suffix, _) = split_specifier_suffix(specifier);
    {
        let reg_ref = reg.borrow();
        if is_builtin_in(&reg_ref, base_spec) {
            let canon = canonical_builtin_in(&reg_ref, base_spec);
            return Ok(vm.string(&canon));
        }
    }
    let resolved = resolve_target_path(referrer_dir, base_spec, false).ok_or_else(|| {
        vm.create_error(
            ErrorKind::Error,
            &format!("Cannot find module '{specifier}' imported from '{referrer_display}'"),
            Some("ERR_MODULE_NOT_FOUND"),
        )
    })?;
    let base_url = if resolved.1 {
        format!("eno-vfs://{}", resolved.0.display())
    } else {
        url::Url::from_file_path(&resolved.0)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| format!("file://{}", resolved.0.display()))
    };
    let full = if suffix.is_empty() {
        base_url
    } else {
        format!("{base_url}{suffix}")
    };
    Ok(vm.string(&full))
}

fn split_specifier_suffix(spec: &str) -> (&str, &str, Option<&str>) {
    let q_idx = spec.find('?');
    let h_idx = spec.char_indices().skip(1).find(|&(_, c)| c == '#').map(|(i, _)| i);
    let split_idx = match (q_idx, h_idx) {
        (Some(q), Some(h)) => Some(q.min(h)),
        (Some(q), None) => Some(q),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    };
    let Some(idx) = split_idx else {
        return (spec, "", None);
    };
    let base = &spec[..idx];
    let suffix = &spec[idx..];
    let query = q_idx.and_then(|q| {
        let end = h_idx.filter(|&h| h > q).unwrap_or(spec.len());
        Some(&spec[q + 1..end])
    });
    (base, suffix, query)
}

fn classify_asset_query(query: Option<&str>) -> AssetQuery {
    let Some(q) = query else {
        return AssetQuery::None;
    };
    for part in q.split('&') {
        let key = part.split('=').next().unwrap_or("");
        if key == "raw" {
            return AssetQuery::Raw;
        }
        if key == "url" {
            return AssetQuery::Url;
        }
    }
    AssetQuery::None
}

pub fn detect_module_kind(vm: &JsVm, path: &Path, source: &str) -> ModuleKind {
    match path.extension().and_then(|e| e.to_str()) {
        Some("mjs" | "mts") => return ModuleKind::Esm,
        Some("cjs" | "cts") => return ModuleKind::Cjs,
        Some("json") => return ModuleKind::Json,
        _ => {}
    }

    if let Some(pkg_type) = find_nearest_package_type(path) {
        if pkg_type == "module" {
            return ModuleKind::Esm;
        }
        if pkg_type == "commonjs" {
            return ModuleKind::Cjs;
        }
    }

    let prepared;
    let clean = if eno_ext::ts::is_typescript_path(path) || eno_ext::ts::is_jsx_path(path) {
        prepared = prepare_file_source(path, source).unwrap_or_else(|_| strip_shebang(source).to_string());
        prepared.as_str()
    } else {
        strip_shebang(source)
    };
    if has_likely_esm_syntax(clean)
        && vm.check_script(clean, &path.to_string_lossy()).is_err()
        && vm.check_module(clean, &path.to_string_lossy()).is_ok()
    {
        return ModuleKind::Esm;
    }

    ModuleKind::Cjs
}

fn has_likely_esm_syntax(src: &str) -> bool {
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("import ")
            || trimmed.starts_with("import{")
            || trimmed.starts_with("import\"")
            || trimmed.starts_with("import'")
            || trimmed.starts_with("export ")
            || trimmed.starts_with("export{")
            || trimmed.starts_with("export*")
            || trimmed.contains("import.meta")
        {
            return true;
        }
    }
    false
}

fn collect_module_export_names(src: &str) -> Vec<String> {
    let mut names = vec!["default".to_string()];
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &src[i..];
        if let Some(after_exp) = rest.strip_prefix("export") {
            let prev_ok = i == 0
                || (!bytes[i - 1].is_ascii_alphanumeric()
                    && bytes[i - 1] != b'_'
                    && bytes[i - 1] != b'$'
                    && bytes[i - 1] != b'.');
            let next_ws = after_exp
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_whitespace() || c == '{');
            if prev_ok && next_ws {
                let trimmed = after_exp.trim_start();
                if let Some(brace) = trimmed.strip_prefix('{') {
                    if let Some((inner, _)) = brace.split_once('}') {
                        for part in inner.split(',') {
                            let exported = part.split(" as ").last().unwrap_or("").trim();
                            if !exported.is_empty()
                                && exported.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
                                && !names.contains(&exported.to_string())
                            {
                                names.push(exported.to_string());
                            }
                        }
                    }
                } else {
                    for kw in ["async function ", "function ", "class ", "const ", "let ", "var "] {
                        if let Some(after) = trimmed.strip_prefix(kw) {
                            let ident: String = after
                                .chars()
                                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
                                .collect();
                            if !ident.is_empty() && !names.contains(&ident) {
                                names.push(ident);
                            }
                        }
                    }
                }
            }
        }
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    names
}

fn find_nearest_package_type(file_path: &Path) -> Option<String> {
    let mut dir = file_path.parent();
    while let Some(d) = dir {
        let pkg = d.join("package.json");
        if pkg.is_file() {
            if let Ok(content) = std::fs::read_to_string(&pkg) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(t) = val.get("type").and_then(|v| v.as_str()) {
                        return Some(t.to_string());
                    }
                }
            }
            return None;
        }
        dir = d.parent();
    }
    None
}

fn referrer_directory(referrer: &str) -> PathBuf {
    if let Some(vfs_rel) = referrer.strip_prefix("eno-vfs://") {
        let (clean, _, _) = split_specifier_suffix(vfs_rel);
        return Path::new(clean)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
    }
    if let Ok(url) = url::Url::parse(referrer) {
        if url.scheme() == "file" {
            if let Ok(p) = url.to_file_path() {
                return p
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
            }
        }
    }
    let (clean, _, _) = split_specifier_suffix(referrer.strip_prefix("file://").unwrap_or(referrer));
    if clean.is_empty() || clean == "<realm>" || clean == "<eval>" {
        return std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    }
    Path::new(clean)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn resolve_file_specifier(referrer_dir: &Path, specifier: &str) -> Option<PathBuf> {
    resolve_file_specifier_with_mode(referrer_dir, specifier, false)
}

pub fn resolve_file_specifier_with_mode(
    referrer_dir: &Path,
    specifier: &str,
    is_require: bool,
) -> Option<PathBuf> {
    if specifier.contains('\0') {
        return None;
    }
    let (base_spec, _, _) = split_specifier_suffix(specifier);

    if let Ok(u) = url::Url::parse(base_spec) {
        if u.scheme() == "file" {
            if let Ok(file_path) = u.to_file_path() {
                return probe_file_or_dir_with_mode(&file_path, is_require);
            }
            return None;
        }
    }
    if let Some(file_path) = base_spec.strip_prefix("file://") {
        if file_path.starts_with('/') {
            return probe_file_or_dir_with_mode(Path::new(file_path), is_require);
        }
        return None;
    }

    if base_spec == "." || base_spec == ".." || base_spec.starts_with('/') || base_spec.starts_with("./") || base_spec.starts_with("../") {
        let joined = if Path::new(base_spec).is_absolute() {
            PathBuf::from(base_spec)
        } else {
            referrer_dir.join(base_spec)
        };
        return probe_file_or_dir_with_mode(&joined, is_require);
    }

    // 0. Project config `imports` (eno.json / eno.jsonc / eno.toml)
    if let Some(found) = crate::project_config::resolve_project_import_alias(
        referrer_dir,
        base_spec,
        &|candidate| probe_file_or_dir_with_mode(candidate, is_require),
    ) {
        return Some(found);
    }

    // 1. package.json `#imports`
    if base_spec.starts_with('#') {
        if let Some((pkg_dir, pkg_json)) = find_nearest_json(referrer_dir, "package.json") {
            if let Some(imports) = pkg_json.get("imports").and_then(|v| v.as_object()) {
                for (lhs, rhs) in imports {
                    if let Some((_, stem)) = match_alias_lhs(lhs, base_spec) {
                        if let Some(target_pat) = pick_condition_str_for(rhs, is_require) {
                            let target = substitute_alias_rhs(target_pat, stem);
                            if let Some(found) =
                                probe_file_or_dir_with_mode(&normalize_lexical(&pkg_dir.join(target)), is_require)
                            {
                                return Some(found);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. tsconfig.json `paths` & `baseUrl`
    if let Some((ts_dir, ts_json)) = find_nearest_json(referrer_dir, "tsconfig.json") {
        if let Some(comp) = ts_json.get("compilerOptions") {
            let base_url = comp
                .get("baseUrl")
                .and_then(|v| v.as_str())
                .map(|b| normalize_lexical(&ts_dir.join(b)))
                .unwrap_or_else(|| ts_dir.clone());
            if let Some(paths) = comp.get("paths").and_then(|v| v.as_object()) {
                for (lhs, rhs_arr) in paths {
                    if let Some((_, stem)) = match_alias_lhs(lhs, base_spec) {
                        if let Some(arr) = rhs_arr.as_array() {
                            for target_val in arr {
                                if let Some(target_pat) = target_val.as_str() {
                                    let target = substitute_alias_rhs(target_pat, stem);
                                    if let Some(found) =
                                        probe_file_or_dir_with_mode(&normalize_lexical(&base_url.join(target)), is_require)
                                    {
                                        return Some(found);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if comp.get("baseUrl").is_some() {
                if let Some(found) = probe_file_or_dir_with_mode(&base_url.join(base_spec), is_require) {
                    return Some(found);
                }
            }
        }
    }

    // 3. Bare / scoped package resolution via node_modules (supports `exports`, `main`)
    let (pkg_name, subpath) = split_package_and_subpath(base_spec);
    let mut cur = Some(referrer_dir);
    while let Some(dir) = cur {
        let pkg_dir = dir.join("node_modules").join(pkg_name);
        if pkg_dir.is_dir() {
            if let Some(found) = resolve_package_subpath(&pkg_dir, &subpath, is_require) {
                return Some(found);
            }
        } else if subpath == "." {
            if let Some(found) = probe_file_or_dir_with_mode(&pkg_dir, is_require) {
                return Some(found);
            }
        }
        cur = dir.parent();
    }
    None
}

fn split_package_and_subpath(spec: &str) -> (&str, String) {
    if spec.starts_with('@') {
        let mut parts = spec.splitn(3, '/');
        if let (Some(scope), Some(name)) = (parts.next(), parts.next()) {
            let pkg_end = scope.len() + 1 + name.len();
            let pkg = &spec[..pkg_end];
            return match parts.next() {
                Some(sub) if !sub.is_empty() => (pkg, format!("./{sub}")),
                _ => (pkg, ".".to_string()),
            };
        }
    } else if let Some((pkg, sub)) = spec.split_once('/') {
        return (pkg, format!("./{sub}"));
    }
    (spec, ".".to_string())
}

fn resolve_package_subpath(pkg_dir: &Path, subpath: &str, is_require: bool) -> Option<PathBuf> {
    let pkg_json_path = pkg_dir.join("package.json");
    if pkg_json_path.is_file() {
        if let Ok(content) = std::fs::read_to_string(&pkg_json_path) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&content) {
                if let Some(exports) = json.get("exports") {
                    return resolve_exports_map(pkg_dir, exports, subpath, is_require);
                }
                if subpath == "." {
                    if let Some(entry) = json.get("main").and_then(|v| v.as_str()) {
                        let cand = normalize_lexical(&pkg_dir.join(entry));
                        if cand != normalize_lexical(pkg_dir) {
                            if let Some(found) = probe_file_or_dir_with_mode(&cand, is_require) {
                                return Some(found);
                            }
                        }
                    }
                }
            }
        }
    }
    if subpath == "." {
        probe_dir_index(pkg_dir, is_require)
    } else {
        probe_file_or_dir_with_mode(&pkg_dir.join(subpath), is_require)
    }
}

fn resolve_exports_map(
    pkg_dir: &Path,
    exports: &serde_json::Value,
    subpath: &str,
    is_require: bool,
) -> Option<PathBuf> {
    if exports.is_string() && subpath == "." {
        let target = exports.as_str()?;
        return probe_file_or_dir_with_mode(&pkg_dir.join(target), is_require);
    }
    if let Some(map) = exports.as_object() {
        let keys_are_subpaths = map.keys().any(|k| k.starts_with('.'));
        if !keys_are_subpaths {
            if subpath == "." {
                if let Some(target) = pick_condition_str_for(exports, is_require) {
                    return probe_file_or_dir_with_mode(&pkg_dir.join(target), is_require);
                }
            }
            return None;
        }
        if let Some(val) = map.get(subpath) {
            if let Some(target) = pick_condition_str_for(val, is_require) {
                return probe_file_or_dir_with_mode(&pkg_dir.join(target), is_require);
            }
        }
        for (lhs, rhs) in map {
            if let Some((_, stem)) = match_alias_lhs(lhs, subpath) {
                if let Some(target_pat) = pick_condition_str_for(rhs, is_require) {
                    let target = substitute_alias_rhs(target_pat, stem);
                    if let Some(found) = probe_file_or_dir_with_mode(&pkg_dir.join(target), is_require) {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

/// Strips a leading `#!` shebang and transpiles TypeScript/TSX/JSX files to JavaScript.
pub fn prepare_file_source(path: &Path, raw: &str) -> Result<String, String> {
    let clean = strip_shebang(raw);
    eno_ext::ts::transpile_file_source(path, clean)
}

fn canon_if_file(p: &Path) -> Option<PathBuf> {
    if p.is_file() {
        Some(std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
    } else {
        None
    }
}

fn probe_dir_index(dir: &Path, is_require: bool) -> Option<PathBuf> {
    const INDEX_REQUIRE: &[&str] = &[
        "index.js",
        "index.json",
        "index.node",
        "index.cjs",
        "index.cts",
        "index.ts",
        "index.tsx",
        "index.mjs",
        "index.mts",
        "index.jsx",
    ];
    const INDEX_IMPORT: &[&str] = &[
        "index.mjs",
        "index.cjs",
        "index.js",
        "index.mts",
        "index.cts",
        "index.ts",
        "index.tsx",
        "index.jsx",
        "index.json",
        "index.node",
    ];
    let list = if is_require { INDEX_REQUIRE } else { INDEX_IMPORT };
    for idx in list {
        if let Some(found) = canon_if_file(&dir.join(idx)) {
            return Some(found);
        }
    }
    None
}

fn probe_file_or_dir_with_mode(base: &Path, is_require: bool) -> Option<PathBuf> {
    if let Some(found) = canon_if_file(base) {
        return Some(found);
    }
    // Support TS/ESM imports using `.js`/`.jsx`/`.mjs`/`.cjs` specifiers backed by `.ts`/`.tsx`/`.mts`/`.cts`.
    if let Some(ext) = base.extension().and_then(|e| e.to_str()) {
        let fallbacks: &[&str] = match ext {
            "js" => &["ts", "tsx", "jsx"],
            "mjs" => &["mts"],
            "cjs" => &["cts"],
            "jsx" => &["tsx"],
            _ => &[],
        };
        for alt in fallbacks {
            if let Some(found) = canon_if_file(&base.with_extension(alt)) {
                return Some(found);
            }
        }
    }
    const EXTS_REQUIRE: &[&str] = &[
        ".js", ".json", ".node", ".cjs", ".cts", ".ts", ".tsx", ".mjs", ".mts", ".jsx",
    ];
    const EXTS_IMPORT: &[&str] = &[
        ".mjs", ".cjs", ".js", ".mts", ".cts", ".ts", ".tsx", ".jsx", ".json", ".node",
    ];
    let exts = if is_require { EXTS_REQUIRE } else { EXTS_IMPORT };
    for ext in exts {
        let with_ext = PathBuf::from(format!("{}{ext}", base.display()));
        if let Some(found) = canon_if_file(&with_ext) {
            return Some(found);
        }
    }
    if base.is_dir() {
        if let Some(pkg_entry) = resolve_package_subpath(base, ".", is_require) {
            return Some(pkg_entry);
        }
        return probe_dir_index(base, is_require);
    }
    None
}

pub fn strip_shebang(source: &str) -> &str {
    if let Some(rest) = source.strip_prefix("#!") {
        rest.find('\n').map_or("", |idx| &rest[idx + 1..])
    } else {
        source
    }
}

fn wrap_cjs_exports_as_esm(
    vm: &JsVm,
    cache_key: &str,
    cjs_exports: JsValue,
) -> Result<JsModule, JsValue> {
    let spec_key = format!("cjs:{cache_key}");
    let cached_key = format!("eno-builtin:{spec_key}");
    if let Some(cached) = vm.get_cached_module(&cached_key) {
        return Ok(cached);
    }
    let named = if cjs_exports.is_object_like() {
        vm.keys(cjs_exports).unwrap_or_default()
    } else {
        Vec::new()
    };
    if !named.contains(&"default".to_string()) {
        let _ = vm.set(cjs_exports, "__enoCjsDefault", cjs_exports);
    }
    let mut stub = String::from("const __m = import.meta.__enoExports;\n");
    for name in &named {
        if eno_ext::is_valid_js_export_ident(name) {
            stub.push_str(&format!("export const {name} = __m[{name:?}];\n"));
        }
    }
    stub.push_str("export default __m;\n");
    vm.parse_builtin_esm_module(&spec_key, cjs_exports, &stub)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImportAction {
    Code,
    NodeAddon,
    Config(ConfigFormat),
    AssetFile,
    RawBase64,
    RawBytes,
    RawText,
    MarkdownHtml,
    Sqlite,
}

fn classify_import_action(path: &Path, attr_type: Option<&str>) -> ImportAction {
    if let Some(t) = attr_type {
        match t.to_ascii_lowercase().as_str() {
            "file" => return ImportAction::AssetFile,
            "base64" => return ImportAction::RawBase64,
            "bytes" => return ImportAction::RawBytes,
            "text" => return ImportAction::RawText,
            "xml" => return ImportAction::Config(ConfigFormat::Xml),
            "json" => return ImportAction::Config(ConfigFormat::Json),
            "jsonc" => return ImportAction::Config(ConfigFormat::Jsonc),
            "json5" => return ImportAction::Config(ConfigFormat::Json5),
            "toml" => return ImportAction::Config(ConfigFormat::Toml),
            "yaml" | "yml" => return ImportAction::Config(ConfigFormat::Yaml),
            "conf" | "cfg" | "ini" | "env" | "properties" => {
                return ImportAction::Config(ConfigFormat::Conf);
            }
            "md" | "markdown" => return ImportAction::MarkdownHtml,
            "sqlite" => return ImportAction::Sqlite,
            _ => {}
        }
    }

    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());

    if filename.as_deref().is_some_and(|f| f == ".env" || f.starts_with(".env.")) {
        return ImportAction::Config(ConfigFormat::Conf);
    }

    match ext.as_deref() {
        Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx" | "wasm") => {
            ImportAction::Code
        }
        Some("node") => ImportAction::NodeAddon,
        Some("xml") => ImportAction::Config(ConfigFormat::Xml),
        Some("json") => ImportAction::Config(ConfigFormat::Json),
        Some("jsonc") => ImportAction::Config(ConfigFormat::Jsonc),
        Some("json5") => ImportAction::Config(ConfigFormat::Json5),
        Some("toml") => ImportAction::Config(ConfigFormat::Toml),
        Some("yaml" | "yml") => ImportAction::Config(ConfigFormat::Yaml),
        Some("ini" | "env" | "conf" | "cfg" | "properties") => {
            ImportAction::Config(ConfigFormat::Conf)
        }
        _ => ImportAction::AssetFile,
    }
}

fn resolve_target_path(
    referrer_dir: &Path,
    specifier: &str,
    is_require: bool,
) -> Option<(PathBuf, bool)> {
    if let Some(vfs) = global_vfs() {
        if let Some(vpath) = resolve_vfs_specifier(vfs, referrer_dir, specifier) {
            return Some((PathBuf::from(vpath), true));
        }
    }
    resolve_file_specifier_with_mode(referrer_dir, specifier, is_require).map(|p| (p, false))
}

fn resolve_vfs_specifier(vfs: &EnoVfs, referrer_dir: &Path, specifier: &str) -> Option<String> {
    let base = if specifier.starts_with("eno-vfs://") || specifier.starts_with('/') {
        normalize_vfs_path(specifier)
    } else if specifier.starts_with("./") || specifier.starts_with("../") {
        let joined = referrer_dir.join(specifier);
        normalize_vfs_path(&joined.to_string_lossy())
    } else {
        return None;
    };

    if vfs.exists(&base) {
        return Some(base);
    }
    const EXTS: &[&str] = &[
        ".ts", ".tsx", ".mts", ".cts", ".js", ".mjs", ".cjs", ".jsx", ".json", ".jsonc", ".json5",
        ".toml", ".yaml", ".yml", ".xml", ".conf",
    ];
    for ext in EXTS {
        let cand = format!("{base}{ext}");
        if vfs.exists(&cand) {
            return Some(cand);
        }
    }
    for ext in EXTS {
        let cand = format!("{base}/index{ext}");
        if vfs.exists(&cand) {
            return Some(cand);
        }
    }
    None
}

fn read_target_bytes(path: &Path, is_embedded: bool) -> std::io::Result<Vec<u8>> {
    if is_embedded {
        let vfs = global_vfs().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "Embedded VFS not initialized")
        })?;
        vfs.read_bytes(&path.to_string_lossy())
    } else {
        std::fs::read(path)
    }
}

fn read_target_string(path: &Path, is_embedded: bool) -> std::io::Result<String> {
    let bytes = read_target_bytes(path, is_embedded)?;
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod loader_resolution_tests {
    use super::resolve_file_specifier_with_mode;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn require_resolves_bare_dot_and_dotdot_as_relative_directories() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("eno-loader-relative-{nonce}"));
        let caller = root.join("node_modules/ajv/dist/compile/jtd");
        let parent = caller.parent().expect("parent directory");
        fs::create_dir_all(&caller).expect("create test module tree");
        fs::write(parent.join("index.js"), "module.exports = {};\n").expect("write parent index");
        fs::write(caller.join("index.js"), "module.exports = {};\n").expect("write current index");

        assert_eq!(
            resolve_file_specifier_with_mode(&caller, "..", true),
            Some(fs::canonicalize(parent.join("index.js")).expect("canonical parent index"))
        );
        assert_eq!(
            resolve_file_specifier_with_mode(&caller, ".", true),
            Some(fs::canonicalize(caller.join("index.js")).expect("canonical current index"))
        );

        fs::remove_dir_all(root).expect("remove test module tree");
    }
}
