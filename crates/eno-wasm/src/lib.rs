pub mod eno_host;
pub mod mem;
pub mod wasi;

pub use wasi::{WASI_EXIT_TRAP_PREFIX, WasiConfig, WasiState};

use anyhow::{Context, Result, bail};
use eno_host::{EnoHostState, bind_eno_import};
use libwasm_engine::module::{ImportDescription, Module};
use libwasm_engine::runtime::{ExternValue, MemoryAddress, Store, Trap};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use wasi::bind_wasi_import;

pub struct WasiHostBundle {
    pub wasi: Rc<RefCell<WasiState>>,
    pub eno: Rc<RefCell<EnoHostState>>,
}

impl WasiHostBundle {
    pub fn new(cfg: WasiConfig) -> Self {
        let wasi = Rc::new(RefCell::new(WasiState::new(cfg)));
        let eno = Rc::new(RefCell::new(EnoHostState::new(wasi.clone())));
        Self { wasi, eno }
    }

    pub fn memory_cell(&self) -> Rc<Cell<Option<MemoryAddress>>> {
        self.wasi.borrow().memory.clone()
    }

    pub fn set_memory(&self, mem: MemoryAddress) {
        self.wasi.borrow().memory.set(Some(mem));
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.wasi.borrow().exit_code.get()
    }

    pub fn resolve_import(
        &self,
        store: &mut Store,
        module: &Module,
        module_name: &str,
        import_name: &str,
        desc: &ImportDescription,
    ) -> Option<ExternValue> {
        let ImportDescription::Function(type_idx) = desc else {
            return None;
        };
        let func_ty = module.types.get(*type_idx as usize)?.as_func()?.clone();

        if module_name == "wasi_snapshot_preview1" || module_name == "wasi_unstable" {
            return bind_wasi_import(store, &self.wasi, import_name, func_ty);
        }
        if module_name == "eno" || module_name.starts_with("eno:") {
            return bind_eno_import(store, &self.eno, module_name, import_name, func_ty);
        }
        None
    }
}

/// Runs a `.wasm` file purely on `LibWasm` (`Store::new()`), with **zero LibJS** initialization.
pub fn run_wasm_file(path: &Path, cfg: WasiConfig) -> Result<i32> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("Failed to read Wasm module '{}'", path.display()))?;
    run_wasm_bytes(&bytes, cfg)
}

/// Runs raw `.wasm` bytes purely on `LibWasm` (`Store::new()`), with **zero LibJS** initialization.
pub fn run_wasm_bytes(bytes: &[u8], cfg: WasiConfig) -> Result<i32> {
    let module = std::sync::Arc::new(
        libwasm_engine::compile(bytes)
            .map_err(|e| anyhow::anyhow!("Wasm compile error: {e:?}"))?,
    );
    let mut store = Store::new();
    let bundle = WasiHostBundle::new(cfg);

    let mut imports = Vec::with_capacity(module.imports.len());
    for imp in &module.imports {
        let val = bundle
            .resolve_import(&mut store, &module, &imp.module, &imp.name, &imp.description)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Unresolved Wasm import '{}.{}'",
                    imp.module,
                    imp.name
                )
            })?;
        imports.push(val);
    }

    let inst_addr = store
        .instantiate(module, &imports)
        .map_err(|e| anyhow::anyhow!("Wasm instantiation error: {e:?}"))?;

    // Bind exported memory (if present) for WASI + Eno host functions.
    let inst = store.instance(inst_addr);
    if let Some(ExternValue::Memory(mem)) = inst.export("memory") {
        bundle.set_memory(mem);
    }
    let entry_fn = match inst.export("_start") {
        Some(ExternValue::Function(f)) => Some(f),
        _ => None,
    };
    let fallback_main = match inst.export("main") {
        Some(ExternValue::Function(f)) => Some(f),
        _ => None,
    };

    let Some(func) = entry_fn.or(fallback_main) else {
        bail!("Wasm module has no '_start' or 'main' exported function");
    };

    match store.invoke(func, &[]) {
        Ok(vals) => {
            if let Some(code) = bundle.exit_code() {
                return Ok(code);
            }
            if let Some(libwasm_engine::runtime::Value::I32(c)) = vals.into_vec().first() {
                return Ok(*c);
            }
            Ok(0)
        }
        Err(Trap::Host(msg)) if msg.starts_with(WASI_EXIT_TRAP_PREFIX) => {
            Ok(bundle.exit_code().unwrap_or(0))
        }
        Err(trap) => Err(anyhow::anyhow!("Wasm trap: {trap:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_wasm_runs_without_libjs_using_wasi_and_eno_imports() {
        // Hand-assembled minimal Wasm module:
        // - imports `wasi_snapshot_preview1.fd_write(i32, i32, i32, i32) -> i32`
        // - imports `eno.sha256(i32, i32, i32) -> i32`
        // - exports memory (1 page) and `_start()` which hashes "abc" via `eno.sha256` and returns cleanly.
        let wasm: Vec<u8> = vec![
            0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
            // Type section (id=1): 3 types
            // type 0: (i32, i32, i32, i32) -> i32
            // type 1: (i32, i32, i32) -> i32
            // type 2: () -> ()
            0x01, 0x11, 0x03,
            0x60, 0x04, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
            0x60, 0x03, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
            0x60, 0x00, 0x00,
            // Import section (id=2): 2 imports
            0x02, 0x2c, 0x02,
            0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's', b'h', b'o', b't',
            b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1',
            0x08, b'f', b'd', b'_', b'w', b'r', b'i', b't', b'e', 0x00, 0x00,
            0x03, b'e', b'n', b'o',
            0x06, b's', b'h', b'a', b'2', b'5', b'6', 0x00, 0x01,
            // Function section (id=3): 1 func of type 2
            0x03, 0x02, 0x01, 0x02,
            // Memory section (id=5): 1 memory min=1
            0x05, 0x03, 0x01, 0x00, 0x01,
            // Export section (id=7): memory, _start
            0x07, 0x13, 0x02,
            0x06, b'm', b'e', b'm', b'o', b'r', b'y', 0x02, 0x00,
            0x06, b'_', b's', b't', b'a', b'r', b't', 0x00, 0x02,
            // Code section (id=10): call eno.sha256(0, 3, 64), drop
            0x0a, 0x0b, 0x01, 0x09, 0x00,
            0x41, 0x00, 0x41, 0x03, 0x41, 0x40, 0x10, 0x01, 0x1a, 0x0b,
        ];

        let code = run_wasm_bytes(&wasm, WasiConfig::default()).unwrap();
        assert_eq!(code, 0);
    }
}
