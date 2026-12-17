#[cfg(feature = "container")]
mod container_api;
mod cron_api;
mod ffi_api;
mod fs_api;
mod http_api;
mod router_api;
mod runtime_env_proc;
mod s3_api;
mod sftp_api;
mod sqlx_api;
mod ssh_api;
mod tls_api;
mod tui_api;
mod uds_api;
mod vector_api;
mod websearch_api;

use eno_ext::{BuiltinModuleFactory, EnoSubsystem, ModuleFnFactory, SubsystemId, SubsystemMetadata};
use eno_js::{JsValue, JsVm};

pub struct EnoApiSubsystem;

impl EnoSubsystem for EnoApiSubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        SubsystemMetadata {
            id: SubsystemId::EnoApi,
            name: "eno-api",
            specifier: "eno:*",
            phase: 1,
            engine: "eno-rust",
            feature_flag: Some("eno-std"),
            compile_enabled: true,
            implemented: true,
            summary: "Phase 1/3 Eno native APIs (eno:runtime, eno:color, eno:fs, eno:http, eno:env, eno:process, eno:tui, eno:ffi, eno:ssh, eno:sftp, eno:tls, eno:cron, eno:vector, eno:s3, eno:sqlx, eno:container, eno:uds, eno:websearch)",
        }
    }

    fn modules(&self) -> Vec<Box<dyn BuiltinModuleFactory>> {
        let mut mods: Vec<Box<dyn BuiltinModuleFactory>> = vec![
            Box::new(ModuleFnFactory::new("eno:runtime", &[], runtime_env_proc::register_eno_runtime)),
            Box::new(ModuleFnFactory::new("eno:color", &[], runtime_env_proc::register_eno_color)),
            Box::new(ModuleFnFactory::new("eno:env", &[], runtime_env_proc::register_eno_env)),
            Box::new(ModuleFnFactory::new("eno:process", &[], runtime_env_proc::register_eno_process)),
            Box::new(ModuleFnFactory::new("eno:fs", &[], fs_api::register_eno_fs)),
            Box::new(ModuleFnFactory::new("eno:http", &[], http_api::register_eno_http)),
            Box::new(ModuleFnFactory::new("eno:tui", &[], tui_api::register_eno_tui)),
            Box::new(ModuleFnFactory::new("eno:ffi", &["bun:ffi"], ffi_api::register_eno_ffi)),
            Box::new(ModuleFnFactory::new("eno:ssh", &[], ssh_api::register_eno_ssh)),
            Box::new(ModuleFnFactory::new("eno:sftp", &[], sftp_api::register_eno_sftp)),
            Box::new(ModuleFnFactory::new("eno:tls", &[], tls_api::register_eno_tls)),
            Box::new(ModuleFnFactory::new("eno:cron", &[], cron_api::register_eno_cron)),
            Box::new(ModuleFnFactory::new("eno:vector", &[], vector_api::register_eno_vector)),
            Box::new(ModuleFnFactory::new("eno:s3", &[], s3_api::register_eno_s3)),
            Box::new(ModuleFnFactory::new("eno:sqlx", &[], sqlx_api::register_eno_sqlx)),
            Box::new(ModuleFnFactory::new("eno:uds", &["eno:ipc"], uds_api::register_eno_uds)),
            Box::new(ModuleFnFactory::new("eno:websearch", &[], websearch_api::register_eno_websearch)),
            Box::new(ModuleFnFactory::new("eno:router", &[], router_api::register_eno_router)),
        ];
        #[cfg(feature = "container")]
        mods.push(Box::new(ModuleFnFactory::new(
            "eno:container",
            &["eno:con"],
            container_api::register_eno_container,
        )));
        mods
    }
}
