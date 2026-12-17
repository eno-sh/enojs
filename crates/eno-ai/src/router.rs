use crate::AiError;
use crate::backend::{
    ActiveBackendSummary, DeviceInfo, DevicePlacement, DeviceSpec, DeviceTarget,
    LlamaBackendManager, ResolvedPlacement, SplitMode,
};
use crate::extensions::ExtensionBackends;
use crate::worker::{
    InferenceJob, LlamaSlotWorker, WorkerBackend, WorkerConfig, WorkerSnapshot,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingStrategy {
    #[default]
    PrefixCache,
    LeastLoaded,
    RoundRobin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum MultiGpuMode {
    #[default]
    DataParallel,
    TensorSplit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(untagged)]
pub enum GpusConfig {
    #[default]
    Auto,
    Cpu,
    Indices(Vec<usize>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouterConfig {
    pub models_dir: PathBuf,
    pub backends_dir: Option<PathBuf>,
    pub device: DeviceSpec,
    pub max_loaded_models: usize,
    pub slots_per_model: usize,
    pub max_queue_size: usize,
    pub strategy: RoutingStrategy,
    pub gpus: GpusConfig,
    pub multi_gpu_mode: MultiGpuMode,
    pub default_ctx_size: u32,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            models_dir: PathBuf::from("./models"),
            backends_dir: None,
            device: DeviceSpec::Preset(DeviceTarget::Auto),
            max_loaded_models: 3,
            slots_per_model: 8,
            max_queue_size: 128,
            strategy: RoutingStrategy::PrefixCache,
            gpus: GpusConfig::Auto,
            multi_gpu_mode: MultiGpuMode::DataParallel,
            default_ctx_size: 8192,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LoadModelOptions {
    pub device: Option<DeviceSpec>,
    pub gpu_layers: Option<u32>,
    pub split_mode: Option<SplitMode>,
    pub threads: Option<u32>,
    pub ctx_size: Option<u32>,
    pub slots: Option<usize>,
    pub max_queue_size: Option<usize>,
    pub batch_size: Option<usize>,
    pub mmproj: Option<PathBuf>,
    pub draft_model: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerStats {
    pub worker_id: usize,
    pub model_id: String,
    pub device: DeviceTarget,
    pub gpu_layers: u32,
    pub gpu_indices: Vec<usize>,
    pub slots_total: usize,
    pub active_slots: usize,
    pub free_slots: usize,
    pub queued_jobs: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouterStats {
    pub backends: ActiveBackendSummary,
    pub loaded_models: usize,
    pub max_loaded_models: usize,
    pub strategy: RoutingStrategy,
    pub multi_gpu_mode: MultiGpuMode,
    pub workers: Vec<WorkerStats>,
}

pub trait WorkerFactory: Send + Sync {
    fn spawn(
        &self,
        worker_id: usize,
        cfg: WorkerConfig,
        backend_mgr: Arc<LlamaBackendManager>,
    ) -> Result<Arc<dyn WorkerBackend>, AiError>;

    fn allow_virtual_models(&self) -> bool {
        false
    }
}

pub struct LlamaWorkerFactory;

impl WorkerFactory for LlamaWorkerFactory {
    fn spawn(
        &self,
        worker_id: usize,
        cfg: WorkerConfig,
        backend_mgr: Arc<LlamaBackendManager>,
    ) -> Result<Arc<dyn WorkerBackend>, AiError> {
        let w = LlamaSlotWorker::spawn(worker_id, cfg, backend_mgr)?;
        Ok(w)
    }
}

struct WorkerEntry {
    _worker_id: usize,
    model_id: String,
    placement: ResolvedPlacement,
    worker: Arc<dyn WorkerBackend>,
    last_used_seq: AtomicU64,
}

pub struct AiRouter {
    backend_mgr: Arc<LlamaBackendManager>,
    factory: Arc<dyn WorkerFactory>,
    config: RwLock<RouterConfig>,
    workers: RwLock<Vec<Arc<WorkerEntry>>>,
    next_worker_id: AtomicUsize,
    usage_clock: AtomicU64,
    rr_cursor: AtomicUsize,
    pub extensions: RwLock<ExtensionBackends>,
}

static GLOBAL_ROUTER: OnceLock<Arc<AiRouter>> = OnceLock::new();

impl AiRouter {
    pub fn global() -> Arc<Self> {
        GLOBAL_ROUTER
            .get_or_init(|| {
                Self::with_factory(LlamaBackendManager::global(), Arc::new(LlamaWorkerFactory))
            })
            .clone()
    }

    pub fn with_factory(
        backend_mgr: Arc<LlamaBackendManager>,
        factory: Arc<dyn WorkerFactory>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend_mgr,
            factory,
            config: RwLock::new(RouterConfig::default()),
            workers: RwLock::new(Vec::new()),
            next_worker_id: AtomicUsize::new(1),
            usage_clock: AtomicU64::new(1),
            rr_cursor: AtomicUsize::new(0),
            extensions: RwLock::new(ExtensionBackends::default()),
        })
    }

    pub fn configure(&self, new_cfg: RouterConfig) {
        self.backend_mgr
            .configure_backends_dir(new_cfg.backends_dir.clone());
        if let Ok(mut g) = self.config.write() {
            *g = new_cfg;
        }
    }

    pub fn config(&self) -> RouterConfig {
        self.config.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        self.backend_mgr.devices()
    }

    pub fn resolve_model_path(&self, model: &str) -> Result<PathBuf, AiError> {
        let direct = PathBuf::from(model);
        if direct.is_file() {
            return Ok(direct);
        }
        let cfg = self.config();
        let in_dir = cfg.models_dir.join(model);
        if in_dir.is_file() {
            return Ok(in_dir);
        }
        let with_ext = cfg.models_dir.join(format!("{model}.gguf"));
        if with_ext.is_file() {
            return Ok(with_ext);
        }
        if self.factory.allow_virtual_models() {
            return Ok(with_ext);
        }
        Err(AiError::ModelNotFound(format!(
            "Model '{model}' not found (checked direct path, '{}', and '{}')",
            in_dir.display(),
            with_ext.display()
        )))
    }

    pub fn load(&self, model: &str, opts: LoadModelOptions) -> Result<Vec<usize>, AiError> {
        let cfg = self.config();
        let model_path = self.resolve_model_path(model)?;
        let effective_spec = opts.device.clone().unwrap_or_else(|| {
            match (&cfg.device, &cfg.gpus) {
                (DeviceSpec::Preset(DeviceTarget::Auto), GpusConfig::Cpu) => {
                    DeviceSpec::Preset(DeviceTarget::Cpu)
                }
                (DeviceSpec::Preset(DeviceTarget::Auto), GpusConfig::Indices(idxs))
                    if !idxs.is_empty() =>
                {
                    DeviceSpec::Explicit(DevicePlacement {
                        devices: Some(idxs.clone()),
                        ..Default::default()
                    })
                }
                (spec, _) => spec.clone(),
            }
        });

        let placements = self.expand_placements(&effective_spec, &opts, cfg.multi_gpu_mode)?;
        self.ensure_capacity_for_model(model, cfg.max_loaded_models.max(1));

        let mut spawned_ids = Vec::with_capacity(placements.len());
        let mut new_entries = Vec::with_capacity(placements.len());
        for placement in placements {
            let wid = self.next_worker_id.fetch_add(1, Ordering::Relaxed);
            let wcfg = WorkerConfig {
                model_id: model.to_string(),
                model_path: model_path.clone(),
                mmproj_path: opts.mmproj.clone(),
                draft_model_path: opts.draft_model.clone(),
                ctx_size: opts.ctx_size.unwrap_or(cfg.default_ctx_size),
                slots: opts.slots.unwrap_or(cfg.slots_per_model).max(1),
                max_queue_size: opts.max_queue_size.unwrap_or(cfg.max_queue_size).max(1),
                batch_size: opts.batch_size.unwrap_or(512),
                placement: placement.clone(),
            };
            let worker = self.factory.spawn(wid, wcfg, self.backend_mgr.clone())?;
            let seq = self.usage_clock.fetch_add(1, Ordering::Relaxed);
            spawned_ids.push(wid);
            new_entries.push(Arc::new(WorkerEntry {
                _worker_id: wid,
                model_id: model.to_string(),
                placement,
                worker,
                last_used_seq: AtomicU64::new(seq),
            }));
        }

        if let Ok(mut guard) = self.workers.write() {
            guard.extend(new_entries);
        }
        Ok(spawned_ids)
    }

    pub fn unload(&self, model: &str) -> bool {
        let removed: Vec<Arc<WorkerEntry>> = if let Ok(mut guard) = self.workers.write() {
            let mut keep = Vec::with_capacity(guard.len());
            let mut drop_list = Vec::new();
            for entry in guard.drain(..) {
                if entry.model_id == model {
                    drop_list.push(entry);
                } else {
                    keep.push(entry);
                }
            }
            *guard = keep;
            drop_list
        } else {
            return false;
        };
        let had = !removed.is_empty();
        for e in removed {
            e.worker.shutdown();
        }
        had
    }

    pub fn submit_job(
        &self,
        model: &str,
        requested_device: Option<&DeviceSpec>,
        job: InferenceJob,
    ) -> Result<Arc<dyn WorkerBackend>, AiError> {
        let worker = self.select_or_load_worker(model, requested_device, job.prefix_hash)?;
        worker.submit(job)?;
        Ok(worker)
    }

    pub fn select_or_load_worker(
        &self,
        model: &str,
        requested_device: Option<&DeviceSpec>,
        prefix_hash: u64,
    ) -> Result<Arc<dyn WorkerBackend>, AiError> {
        if let Some(w) = self.pick_loaded_worker(model, requested_device, prefix_hash) {
            return Ok(w);
        }

        let opts = LoadModelOptions {
            device: requested_device.cloned(),
            ..Default::default()
        };
        self.load(model, opts)?;
        self.pick_loaded_worker(model, requested_device, prefix_hash)
            .ok_or_else(|| {
                AiError::Engine(format!(
                    "Loaded model '{model}' but no worker matched requested placement"
                ))
            })
    }

    pub fn stats(&self) -> RouterStats {
        let cfg = self.config();
        let entries = self.workers.read().map(|g| g.clone()).unwrap_or_default();
        let mut distinct_models = HashSet::new();
        let mut worker_stats = Vec::with_capacity(entries.len());
        for e in &entries {
            distinct_models.insert(e.model_id.as_str());
            let snap: WorkerSnapshot = e.worker.snapshot();
            worker_stats.push(WorkerStats {
                worker_id: snap.worker_id,
                model_id: snap.model_id,
                device: snap.device_mode,
                gpu_layers: snap.gpu_layers,
                gpu_indices: e.placement.devices.clone(),
                slots_total: snap.total_slots,
                active_slots: snap.active_slots,
                free_slots: snap.total_slots.saturating_sub(snap.active_slots),
                queued_jobs: snap.queued_jobs,
            });
        }
        RouterStats {
            backends: self.backend_mgr.summary(),
            loaded_models: distinct_models.len(),
            max_loaded_models: cfg.max_loaded_models,
            strategy: cfg.strategy,
            multi_gpu_mode: cfg.multi_gpu_mode,
            workers: worker_stats,
        }
    }

    fn expand_placements(
        &self,
        spec: &DeviceSpec,
        opts: &LoadModelOptions,
        mode: MultiGpuMode,
    ) -> Result<Vec<ResolvedPlacement>, AiError> {
        let base = self.backend_mgr.resolve_placement(
            spec,
            opts.gpu_layers,
            opts.split_mode,
            opts.threads,
        )?;
        if mode == MultiGpuMode::DataParallel
            && matches!(
                spec,
                DeviceSpec::Preset(DeviceTarget::Auto | DeviceTarget::Gpu)
            )
            && base.devices.len() > 1
        {
            return Ok(base
                .devices
                .iter()
                .map(|&gpu_idx| {
                    let mut p = base.clone();
                    p.devices = vec![gpu_idx];
                    p.main_gpu = Some(gpu_idx as i32);
                    p
                })
                .collect());
        }
        Ok(vec![base])
    }

    fn ensure_capacity_for_model(&self, incoming_model: &str, max_loaded: usize) {
        let to_evict: Vec<Arc<WorkerEntry>> = {
            let Ok(mut guard) = self.workers.write() else {
                return;
            };
            if guard.iter().any(|e| e.model_id == incoming_model) {
                return;
            }
            let mut model_lru: HashMap<String, u64> = HashMap::new();
            for e in guard.iter() {
                let seq = e.last_used_seq.load(Ordering::Relaxed);
                model_lru
                    .entry(e.model_id.clone())
                    .and_modify(|m| *m = (*m).max(seq))
                    .or_insert(seq);
            }
            if model_lru.len() < max_loaded {
                return;
            }
            let evict_count = model_lru.len() + 1 - max_loaded;
            let mut ordered: Vec<(String, u64)> = model_lru.into_iter().collect();
            ordered.sort_by_key(|(_, seq)| *seq);
            let victim_models: HashSet<String> = ordered
                .into_iter()
                .take(evict_count)
                .map(|(m, _)| m)
                .collect();

            let mut keep = Vec::with_capacity(guard.len());
            let mut evicted = Vec::new();
            for e in guard.drain(..) {
                if victim_models.contains(&e.model_id) {
                    evicted.push(e);
                } else {
                    keep.push(e);
                }
            }
            *guard = keep;
            evicted
        };

        for e in to_evict {
            e.worker.shutdown();
        }
    }

    fn pick_loaded_worker(
        &self,
        model: &str,
        requested_device: Option<&DeviceSpec>,
        prefix_hash: u64,
    ) -> Option<Arc<dyn WorkerBackend>> {
        let cfg = self.config();
        let candidates: Vec<Arc<WorkerEntry>> = self
            .workers
            .read()
            .ok()?
            .iter()
            .filter(|e| e.model_id == model && placement_matches(&e.placement, requested_device))
            .cloned()
            .collect();

        if candidates.is_empty() {
            return None;
        }

        let load_of = |e: &WorkerEntry| {
            let s = e.worker.snapshot();
            s.active_slots + s.queued_jobs
        };

        let chosen = match cfg.strategy {
            RoutingStrategy::RoundRobin => {
                let idx = self.rr_cursor.fetch_add(1, Ordering::Relaxed) % candidates.len();
                candidates[idx].clone()
            }
            RoutingStrategy::LeastLoaded => candidates.iter().min_by_key(|e| load_of(e))?.clone(),
            RoutingStrategy::PrefixCache => {
                let prefix_hit = if prefix_hash != 0 {
                    candidates
                        .iter()
                        .filter(|e| {
                            let s = e.worker.snapshot();
                            e.worker.has_prefix(prefix_hash) && s.active_slots < s.total_slots
                        })
                        .min_by_key(|e| load_of(e))
                        .cloned()
                } else {
                    None
                };
                prefix_hit.unwrap_or_else(|| {
                    candidates.iter().min_by_key(|e| load_of(e)).cloned().unwrap()
                })
            }
        };

        chosen.last_used_seq.store(
            self.usage_clock.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        Some(chosen.worker.clone())
    }
}

fn placement_matches(p: &ResolvedPlacement, requested: Option<&DeviceSpec>) -> bool {
    let Some(spec) = requested else {
        return true;
    };
    match spec {
        DeviceSpec::Preset(DeviceTarget::Auto) => true,
        DeviceSpec::Preset(DeviceTarget::Cpu) => p.effective_mode == DeviceTarget::Cpu,
        DeviceSpec::Preset(DeviceTarget::Gpu) => {
            matches!(p.effective_mode, DeviceTarget::Gpu | DeviceTarget::Hybrid)
        }
        DeviceSpec::Preset(DeviceTarget::Hybrid) => {
            matches!(p.effective_mode, DeviceTarget::Hybrid | DeviceTarget::Gpu)
        }
        DeviceSpec::Explicit(d) => {
            if let Some(ref devs) = d.devices {
                if !devs.iter().all(|id| p.devices.contains(id)) {
                    return false;
                }
            }
            if let Some(crate::backend::DeviceBackend::Cpu) = d.backend {
                return p.effective_mode == DeviceTarget::Cpu;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{GenerationJob, JobPayload, StreamEvent, UsageStats};
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::mpsc;

    struct MockWorker {
        id: usize,
        model_id: String,
        device_mode: DeviceTarget,
        slots_total: usize,
        max_queue: usize,
        active: AtomicUsize,
        queued: AtomicUsize,
        prefixes: RwLock<Vec<u64>>,
        shutdown_called: AtomicBool,
    }

    impl MockWorker {
        fn new(id: usize, cfg: &WorkerConfig) -> Self {
            Self {
                id,
                model_id: cfg.model_id.clone(),
                device_mode: cfg.placement.effective_mode.clone(),
                slots_total: cfg.slots,
                max_queue: cfg.max_queue_size,
                active: AtomicUsize::new(0),
                queued: AtomicUsize::new(0),
                prefixes: RwLock::new(Vec::new()),
                shutdown_called: AtomicBool::new(false),
            }
        }
    }

    impl WorkerBackend for MockWorker {
        fn submit(&self, job: InferenceJob) -> Result<(), AiError> {
            if job.cancel.load(Ordering::Acquire) || job.tx.is_closed() {
                return Err(AiError::Cancelled("cancelled before submit".to_string()));
            }
            let cur_q = self.queued.load(Ordering::Acquire);
            if cur_q >= self.max_queue {
                return Err(AiError::QueueFull(format!(
                    "Queue limit ({}) reached",
                    self.max_queue
                )));
            }
            self.queued.fetch_add(1, Ordering::AcqRel);
            if job.prefix_hash != 0 {
                if let Ok(mut p) = self.prefixes.write() {
                    if !p.contains(&job.prefix_hash) {
                        p.push(job.prefix_hash);
                    }
                }
            }
            let _ = job.tx.send(StreamEvent::Completed {
                response: Some(format!("mock-worker-{}", self.id)),
                reasoning: None,
                tool_calls: Vec::new(),
                usage: UsageStats::default(),
            });
            Ok(())
        }

        fn snapshot(&self) -> WorkerSnapshot {
            WorkerSnapshot {
                worker_id: self.id,
                model_id: self.model_id.clone(),
                device_mode: self.device_mode.clone(),
                gpu_layers: 0,
                total_slots: self.slots_total,
                active_slots: self.active.load(Ordering::Acquire),
                queued_jobs: self.queued.load(Ordering::Acquire),
            }
        }

        fn has_prefix(&self, prefix_hash: u64) -> bool {
            self.prefixes
                .read()
                .map(|g| g.contains(&prefix_hash))
                .unwrap_or(false)
        }

        fn shutdown(&self) {
            self.shutdown_called.store(true, Ordering::Release);
        }
    }

    struct MockWorkerFactory {
        created: Mutex<Vec<Arc<MockWorker>>>,
    }

    impl MockWorkerFactory {
        fn new() -> Self {
            Self {
                created: Mutex::new(Vec::new()),
            }
        }
    }

    impl WorkerFactory for MockWorkerFactory {
        fn allow_virtual_models(&self) -> bool {
            true
        }

        fn spawn(
            &self,
            worker_id: usize,
            cfg: WorkerConfig,
            _backend_mgr: Arc<LlamaBackendManager>,
        ) -> Result<Arc<dyn WorkerBackend>, AiError> {
            let w = Arc::new(MockWorker::new(worker_id, &cfg));
            self.created.lock().unwrap().push(w.clone());
            Ok(w)
        }
    }

    fn dummy_job(prefix_hash: u64) -> (InferenceJob, mpsc::UnboundedReceiver<StreamEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let job = InferenceJob {
            payload: JobPayload::Generate(GenerationJob::default()),
            prefix_hash,
            tx,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        (job, rx)
    }

    #[test]
    fn cpu_pinning_and_explicit_gpu_unavailable_error() {
        let mgr = LlamaBackendManager::global();
        let factory = Arc::new(MockWorkerFactory::new());
        let router = AiRouter::with_factory(mgr, factory);

        // CPU request succeeds
        let (job, mut rx) = dummy_job(11);
        router
            .submit_job("embed-cpu", Some(&DeviceSpec::Preset(DeviceTarget::Cpu)), job)
            .expect("CPU worker should load and run");
        assert!(matches!(rx.try_recv(), Ok(StreamEvent::Completed { .. })));

        // Explicit GPU request fails with DeviceUnavailableError on CPU-only host
        let (gpu_job, _) = dummy_job(22);
        let err = router
            .submit_job(
                "llm-gpu",
                Some(&DeviceSpec::Preset(DeviceTarget::Gpu)),
                gpu_job,
            )
            .err()
            .expect("GPU request must fail when no GPU exists");
        assert!(matches!(err, AiError::DeviceUnavailable(_)));
    }

    #[test]
    fn routing_strategies_prefix_cache_least_loaded_round_robin() {
        let mgr = LlamaBackendManager::global();
        let factory = Arc::new(MockWorkerFactory::new());
        let router = AiRouter::with_factory(mgr, factory.clone());
        router.configure(RouterConfig {
            strategy: RoutingStrategy::PrefixCache,
            max_loaded_models: 4,
            ..Default::default()
        });

        router.load("qwen", LoadModelOptions::default()).unwrap();
        router.load("qwen", LoadModelOptions::default()).unwrap();
        let created = factory.created.lock().unwrap().clone();
        assert_eq!(created.len(), 2);

        // Give worker 1 a cached prefix 999 and make worker 0 less loaded
        created[1].prefixes.write().unwrap().push(999);
        created[1].active.store(1, Ordering::Release);
        created[0].active.store(0, Ordering::Release);

        // PrefixCache prefers worker 1 for prefix 999
        let (j_hit, _rx1) = dummy_job(999);
        let picked = router.submit_job("qwen", None, j_hit).unwrap();
        assert_eq!(picked.snapshot().worker_id, created[1].id);

        // LeastLoaded prefers worker 0 when strategy changes
        router.configure(RouterConfig {
            strategy: RoutingStrategy::LeastLoaded,
            max_loaded_models: 4,
            ..Default::default()
        });
        created[1].active.store(5, Ordering::Release);
        created[0].active.store(1, Ordering::Release);
        let (j_ll, _rx2) = dummy_job(123);
        let picked_ll = router.submit_job("qwen", None, j_ll).unwrap();
        assert_eq!(picked_ll.snapshot().worker_id, created[0].id);

        // RoundRobin alternates
        router.configure(RouterConfig {
            strategy: RoutingStrategy::RoundRobin,
            max_loaded_models: 4,
            ..Default::default()
        });
        let (j_r1, _rx3) = dummy_job(1);
        let (j_r2, _rx4) = dummy_job(2);
        let p1 = router.submit_job("qwen", None, j_r1).unwrap().snapshot().worker_id;
        let p2 = router.submit_job("qwen", None, j_r2).unwrap().snapshot().worker_id;
        assert_ne!(p1, p2);
    }

    #[test]
    fn lru_eviction_and_queue_backpressure_and_cancellation() {
        let mgr = LlamaBackendManager::global();
        let factory = Arc::new(MockWorkerFactory::new());
        let router = AiRouter::with_factory(mgr, factory);
        router.configure(RouterConfig {
            max_loaded_models: 2,
            max_queue_size: 1,
            ..Default::default()
        });

        router.load("m1", LoadModelOptions::default()).unwrap();
        router.load("m2", LoadModelOptions::default()).unwrap();
        // Touch m1 so m2 becomes LRU
        let (j_m1, _rx1) = dummy_job(1);
        router.submit_job("m1", None, j_m1).unwrap();

        // Loading m3 must evict m2
        router.load("m3", LoadModelOptions::default()).unwrap();
        let stats = router.stats();
        let model_names: Vec<&str> = stats.workers.iter().map(|w| w.model_id.as_str()).collect();
        assert!(model_names.contains(&"m1"));
        assert!(model_names.contains(&"m3"));
        assert!(!model_names.contains(&"m2"));

        // QueueFullError on m1 (already has queued_jobs = 1 == max_queue_size)
        let (j_overflow, _rx2) = dummy_job(2);
        let err = router.submit_job("m1", None, j_overflow).err().unwrap();
        assert!(matches!(err, AiError::QueueFull(_)));

        // Cancelled job is rejected immediately
        let (j_cancel, _rx3) = dummy_job(3);
        j_cancel.cancel.store(true, Ordering::Release);
        let cancel_err = router.submit_job("m3", None, j_cancel).err().unwrap();
        assert!(matches!(cancel_err, AiError::Cancelled(_)));
    }
}
