pub mod host;
pub mod http_wire;
pub mod ts;

use eno_js::{JsRoot, JsValue, JsVm};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write as _;
use thiserror::Error;

pub use host::{
    JsCallbackTask, RuntimeHost, attach_runtime_host, create_require_function, detach_runtime_host,
    runtime_host, spawn_promise,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubsystemId {
    Core,
    NodeStd,
    EnoApi,
    Vm,
    Container,
    Llm,
    Wasm,
    Custom(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsystemMetadata {
    pub id: SubsystemId,
    pub name: &'static str,
    pub specifier: &'static str,
    pub phase: u8,
    pub engine: &'static str,
    pub feature_flag: Option<&'static str>,
    pub compile_enabled: bool,
    pub implemented: bool,
    pub summary: &'static str,
}

#[derive(Error, Debug)]
pub enum SubsystemError {
    #[error("ERR_ENO_FEATURE_DISABLED: subsystem '{specifier}' requires compile-time feature '{feature}' (Phase {phase}, engine '{engine}')")]
    FeatureDisabled {
        specifier: &'static str,
        feature: &'static str,
        phase: u8,
        engine: &'static str,
    },

    #[error("ERR_ENO_NOT_IMPLEMENTED: subsystem '{specifier}' is stubbed for Phase {phase} ({engine}) and not implemented in Phase 1")]
    NotImplemented {
        specifier: &'static str,
        phase: u8,
        engine: &'static str,
    },

    #[error("JavaScript failure while initializing subsystem: {0}")]
    JsInit(String),
}

pub struct BuiltinModuleInstance {
    pub exports: JsRoot,
    pub named_exports: Vec<String>,
}

impl BuiltinModuleInstance {
    pub fn from_exports(vm: &JsVm, exports_obj: JsValue) -> Result<Self, JsValue> {
        let named_exports = vm.keys(exports_obj)?;
        Ok(Self {
            exports: exports_obj.root(),
            named_exports,
        })
    }
}

pub trait BuiltinModuleFactory: 'static {
    fn specifier(&self) -> &str;
    fn aliases(&self) -> &[&str] {
        &[]
    }
    fn instantiate(&self, vm: &JsVm) -> Result<BuiltinModuleInstance, JsValue>;
}

pub struct ModuleFnFactory<F>
where
    F: Fn(&JsVm) -> Result<JsValue, JsValue> + 'static,
{
    specifier: &'static str,
    aliases: &'static [&'static str],
    builder: F,
}

impl<F> ModuleFnFactory<F>
where
    F: Fn(&JsVm) -> Result<JsValue, JsValue> + 'static,
{
    pub fn new(specifier: &'static str, aliases: &'static [&'static str], builder: F) -> Self {
        Self {
            specifier,
            aliases,
            builder,
        }
    }
}

impl<F> BuiltinModuleFactory for ModuleFnFactory<F>
where
    F: Fn(&JsVm) -> Result<JsValue, JsValue> + 'static,
{
    fn specifier(&self) -> &str {
        self.specifier
    }

    fn aliases(&self) -> &[&str] {
        self.aliases
    }

    fn instantiate(&self, vm: &JsVm) -> Result<BuiltinModuleInstance, JsValue> {
        let obj = (self.builder)(vm)?;
        BuiltinModuleInstance::from_exports(vm, obj)
    }
}

pub trait EnoSubsystem: 'static {
    fn metadata(&self) -> SubsystemMetadata;
    fn modules(&self) -> Vec<Box<dyn BuiltinModuleFactory>> {
        Vec::new()
    }
    fn install_globals(&self, _vm: &JsVm) -> Result<(), JsValue> {
        Ok(())
    }
}

pub struct SubsystemRegistry {
    subsystems: Vec<Box<dyn EnoSubsystem>>,
    factories: HashMap<String, usize>,
    all_factories: Vec<Box<dyn BuiltinModuleFactory>>,
}

impl SubsystemRegistry {
    pub fn new() -> Self {
        Self {
            subsystems: Vec::new(),
            factories: HashMap::new(),
            all_factories: Vec::new(),
        }
    }

    pub fn register(&mut self, subsystem: Box<dyn EnoSubsystem>) {
        for module in subsystem.modules() {
            let idx = self.all_factories.len();
            self.factories.insert(module.specifier().to_string(), idx);
            for alias in module.aliases() {
                self.factories.insert((*alias).to_string(), idx);
            }
            self.all_factories.push(module);
        }
        self.subsystems.push(subsystem);
    }

    pub fn register_future_stubs(&mut self) {
        if !self.has_builtin("eno:vm") {
            self.register(Box::new(FutureStubSubsystem::vm()));
        }
        if !self.has_builtin("eno:container") {
            self.register(Box::new(FutureStubSubsystem::container()));
        }
        if !self.has_builtin("eno:llm") {
            self.register(Box::new(FutureStubSubsystem::llm()));
        }
        if !self.has_builtin("eno:wasm") {
            self.register(Box::new(FutureStubSubsystem::wasm()));
        }
    }

    pub fn install_all_globals(&self, vm: &JsVm) -> Result<(), JsValue> {
        for sub in &self.subsystems {
            sub.install_globals(vm)?;
        }
        Ok(())
    }

    pub fn has_builtin(&self, specifier: &str) -> bool {
        self.factories.contains_key(specifier)
    }

    pub fn canonical_specifier<'a>(&'a self, specifier: &str) -> Option<&'a str> {
        self.factories
            .get(specifier)
            .map(|&idx| self.all_factories[idx].specifier())
    }

    pub fn list_builtin_specifiers(&self) -> Vec<String> {
        let mut list: Vec<String> = self.factories.keys().cloned().collect();
        list.sort();
        list
    }

    pub fn instantiate_builtin(&self, vm: &JsVm, specifier: &str) -> Option<Result<BuiltinModuleInstance, JsValue>> {
        let idx = *self.factories.get(specifier)?;
        Some(self.all_factories[idx].instantiate(vm))
    }

    pub fn metadata_list(&self) -> Vec<SubsystemMetadata> {
        self.subsystems.iter().map(|s| s.metadata()).collect()
    }
}

impl Default for SubsystemRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Generates pure ES Module source delegating named & default exports from `import.meta.__enoExports`.
pub fn build_esm_wrapper_code(named_exports: &[String]) -> String {
    let mut code = String::from("const __m = import.meta.__enoExports;\n");
    for name in named_exports {
        if is_valid_js_export_ident(name) {
            let _ = writeln!(code, "export const {name} = __m[{name:?}];");
        }
    }
    code.push_str("export default (__m && __m.__esModule && 'default' in __m) ? __m.default : __m;\n");
    code
}

pub fn is_valid_js_export_ident(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    const RESERVED: &[&str] = &[
        "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete",
        "do", "else", "enum", "export", "extends", "false", "finally", "for", "function", "if",
        "import", "in", "instanceof", "new", "null", "return", "super", "switch", "this", "throw",
        "true", "try", "typeof", "var", "void", "while", "with", "yield", "let", "static",
        "implements", "interface", "package", "private", "protected", "public", "await", "eval",
        "arguments",
    ];
    if RESERVED.contains(&name) {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

struct FutureStubSubsystem {
    meta: SubsystemMetadata,
    stub_methods: &'static [&'static str],
}

impl FutureStubSubsystem {
    fn vm() -> Self {
        Self {
            meta: SubsystemMetadata {
                id: SubsystemId::Vm,
                name: "vm",
                specifier: "eno:vm",
                phase: 2,
                engine: "rust-vmm",
                feature_flag: Some("vm"),
                compile_enabled: cfg!(feature = "vm"),
                implemented: false,
                summary: "MicroVM virtualization engine placeholder (Phase 2: rust-vmm)",
            },
            stub_methods: &["createVM", "launch"],
        }
    }

    fn container() -> Self {
        Self {
            meta: SubsystemMetadata {
                id: SubsystemId::Container,
                name: "container",
                specifier: "eno:container",
                phase: 3,
                engine: "Kiri",
                feature_flag: Some("container"),
                compile_enabled: cfg!(feature = "container"),
                implemented: false,
                summary: "Container runtime placeholder (Phase 3: Kiri)",
            },
            stub_methods: &["createContainer", "run"],
        }
    }

    fn llm() -> Self {
        Self {
            meta: SubsystemMetadata {
                id: SubsystemId::Llm,
                name: "llm",
                specifier: "eno:llm",
                phase: 4,
                engine: "mistral.rs",
                feature_flag: Some("llm"),
                compile_enabled: cfg!(feature = "llm"),
                implemented: false,
                summary: "Local LLM inference placeholder (Phase 4: mistral.rs / llama.cpp)",
            },
            stub_methods: &["loadModel", "generate"],
        }
    }

    fn wasm() -> Self {
        Self {
            meta: SubsystemMetadata {
                id: SubsystemId::Wasm,
                name: "wasm",
                specifier: "eno:wasm",
                phase: 5,
                engine: "LibWasm",
                feature_flag: Some("wasm"),
                compile_enabled: cfg!(feature = "wasm"),
                implemented: false,
                summary: "WebAssembly engine placeholder (Phase 5: Ladybird LibWasm)",
            },
            stub_methods: &["instantiate", "compile"],
        }
    }
}

impl EnoSubsystem for FutureStubSubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        self.meta.clone()
    }

    fn modules(&self) -> Vec<Box<dyn BuiltinModuleFactory>> {
        let meta = self.meta.clone();
        let methods = self.stub_methods;
        vec![Box::new(ModuleFnFactory::new(
            self.meta.specifier,
            &[],
            move |vm| {
                let obj = vm.create_object();
                vm.set(obj, "available", vm.bool(false))?;
                vm.set(obj, "implemented", vm.bool(false))?;
                vm.set(obj, "compileEnabled", vm.bool(meta.compile_enabled))?;
                vm.set(obj, "phase", vm.int32(i32::from(meta.phase)))?;
                vm.set_str(obj, "specifier", meta.specifier)?;
                vm.set_str(obj, "engine", meta.engine)?;
                vm.set_str(obj, "summary", meta.summary)?;
                if let Some(flag) = meta.feature_flag {
                    vm.set_str(obj, "feature", flag)?;
                }

                for &method_name in methods {
                    let spec = meta.specifier;
                    let eng = meta.engine;
                    let phase = meta.phase;
                    let enabled = meta.compile_enabled;
                    let flag = meta.feature_flag.unwrap_or("unknown");
                    vm.set_method(obj, method_name, 0, move |vm, _this, _args| {
                        if enabled {
                            vm.throw_code_error(
                                "ERR_ENO_NOT_IMPLEMENTED",
                                &format!(
                                    "Subsystem '{spec}' ({eng}, Phase {phase}) is reserved and not implemented in Phase 1"
                                ),
                            )
                        } else {
                            vm.throw_code_error(
                                "ERR_ENO_FEATURE_DISABLED",
                                &format!(
                                    "Subsystem '{spec}' ({eng}, Phase {phase}) requires compile-time Cargo feature '{flag}'"
                                ),
                            )
                        }
                    })?;
                }
                Ok(obj)
            },
        ))]
    }
}
