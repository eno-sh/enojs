pub mod eno_file;
pub mod host;
pub mod import_meta_glob;
pub mod loader;
pub mod parsers;
pub mod project_config;
pub mod timers;
pub mod vfs;

use anyhow::{Result, bail};
use eno_console::{ColorMode, ConsoleConfig, InspectOptions, install_console_global, inspect_value};
use eno_ext::{RuntimeHost, SubsystemRegistry, attach_runtime_host, detach_runtime_host};
use eno_js::{JsValue, JsVm, PromiseState};
use host::{EnoRuntimeHost, set_thread_vm};
use loader::{ModuleKind, ModuleLoader, detect_module_kind, prepare_file_source};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub struct RuntimeConfig {
    pub args: Vec<String>,
    pub color_mode: ColorMode,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            args: Vec::new(),
            color_mode: ColorMode::Auto,
        }
    }
}

pub struct EnoRuntime {
    host: Rc<EnoRuntimeHost>,
    loader: Rc<ModuleLoader>,
    _registry: Rc<RefCell<SubsystemRegistry>>,
    color_mode: ColorMode,
    // Keep `vm` last so all host caches (`loader`, `host`) drop before LibGC's Heap tears down.
    vm: JsVm,
}

impl EnoRuntime {
    pub fn new(config: RuntimeConfig) -> Result<Self> {
        if let Ok(Some(proj_cfg)) = project_config::discover_project_config(None) {
            project_config::apply_project_env_defaults(&proj_cfg);
        }
        let vm = JsVm::new()?;
        let host = Rc::new(EnoRuntimeHost::new(config.args.clone(), config.color_mode));
        let registry = Rc::new(RefCell::new(SubsystemRegistry::new()));

        {
            let mut reg = registry.borrow_mut();
            #[cfg(feature = "node-std")]
            reg.register(Box::new(eno_node::EnoNodeSubsystem {
                console_config: ConsoleConfig {
                    mode: config.color_mode,
                },
            }));
            #[cfg(feature = "eno-std")]
            reg.register(Box::new(eno_api::EnoApiSubsystem));
            reg.register(Box::new(project_config::EnoConfigSubsystem));
            #[cfg(feature = "ai")]
            reg.register(Box::new(eno_ai::EnoAiSubsystem));
            reg.register_future_stubs();
        }

        host.set_registry_snapshot(
            registry.borrow().metadata_list(),
            registry.borrow().list_builtin_specifiers(),
        );

        attach_runtime_host(&vm, host.clone());
        set_thread_vm(Some(vm.clone()));

        let loader = Rc::new(ModuleLoader::new(registry.clone()));

        // Wire JS module resolution & CommonJS require
        let loader_esm = loader.clone();
        vm.set_module_resolver(move |vm, referrer, spec, attr| {
            loader_esm.resolve_esm(vm, referrer, spec, attr)
        });

        let loader_req = loader.clone();
        host.set_require_hook(move |vm, parent_dir, spec| {
            loader_req.require_from_dir(vm, Path::new(parent_dir), spec)
        });

        let loader_res = loader.clone();
        host.set_resolve_hook(move |vm, parent_dir, spec| {
            loader_res.resolve_require_path(vm, Path::new(parent_dir), spec)
        });

        let loader_meta = loader.clone();
        vm.set_import_meta_hook(move |vm, meta_bag, filename| {
            loader_meta.populate_import_meta(vm, meta_bag, filename)
        });

        // Wire JS::Agent::spin_event_loop_until
        let host_spin = host.clone();
        vm.set_spin_event_loop(move |vm, goal| {
            while !goal() {
                host_spin.drain_ready_tasks(vm);
                if goal() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });

        install_console_global(
            &vm,
            ConsoleConfig {
                mode: config.color_mode,
            },
        )
        .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        timers::install_timer_and_clone_globals(&vm, &host)
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        registry
            .borrow()
            .install_all_globals(&vm)
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        // A cooperative console.exit keeps shutdown inside the runtime host so
        // the CLI can return the requested status instead of terminating from JS.
        let console = vm
            .get(vm.global(), "console")
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;
        let exit_host = host.clone();
        vm.set_method(console, "exit", 0, move |vm, _, args| {
            let code = args
                .first()
                .filter(|value| !value.is_undefined())
                .and_then(|value| value.as_f64())
                .map(|value| value as i32)
                .unwrap_or(0);
            exit_host.request_exit(code);
            Ok(vm.undefined())
        })
        .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        // Internal helpers for smart asset ESM imports (`EnoFile` and `with { type: "bytes" }`).
        let g = vm.global();
        let make_file_fn = vm
            .create_function("__enoMakeFile", 2, |vm, _, args| {
                let path_s = args
                    .first()
                    .and_then(|v| vm.to_utf8(*v).ok())
                    .unwrap_or_default();
                if path_s.contains('\0') {
                    return vm.throw_type_error("Invalid null byte in asset path");
                }
                let embedded = args.get(1).is_some_and(|v| v.to_bool());
                let ef = if embedded {
                    eno_file::EnoFile::from_embedded(&path_s)
                } else {
                    eno_file::EnoFile::from_disk(Path::new(&path_s))
                };
                eno_file::build_eno_file_object(vm, ef)
            })
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;
        vm.set(g, "__enoMakeFile", make_file_fn)
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        let make_bytes_fn = vm
            .create_function("__enoMakeFileBytes", 2, |vm, _, args| {
                let path_s = args
                    .first()
                    .and_then(|v| vm.to_utf8(*v).ok())
                    .unwrap_or_default();
                if path_s.contains('\0') {
                    return vm.throw_type_error("Invalid null byte in asset path");
                }
                let embedded = args.get(1).is_some_and(|v| v.to_bool());
                let ef = if embedded {
                    eno_file::EnoFile::from_embedded(&path_s)
                } else {
                    eno_file::EnoFile::from_disk(Path::new(&path_s))
                };
                let bytes = ef
                    .read_bytes()
                    .map_err(|e| vm.create_error(eno_js::ErrorKind::Error, &e.to_string(), None))?;
                vm.create_uint8_array(&bytes)
            })
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;
        vm.set(g, "__enoMakeFileBytes", make_bytes_fn)
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        install_global_eno_namespace(&vm, &loader, &registry)
            .map_err(|e| anyhow::anyhow!(vm.format_error(e)))?;

        Ok(Self {
            vm,
            host,
            loader,
            _registry: registry,
            color_mode: config.color_mode,
        })
    }

    pub fn vm(&self) -> &JsVm {
        &self.vm
    }

    pub async fn shutdown(&self) {
        self.host.shutdown().await;
    }

    pub fn format_exception(&self, err: JsValue) -> String {
        self.vm.format_error(err)
    }

    pub fn inspect_value(&self, val: JsValue, color: bool) -> String {
        inspect_value(
            &self.vm,
            val,
            InspectOptions {
                colors: color,
                depth: 4,
                show_hidden: false,
            },
        )
    }

    fn transpile_eval_if_needed<'a>(
        &self,
        code: &'a str,
        label: &str,
        as_module: bool,
    ) -> std::borrow::Cow<'a, str> {
        let valid_js = if as_module {
            self.vm.check_module(code, label).is_ok()
        } else {
            self.vm.check_script(code, label).is_ok()
        };
        if valid_js {
            return std::borrow::Cow::Borrowed(code);
        }
        if let Ok(ts_js) = eno_ext::ts::transpile_typescript(
            code,
            &eno_ext::ts::TranspileOptions {
                tsx: false,
                mode: eno_ext::ts::StripMode::Transform,
            },
        ) {
            let valid_ts = if as_module {
                self.vm.check_module(&ts_js, label).is_ok()
            } else {
                self.vm.check_script(&ts_js, label).is_ok()
            };
            if valid_ts {
                return std::borrow::Cow::Owned(ts_js);
            }
        }
        std::borrow::Cow::Borrowed(code)
    }

    pub async fn run_eval(&self, code: &str, as_module: bool) -> Result<JsValue> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
        let eval_path = cwd.join("[eval]");
        let eval_str = eval_path.to_string_lossy().into_owned();
        self.loader.set_main_entry(Some(&eval_str));
        let eval_code = self.transpile_eval_if_needed(code, &eval_str, as_module);
        if as_module {
            let transformed =
                import_meta_glob::transform_import_meta_glob(&eval_code, Some(&eval_path), &cwd);
            let module = self
                .vm
                .parse_source_module(&transformed, &eval_str)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            let eval_promise = module
                .run(&self.vm)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            self.host.run_until_idle_watching(&self.vm, Some(eval_promise)).await;
            self.check_promise_and_rejections(eval_promise)?;
            Ok(eval_promise)
        } else {
            self.install_repl_require(&cwd)?;
            let val = self
                .vm
                .eval_script(&eval_code, &eval_str)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            self.host.run_until_idle(&self.vm).await;
            self.report_unhandled_rejections()?;
            Ok(val)
        }
    }

    pub async fn run_file(&self, file_path: &Path, force_module: Option<bool>) -> Result<()> {
        let raw_str = file_path.to_string_lossy().into_owned();
        let (abs, abs_str, source) = if let Some(vfs) = vfs::global_vfs() {
            let norm = vfs::normalize_vfs_path(&raw_str);
            if vfs.exists(&norm) {
                let bytes = vfs
                    .read_bytes(&norm)
                    .map_err(|e| anyhow::anyhow!("Failed to read embedded '{}': {e}", norm))?;
                let text = String::from_utf8(bytes)
                    .map_err(|e| anyhow::anyhow!("Invalid UTF-8 in embedded '{}': {e}", norm))?;
                (PathBuf::from(&norm), norm, text)
            } else {
                let abs = std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
                let abs_str = abs.to_string_lossy().into_owned();
                let source = std::fs::read_to_string(&abs)
                    .map_err(|e| anyhow::anyhow!("Failed to read '{}': {e}", abs.display()))?;
                (abs, abs_str, source)
            }
        } else {
            let abs = std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
            let abs_str = abs.to_string_lossy().into_owned();
            let source = std::fs::read_to_string(&abs)
                .map_err(|e| anyhow::anyhow!("Failed to read '{}': {e}", abs.display()))?;
            (abs, abs_str, source)
        };
        self.loader.set_main_entry(Some(&abs_str));
        let clean = prepare_file_source(&abs, &source)
            .map_err(|msg| anyhow::anyhow!("SyntaxError in '{}': {msg}", abs.display()))?;

        let use_esm = match force_module {
            Some(b) => b,
            None => detect_module_kind(&self.vm, &abs, &clean) == ModuleKind::Esm,
        };

        if use_esm {
            let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
            let transformed =
                import_meta_glob::transform_import_meta_glob(&clean, Some(&abs), &cwd);
            let module = self
                .vm
                .parse_source_module(&transformed, &abs_str)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            let eval_promise = module
                .run(&self.vm)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            self.host.run_until_idle_watching(&self.vm, Some(eval_promise)).await;
            self.check_promise_and_rejections(eval_promise)?;
        } else {
            let parent_dir = abs.parent().unwrap_or_else(|| Path::new("."));
            self.loader
                .require_from_dir(&self.vm, parent_dir, &abs_str)
                .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
            self.host.run_until_idle(&self.vm).await;
            self.report_unhandled_rejections()?;
        }

        if let Some(code) = self.host.exit_code() {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Ok(())
    }

    pub fn check_file(&self, file_path: &Path, force_module: Option<bool>) -> Result<()> {
        let abs = std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
        let source = std::fs::read_to_string(&abs)
            .map_err(|e| anyhow::anyhow!("Failed to check '{}': {e}", abs.display()))?;
        let clean = prepare_file_source(&abs, &source)
            .map_err(|msg| anyhow::anyhow!("SyntaxError in '{}': {msg}", abs.display()))?;
        let use_esm = match force_module {
            Some(b) => b,
            None => detect_module_kind(&self.vm, &abs, &clean) == ModuleKind::Esm,
        };
        let fname = abs.to_string_lossy();
        let res = if use_esm {
            self.vm.check_module(&clean, &fname)
        } else {
            self.vm.check_script(&clean, &fname)
        };
        res.map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))
    }

    pub async fn eval_repl(&self, code: &str) -> Result<JsValue> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
        self.install_repl_require(&cwd)?;
        let val = self
            .vm
            .eval_script(code, "<repl>")
            .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
        self.host.run_until_idle(&self.vm).await;
        self.report_unhandled_rejections()?;
        Ok(val)
    }

    fn install_repl_require(&self, dir: &Path) -> Result<()> {
        let dir_s = dir.to_string_lossy().into_owned();
        let g = self.vm.global();
        let req = eno_ext::create_require_function(&self.vm, dir_s)
            .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
        self.vm
            .set(g, "require", req)
            .map_err(|e| anyhow::anyhow!(self.vm.format_error(e)))?;
        Ok(())
    }

    fn check_promise_and_rejections(&self, promise: JsValue) -> Result<()> {
        if let Some(PromiseState::Rejected(err)) = self.vm.promise_state(promise) {
            self.vm.mark_promise_handled(promise);
            bail!("{}", self.vm.format_error(err));
        }
        self.report_unhandled_rejections()
    }

    fn report_unhandled_rejections(&self) -> Result<()> {
        let rejections = self.vm.take_unhandled_rejections();
        if let Some(first) = rejections.first() {
            let p = first.value();
            if let Some(PromiseState::Rejected(err)) = self.vm.promise_state(p) {
                bail!("Unhandled promise rejection: {}", self.vm.format_error(err));
            }
        }
        Ok(())
    }

    pub fn color_mode(&self) -> ColorMode {
        self.color_mode
    }
}

impl Drop for EnoRuntime {
    fn drop(&mut self) {
        self.loader.clear();
        self.host.clear_hooks();
        detach_runtime_host(&self.vm);
        set_thread_vm(None);
    }
}

pub fn compiled_features() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut f = Vec::new();
    #[cfg(feature = "js")]
    f.push("js");
    #[cfg(feature = "node-std")]
    f.push("node-std");
    #[cfg(feature = "eno-std")]
    f.push("eno-std");
    #[cfg(feature = "vm")]
    f.push("vm");
    #[cfg(feature = "container")]
    f.push("container");
    #[cfg(feature = "llm")]
    f.push("llm");
    #[cfg(feature = "ai")]
    f.push("ai");
    #[cfg(feature = "wasm")]
    f.push("wasm");
    f
}

fn install_global_eno_namespace(
    vm: &JsVm,
    loader: &Rc<ModuleLoader>,
    registry: &Rc<RefCell<SubsystemRegistry>>,
) -> Result<(), JsValue> {
    let loader_ref = loader.clone();
    let get_builtin_fn = vm.create_function("__enoGetBuiltin", 1, move |vm, _, args| {
        let spec = args
            .first()
            .and_then(|v| vm.to_utf8(*v).ok())
            .unwrap_or_default();
        loader_ref.get_or_instantiate_builtin(vm, &spec)
    })?;

    let mut eno_specs: Vec<String> = registry
        .borrow()
        .list_builtin_specifiers()
        .into_iter()
        .filter(|s| s.starts_with("eno:"))
        .collect();
    eno_specs.sort();
    eno_specs.dedup();

    let specs_json = serde_json::to_string(&eno_specs).unwrap_or_else(|_| "[]".to_string());
    let features_json =
        serde_json::to_string(&compiled_features()).unwrap_or_else(|_| "[]".to_string());
    let version_json =
        serde_json::to_string(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| "\"0.1.0\"".to_string());

    let script = format!(
        r#"(function(getBuiltin, makeFile) {{
  const prevEno = (globalThis.Eno && typeof globalThis.Eno === "object") ? globalThis.Eno : {{}};
  const eno = Object.assign({{}}, prevEno);
  Object.defineProperty(eno, "version", {{ value: {version_json}, enumerable: true }});
  Object.defineProperty(eno, "features", {{ value: {features_json}, enumerable: true }});
  Object.defineProperty(eno, "file", {{
    value: function(p) {{ return makeFile(String(p), false); }},
    enumerable: true,
    configurable: true,
    writable: true,
  }});

  const specs = {specs_json};
  for (const spec of specs) {{
    const prop = spec.slice(4);
    if (!prop) continue;
    Object.defineProperty(eno, prop, {{
      enumerable: true,
      configurable: true,
      get() {{
        const mod = getBuiltin(spec);
        const val = (spec === "eno:ai" && mod && mod.ai) ? mod.ai : mod;
        Object.defineProperty(eno, prop, {{
          value: val,
          enumerable: true,
          configurable: true,
          writable: true,
        }});
        return val;
      }},
    }});
  }}

  if (!Object.prototype.hasOwnProperty.call(eno, "FileSystemRouter") && eno.router) {{
    Object.defineProperty(eno, "FileSystemRouter", {{
      enumerable: true,
      configurable: true,
      get() {{
        const r = eno.router;
        const ctor = r && r.FileSystemRouter;
        Object.defineProperty(eno, "FileSystemRouter", {{
          value: ctor,
          enumerable: true,
          configurable: true,
          writable: true,
        }});
        return ctor;
      }},
    }});
  }}

  globalThis.eno = eno;
  globalThis.Eno = eno;
}})"#
    );

    let g = vm.global();
    let make_file_fn = vm.get(g, "__enoMakeFile")?;
    let installer = vm.eval_script(&script, "<eno:global-namespace>")?;
    vm.call(installer, vm.undefined(), &[get_builtin_fn, make_file_fn])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{EnoRuntime, RuntimeConfig};
    use eno_ext::RuntimeHost;

    #[tokio::test]
    async fn console_exit_requests_the_given_status_code() {
        for code in [0, 1] {
            let runtime = EnoRuntime::new(RuntimeConfig::default()).expect("create runtime");
            runtime
                .eval_repl(&format!("console.exit({code})"))
                .await
                .expect("evaluate console.exit");
            assert_eq!(runtime.host.exit_code(), Some(code));
        }
    }
}
