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

    fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        let mut len = payload.len();
        loop {
            let mut byte = (len & 0x7f) as u8;
            len >>= 7;
            if len != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if len == 0 {
                break;
            }
        }
        out.extend_from_slice(payload);
    }

    #[test]
    fn standalone_wasm_runs_without_libjs_using_wasi_and_eno_imports() {
        // Hand-assembled minimal Wasm module:
        // - imports `wasi_snapshot_preview1.fd_write(i32, i32, i32, i32) -> i32`
        // - imports `eno.sha256(i32, i32, i32) -> i32`
        // - exports memory (1 page) and `_start()` which hashes "abc" via `eno.sha256` and returns cleanly.
        let mut wasm: Vec<u8> = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
        push_section(
            &mut wasm,
            1,
            &[
                0x03,
                0x60, 0x04, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
                0x60, 0x03, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
                0x60, 0x00, 0x00,
            ],
        );
        let mut imports = vec![0x02];
        imports.push(22);
        imports.extend_from_slice(b"wasi_snapshot_preview1");
        imports.push(8);
        imports.extend_from_slice(b"fd_write");
        imports.extend_from_slice(&[0x00, 0x00]);
        imports.push(3);
        imports.extend_from_slice(b"eno");
        imports.push(6);
        imports.extend_from_slice(b"sha256");
        imports.extend_from_slice(&[0x00, 0x01]);
        push_section(&mut wasm, 2, &imports);
        push_section(&mut wasm, 3, &[0x01, 0x02]);
        push_section(&mut wasm, 5, &[0x01, 0x00, 0x01]);
        let mut exports = vec![0x02];
        exports.push(6);
        exports.extend_from_slice(b"memory");
        exports.extend_from_slice(&[0x02, 0x00]);
        exports.push(6);
        exports.extend_from_slice(b"_start");
        exports.extend_from_slice(&[0x00, 0x02]);
        push_section(&mut wasm, 7, &exports);
        let body = [0x00, 0x41, 0x00, 0x41, 0x03, 0x41, 0x40, 0x10, 0x01, 0x1a, 0x0b];
        let mut code = vec![0x01, body.len() as u8];
        code.extend_from_slice(&body);
        push_section(&mut wasm, 10, &code);

        let code = run_wasm_bytes(&wasm, WasiConfig::default()).unwrap();
        assert_eq!(code, 0);
    }
}
