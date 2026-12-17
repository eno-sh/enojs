use crate::AiError;
use llama_cpp_2::llama_backend::LlamaBackend;
#[cfg(feature = "ai-plugins")]
use llama_cpp_2::llama_backend::load_backends_from_path;
use llama_cpp_2::model::params::{LlamaModelParams, LlamaSplitMode};
use llama_cpp_2::{LlamaBackendDevice, LlamaBackendDeviceType, list_llama_ggml_backend_devices};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceType {
    Cpu,
    Gpu,
    Igpu,
    Accel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceBackend {
    Vulkan,
    Cuda,
    Rocm,
    Metal,
    Cpu,
    Rpc,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SplitMode {
    None,
    #[default]
    Layer,
    Row,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: usize,
    pub backend: String,
    pub backend_kind: DeviceBackend,
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub device_type: DeviceType,
    pub vram_total_mb: u64,
    pub vram_free_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(untagged)]
pub enum GpuLayersSpec {
    #[default]
    All,
    Count(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DevicePlacement {
    #[serde(default)]
    pub backend: Option<DeviceBackend>,
    #[serde(default)]
    pub devices: Option<Vec<usize>>,
    #[serde(default)]
    pub main_gpu: Option<i32>,
    #[serde(default)]
    pub gpu_layers: Option<GpuLayersSpec>,
    #[serde(default)]
    pub split_mode: Option<SplitMode>,
    #[serde(default)]
    pub tensor_split: Option<Vec<f32>>,
    #[serde(default)]
    pub threads: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeviceTarget {
    #[default]
    Auto,
    Gpu,
    Cpu,
    Hybrid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DeviceSpec {
    Preset(DeviceTarget),
    Explicit(DevicePlacement),
}

impl Default for DeviceSpec {
    fn default() -> Self {
        Self::Preset(DeviceTarget::Auto)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveBackendSummary {
    pub linking_mode: &'static str,
    pub backends_dir: Option<String>,
    pub loaded_plugins: Vec<String>,
    pub skipped_plugins: Vec<String>,
    pub cpu_count: usize,
    pub gpu_count: usize,
}

#[derive(Debug, Clone)]
pub struct ResolvedPlacement {
    pub effective_mode: DeviceTarget,
    pub n_gpu_layers: u32,
    pub main_gpu: Option<i32>,
    pub split_mode: SplitMode,
    pub devices: Vec<usize>,
    pub threads: Option<u32>,
}

pub struct LlamaBackendManager {
    backend: LlamaBackend,
    state: Mutex<BackendPluginState>,
}

struct BackendPluginState {
    backends_dir: Option<PathBuf>,
    loaded_plugins: Vec<String>,
    skipped_plugins: Vec<String>,
    plugins_initialized: bool,
}

impl LlamaBackendManager {
    pub fn global() -> Arc<Self> {
        static INSTANCE: OnceLock<Arc<LlamaBackendManager>> = OnceLock::new();
        INSTANCE
            .get_or_init(|| {
                let default_dir = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("ggml-backends")));
                let mut skipped_plugins = Vec::new();
                let mut loaded_plugins = Vec::new();
                #[cfg(feature = "ai-plugins")]
                if let Some(ref d) = default_dir {
                    if d.is_dir() {
                        load_backends_from_path(d);
                        if let Ok(entries) = std::fs::read_dir(d) {
                            for entry in entries.flatten() {
                                let name = entry.file_name().to_string_lossy().into_owned();
                                if name.contains("ggml-") {
                                    loaded_plugins.push(name);
                                }
                            }
                        }
                    } else {
                        skipped_plugins.push(format!(
                            "backendsDir '{}' not found (using built-in CPU)",
                            d.display()
                        ));
                    }
                }
                let mut backend = LlamaBackend::init().unwrap_or_else(|e| {
                    panic!("Failed initializing llama.cpp backend: {e}");
                });
                // Suppress noisy llama.cpp C++ stdout spam unless explicitly desired.
                backend.void_logs();
                Arc::new(Self {
                    backend,
                    state: Mutex::new(BackendPluginState {
                        backends_dir: default_dir,
                        loaded_plugins,
                        skipped_plugins,
                        plugins_initialized: true,
                    }),
                })
            })
            .clone()
    }

    pub fn backend(&self) -> &LlamaBackend {
        &self.backend
    }

    pub fn configure_backends_dir(&self, dir: Option<PathBuf>) {
        self.load_plugins_if_needed(dir.as_deref());
    }

    #[cfg(feature = "ai-plugins")]
    fn load_plugins_if_needed(&self, dir: Option<&Path>) {
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if let Some(d) = dir {
            guard.backends_dir = Some(d.to_path_buf());
        }
        let target = guard.backends_dir.clone();
        if let Some(ref d) = target {
            if d.is_dir() {
                load_backends_from_path(d);
                guard.loaded_plugins.clear();
                guard.skipped_plugins.clear();
                if let Ok(entries) = std::fs::read_dir(d) {
                    for entry in entries.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.contains("ggml-") {
                            guard.loaded_plugins.push(name);
                        }
                    }
                }
            } else if !guard.plugins_initialized {
                guard
                    .skipped_plugins
                    .push(format!("backendsDir '{}' not found (using built-in CPU)", d.display()));
            }
        }
        guard.plugins_initialized = true;
    }

    #[cfg(not(feature = "ai-plugins"))]
    fn load_plugins_if_needed(&self, dir: Option<&Path>) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(d) = dir {
                guard.backends_dir = Some(d.to_path_buf());
            }
            guard.plugins_initialized = true;
        }
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        list_llama_ggml_backend_devices()
            .into_iter()
            .map(map_llama_device)
            .collect()
    }

    pub fn summary(&self) -> ActiveBackendSummary {
        let devs = self.devices();
        let gpu_count = devs
            .iter()
            .filter(|d| matches!(d.device_type, DeviceType::Gpu | DeviceType::Igpu))
            .count();
        let cpu_count = devs
            .iter()
            .filter(|d| matches!(d.device_type, DeviceType::Cpu))
            .count();
        let guard = self.state.lock().ok();
        ActiveBackendSummary {
            linking_mode: if cfg!(feature = "ai-plugins") {
                "ai-plugins"
            } else {
                "ai-static"
            },
            backends_dir: guard
                .as_ref()
                .and_then(|g| g.backends_dir.as_ref().map(|p| p.to_string_lossy().into_owned())),
            loaded_plugins: guard
                .as_ref()
                .map(|g| g.loaded_plugins.clone())
                .unwrap_or_default(),
            skipped_plugins: guard
                .as_ref()
                .map(|g| g.skipped_plugins.clone())
                .unwrap_or_default(),
            cpu_count,
            gpu_count,
        }
    }

    pub fn resolve_placement(
        &self,
        spec: &DeviceSpec,
        gpu_layers_override: Option<u32>,
        split_override: Option<SplitMode>,
        threads_override: Option<u32>,
    ) -> Result<ResolvedPlacement, AiError> {
        let devs = self.devices();
        let gpu_devs: Vec<&DeviceInfo> = devs
            .iter()
            .filter(|d| matches!(d.device_type, DeviceType::Gpu | DeviceType::Igpu))
            .collect();

        match spec {
            DeviceSpec::Preset(DeviceTarget::Cpu) => Ok(ResolvedPlacement {
                effective_mode: DeviceTarget::Cpu,
                n_gpu_layers: 0,
                main_gpu: None,
                split_mode: SplitMode::None,
                devices: Vec::new(),
                threads: threads_override,
            }),
            DeviceSpec::Preset(DeviceTarget::Gpu) => {
                if gpu_devs.is_empty() {
                    return Err(AiError::DeviceUnavailable(
                        "device='gpu' requested, but no GPU backend is available".to_string(),
                    ));
                }
                Ok(ResolvedPlacement {
                    effective_mode: DeviceTarget::Gpu,
                    n_gpu_layers: gpu_layers_override.unwrap_or(999),
                    main_gpu: Some(gpu_devs[0].id as i32),
                    split_mode: split_override.unwrap_or(SplitMode::Layer),
                    devices: gpu_devs.iter().map(|d| d.id).collect(),
                    threads: threads_override,
                })
            }
            DeviceSpec::Preset(DeviceTarget::Hybrid) => {
                if gpu_devs.is_empty() {
                    return Err(AiError::DeviceUnavailable(
                        "device='hybrid' requested, but no GPU backend is available".to_string(),
                    ));
                }
                Ok(ResolvedPlacement {
                    effective_mode: DeviceTarget::Hybrid,
                    n_gpu_layers: gpu_layers_override.unwrap_or(24),
                    main_gpu: Some(gpu_devs[0].id as i32),
                    split_mode: split_override.unwrap_or(SplitMode::Layer),
                    devices: gpu_devs.iter().map(|d| d.id).collect(),
                    threads: threads_override,
                })
            }
            DeviceSpec::Preset(DeviceTarget::Auto) => {
                if gpu_devs.is_empty() {
                    Ok(ResolvedPlacement {
                        effective_mode: DeviceTarget::Cpu,
                        n_gpu_layers: 0,
                        main_gpu: None,
                        split_mode: SplitMode::None,
                        devices: Vec::new(),
                        threads: threads_override,
                    })
                } else {
                    Ok(ResolvedPlacement {
                        effective_mode: DeviceTarget::Gpu,
                        n_gpu_layers: gpu_layers_override.unwrap_or(999),
                        main_gpu: Some(gpu_devs[0].id as i32),
                        split_mode: split_override.unwrap_or(SplitMode::Layer),
                        devices: gpu_devs.iter().map(|d| d.id).collect(),
                        threads: threads_override,
                    })
                }
            }
            DeviceSpec::Explicit(p) => {
                if p.backend == Some(DeviceBackend::Cpu) {
                    return Ok(ResolvedPlacement {
                        effective_mode: DeviceTarget::Cpu,
                        n_gpu_layers: 0,
                        main_gpu: None,
                        split_mode: SplitMode::None,
                        devices: Vec::new(),
                        threads: p.threads.or(threads_override),
                    });
                }
                let matching: Vec<&DeviceInfo> = devs
                    .iter()
                    .filter(|d| {
                        let backend_ok = p.backend.is_none_or(|b| d.backend_kind == b);
                        let id_ok = p
                            .devices
                            .as_ref()
                            .is_none_or(|ids| ids.contains(&d.id));
                        backend_ok && id_ok
                    })
                    .collect();
                if matching.is_empty() {
                    return Err(AiError::DeviceUnavailable(format!(
                        "Requested explicit device backend={:?} devices={:?} not available",
                        p.backend, p.devices
                    )));
                }
                let layers = match (&p.gpu_layers, gpu_layers_override) {
                    (_, Some(ov)) => ov,
                    (Some(GpuLayersSpec::Count(c)), None) => *c,
                    (Some(GpuLayersSpec::All) | None, None) => 999,
                };
                Ok(ResolvedPlacement {
                    effective_mode: if layers == 0 {
                        DeviceTarget::Cpu
                    } else {
                        DeviceTarget::Gpu
                    },
                    n_gpu_layers: layers,
                    main_gpu: p.main_gpu.or_else(|| Some(matching[0].id as i32)),
                    split_mode: p.split_mode.or(split_override).unwrap_or(SplitMode::Layer),
                    devices: matching.iter().map(|d| d.id).collect(),
                    threads: p.threads.or(threads_override),
                })
            }
        }
    }

    pub fn build_model_params(&self, placement: &ResolvedPlacement) -> LlamaModelParams {
        let make_base = || {
            let mut p = LlamaModelParams::default().with_n_gpu_layers(placement.n_gpu_layers);
            if let Some(mg) = placement.main_gpu {
                p = p.with_main_gpu(mg);
            }
            let sm = match placement.split_mode {
                SplitMode::None => LlamaSplitMode::None,
                SplitMode::Layer => LlamaSplitMode::Layer,
                SplitMode::Row => LlamaSplitMode::Row,
            };
            p.with_split_mode(sm)
        };
        let params = make_base();
        if !placement.devices.is_empty() {
            params.with_devices(&placement.devices).unwrap_or_else(|_| make_base())
        } else {
            params
        }
    }
}

fn classify_backend(name: &str) -> DeviceBackend {
    let lower = name.to_ascii_lowercase();
    if lower.contains("vulkan") {
        DeviceBackend::Vulkan
    } else if lower.contains("cuda") {
        DeviceBackend::Cuda
    } else if lower.contains("rocm") || lower.contains("hip") {
        DeviceBackend::Rocm
    } else if lower.contains("metal") {
        DeviceBackend::Metal
    } else if lower.contains("rpc") {
        DeviceBackend::Rpc
    } else if lower.contains("cpu") || lower.contains("blas") {
        DeviceBackend::Cpu
    } else {
        DeviceBackend::Other
    }
}

fn map_llama_device(d: LlamaBackendDevice) -> DeviceInfo {
    let device_type = match d.device_type {
        LlamaBackendDeviceType::Cpu => DeviceType::Cpu,
        LlamaBackendDeviceType::Gpu => DeviceType::Gpu,
        LlamaBackendDeviceType::IntegratedGpu => DeviceType::Igpu,
        LlamaBackendDeviceType::Accelerator | LlamaBackendDeviceType::Unknown => DeviceType::Accel,
    };
    DeviceInfo {
        id: d.index,
        backend_kind: classify_backend(&d.backend),
        backend: d.backend,
        name: d.name,
        description: d.description,
        device_type,
        vram_total_mb: (d.memory_total / (1024 * 1024)) as u64,
        vram_free_mb: (d.memory_free / (1024 * 1024)) as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_cpu_and_explicit_errors() {
        let mgr = LlamaBackendManager::global();
        let cpu = mgr
            .resolve_placement(&DeviceSpec::Preset(DeviceTarget::Cpu), None, None, Some(4))
            .unwrap();
        assert_eq!(cpu.n_gpu_layers, 0);
        assert_eq!(cpu.threads, Some(4));

        let missing = mgr.resolve_placement(
            &DeviceSpec::Explicit(DevicePlacement {
                backend: Some(DeviceBackend::Cuda),
                devices: Some(vec![999]),
                ..Default::default()
            }),
            None,
            None,
            None,
        );
        assert!(matches!(missing, Err(AiError::DeviceUnavailable(_))));
    }
}
