pub mod backend;
pub mod extensions;
pub mod js_api;
pub mod router;
pub mod worker;

use std::sync::Arc;

#[cfg(all(feature = "ai-static", feature = "ai-plugins"))]
compile_error!("Features `ai-static` and `ai-plugins` are mutually exclusive; enable only one.");

pub use backend::{
    ActiveBackendSummary, DeviceBackend, DeviceInfo, DevicePlacement, DeviceSpec, DeviceTarget,
    DeviceType, LlamaBackendManager, ResolvedPlacement, SplitMode,
};
pub use js_api::{EnoAiSubsystem, configure_from_json, load_from_json, run_from_json};
pub use router::AiRouter;

#[derive(Debug, thiserror::Error)]
pub enum AiError {
    #[error("DeviceUnavailableError: {0}")]
    DeviceUnavailable(String),
    #[error("QueueFullError: {0}")]
    QueueFull(String),
    #[error("ModelNotFoundError: {0}")]
    ModelNotFound(String),
    #[error("InvalidInputError: {0}")]
    InvalidInput(String),
    #[error("CancelledError: {0}")]
    Cancelled(String),
    #[error("EngineError: {0}")]
    Engine(String),
}

pub fn shared_backend() -> Arc<LlamaBackendManager> {
    LlamaBackendManager::global()
}
