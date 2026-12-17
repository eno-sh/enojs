use crate::AiError;
use crate::backend::{DeviceTarget, LlamaBackendManager, ResolvedPlacement};
use crate::extensions::{
    ChatMessage, DecisionAnswer, DecisionQuestion, EmbeddingPooling, LoraSpec, MessageContent,
    ReasoningEffort, ResponseFormat, ToolCall, ToolDef, extract_tool_calls, json_schema_to_gbnf,
    score_decision_from_logits, split_reasoning_and_response,
};
use llama_cpp_2::context::params::{LlamaContextParams, LlamaPoolingType};
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::{LlamaChatMessage, LlamaLoraAdapter, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UsageStats {
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub total_tokens: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Token {
        response: String,
        done: bool,
    },
    Completed {
        response: Option<String>,
        reasoning: Option<String>,
        tool_calls: Vec<ToolCall>,
        usage: UsageStats,
    },
    Embeddings {
        shape: [usize; 2],
        data: Vec<Vec<f32>>,
        usage: UsageStats,
    },
    Rerank {
        results: Vec<RerankItem>,
        usage: UsageStats,
    },
    Decision {
        answers: BTreeMap<String, DecisionAnswer>,
        usage: UsageStats,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RerankItem {
    pub id: usize,
    pub score: f32,
}

#[derive(Debug, Clone)]
pub struct GenerationJob {
    pub prompt: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub max_tokens: usize,
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub repetition_penalty: f32,
    pub seed: u32,
    pub reasoning_effort: ReasoningEffort,
    pub tools: Vec<ToolDef>,
    pub response_format: Option<ResponseFormat>,
    pub lora: Option<LoraSpec>,
    pub stream: bool,
}

impl Default for GenerationJob {
    fn default() -> Self {
        Self {
            prompt: None,
            messages: Vec::new(),
            max_tokens: 512,
            temperature: 0.7,
            top_p: 0.9,
            top_k: 40,
            repetition_penalty: 1.1,
            seed: 42,
            reasoning_effort: ReasoningEffort::Medium,
            tools: Vec::new(),
            response_format: None,
            lora: None,
            stream: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmbeddingJob {
    pub texts: Vec<String>,
    pub pooling: EmbeddingPooling,
    pub dimensions: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct RerankJob {
    pub query: String,
    pub contexts: Vec<String>,
    pub top_k: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct DecisionJob {
    pub state_text: String,
    pub questions: BTreeMap<String, DecisionQuestion>,
    pub temperature: f32,
}

#[derive(Debug, Clone)]
pub enum JobPayload {
    Generate(GenerationJob),
    Embed(EmbeddingJob),
    Rerank(RerankJob),
    Decision(DecisionJob),
}

pub struct InferenceJob {
    pub payload: JobPayload,
    pub prefix_hash: u64,
    pub tx: mpsc::UnboundedSender<StreamEvent>,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub model_id: String,
    pub model_path: PathBuf,
    pub mmproj_path: Option<PathBuf>,
    pub draft_model_path: Option<PathBuf>,
    pub ctx_size: u32,
    pub slots: usize,
    pub batch_size: usize,
    pub max_queue_size: usize,
    pub placement: ResolvedPlacement,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerSnapshot {
    pub worker_id: usize,
    pub model_id: String,
    pub device_mode: DeviceTarget,
    pub gpu_layers: u32,
    pub total_slots: usize,
    pub active_slots: usize,
    pub queued_jobs: usize,
}

pub trait WorkerBackend: Send + Sync {
    fn submit(&self, job: InferenceJob) -> Result<(), AiError>;
    fn snapshot(&self) -> WorkerSnapshot;
    fn has_prefix(&self, prefix_hash: u64) -> bool;
    fn shutdown(&self);
}

pub fn hash_prompt_prefix(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let sample = &text[..text.len().min(512)];
    sample.hash(&mut h);
    h.finish()
}

pub struct LlamaSlotWorker {
    worker_id: usize,
    cfg: WorkerConfig,
    job_tx: mpsc::Sender<InferenceJob>,
    active_slots: Arc<AtomicUsize>,
    queued_jobs: Arc<AtomicUsize>,
    cached_prefixes: Arc<std::sync::RwLock<Vec<u64>>>,
    shutdown_flag: Arc<AtomicBool>,
}

impl LlamaSlotWorker {
    pub fn spawn(
        worker_id: usize,
        cfg: WorkerConfig,
        backend_mgr: Arc<LlamaBackendManager>,
    ) -> Result<Arc<Self>, AiError> {
        let model_params = backend_mgr.build_model_params(&cfg.placement);
        let model = LlamaModel::load_from_file(backend_mgr.backend(), &cfg.model_path, &model_params)
            .map_err(|e| {
                AiError::Engine(format!(
                    "Failed loading GGUF model '{}': {e}",
                    cfg.model_path.display()
                ))
            })?;

        let (job_tx, job_rx) = mpsc::channel::<InferenceJob>(cfg.max_queue_size.max(1));
        let active_slots = Arc::new(AtomicUsize::new(0));
        let queued_jobs = Arc::new(AtomicUsize::new(0));
        let cached_prefixes = Arc::new(std::sync::RwLock::new(vec![0u64; cfg.slots.max(1)]));
        let shutdown_flag = Arc::new(AtomicBool::new(false));

        let worker = Arc::new(Self {
            worker_id,
            cfg: cfg.clone(),
            job_tx,
            active_slots: active_slots.clone(),
            queued_jobs: queued_jobs.clone(),
            cached_prefixes: cached_prefixes.clone(),
            shutdown_flag: shutdown_flag.clone(),
        });

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        std::thread::Builder::new()
            .name(format!("eno-ai-worker-{worker_id}"))
            .spawn(move || {
                run_worker_loop(
                    cfg,
                    model,
                    backend_mgr,
                    job_rx,
                    active_slots,
                    queued_jobs,
                    cached_prefixes,
                    shutdown_flag,
                    ready_tx,
                );
            })
            .map_err(|e| AiError::Engine(format!("Failed spawning worker thread: {e}")))?;

        ready_rx
            .recv()
            .map_err(|_| AiError::Engine("Worker thread exited during initialization".to_string()))?
            .map_err(AiError::Engine)?;

        Ok(worker)
    }
}

impl WorkerBackend for LlamaSlotWorker {
    fn submit(&self, job: InferenceJob) -> Result<(), AiError> {
        self.queued_jobs.fetch_add(1, Ordering::AcqRel);
        match self.job_tx.try_send(job) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.queued_jobs.fetch_sub(1, Ordering::AcqRel);
                Err(AiError::QueueFull(format!(
                    "Worker {} for '{}' queue is full (limit={})",
                    self.worker_id, self.cfg.model_id, self.cfg.max_queue_size
                )))
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.queued_jobs.fetch_sub(1, Ordering::AcqRel);
                Err(AiError::Engine(format!(
                    "Worker {} for '{}' is shut down",
                    self.worker_id, self.cfg.model_id
                )))
            }
        }
    }

    fn snapshot(&self) -> WorkerSnapshot {
        WorkerSnapshot {
            worker_id: self.worker_id,
            model_id: self.cfg.model_id.clone(),
            device_mode: self.cfg.placement.effective_mode.clone(),
            gpu_layers: self.cfg.placement.n_gpu_layers,
            total_slots: self.cfg.slots,
            active_slots: self.active_slots.load(Ordering::Acquire),
            queued_jobs: self.queued_jobs.load(Ordering::Acquire),
        }
    }

    fn has_prefix(&self, prefix_hash: u64) -> bool {
        if prefix_hash == 0 {
            return false;
        }
        self.cached_prefixes
            .read()
            .map(|g| g.contains(&prefix_hash))
            .unwrap_or(false)
    }

    fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
    }
}

enum SlotPhase {
    Prefill { cursor: usize },
    Decode { n_decoded: usize, _last_batch_idx: i32 },
}

struct ActiveSlot {
    seq_id: i32,
    job: InferenceJob,
    gen_req: GenerationJob,
    prompt_tokens: Vec<LlamaToken>,
    _cached_prefix_len: usize,
    phase: SlotPhase,
    sampler: LlamaSampler,
    pending_utf8: Vec<u8>,
    full_output: String,
    n_past: i32,
}

fn create_worker_context<'a>(
    model: &'a LlamaModel,
    backend_mgr: &LlamaBackendManager,
    cfg: &WorkerConfig,
    n_slots: usize,
) -> Result<llama_cpp_2::context::LlamaContext<'a>, String> {
    let mut ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(cfg.ctx_size.max(512)))
        .with_n_seq_max(n_slots as u32)
        .with_n_batch(cfg.batch_size.max(64) as u32);
    if let Some(t) = cfg.placement.threads {
        ctx_params = ctx_params.with_n_threads(t as i32).with_n_threads_batch(t as i32);
    }
    model
        .new_context(backend_mgr.backend(), ctx_params)
        .map_err(|e| format!("Failed creating LlamaContext: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn run_worker_loop(
    cfg: WorkerConfig,
    mut model: LlamaModel,
    backend_mgr: Arc<LlamaBackendManager>,
    mut job_rx: mpsc::Receiver<InferenceJob>,
    active_slots_metric: Arc<AtomicUsize>,
    queued_jobs_metric: Arc<AtomicUsize>,
    cached_prefixes_metric: Arc<std::sync::RwLock<Vec<u64>>>,
    shutdown_flag: Arc<AtomicBool>,
    ready_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
) {
    let n_slots = cfg.slots.max(1);
    let mut ctx = match create_worker_context(&model, &backend_mgr, &cfg, n_slots) {
        Ok(c) => c,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };
    let _ = ready_tx.send(Ok(()));

    let mut lora_cache: HashMap<String, LlamaLoraAdapter> = HashMap::new();
    let mut active_lora: Option<String> = None;
    let mut active: Vec<Option<ActiveSlot>> = (0..n_slots).map(|_| None).collect();
    let mut slot_token_history: Vec<Vec<LlamaToken>> = vec![Vec::new(); n_slots];
    let mut slot_prefix_hashes: Vec<u64> = vec![0; n_slots];
    let mut waiting: VecDeque<InferenceJob> = VecDeque::new();
    let mut batch = LlamaBatch::new(cfg.batch_size.max(512), n_slots as i32);

    loop {
        if shutdown_flag.load(Ordering::Acquire) {
            break;
        }

        // Drain pending jobs into local waiting queue.
        let has_active = active.iter().any(Option::is_some);
        if !has_active && waiting.is_empty() {
            match job_rx.blocking_recv() {
                Some(j) => {
                    queued_jobs_metric.fetch_sub(1, Ordering::AcqRel);
                    waiting.push_back(j);
                }
                None => break,
            }
        }
        while let Ok(j) = job_rx.try_recv() {
            queued_jobs_metric.fetch_sub(1, Ordering::AcqRel);
            waiting.push_back(j);
        }

        // Handle non-autoregressive synchronous jobs immediately when queue head is Embed/Rerank/Decision.
        while let Some(front) = waiting.front() {
            if matches!(
                front.payload,
                JobPayload::Embed(_) | JobPayload::Rerank(_) | JobPayload::Decision(_)
            ) {
                let job = waiting.pop_front().unwrap();
                match job.payload {
                    JobPayload::Embed(req) => {
                        let ev = run_embedding_job(&model, &backend_mgr, &cfg, req);
                        let _ = job.tx.send(ev);
                    }
                    JobPayload::Rerank(req) => {
                        let ev = run_rerank_job(&model, &backend_mgr, &cfg, req);
                        let _ = job.tx.send(ev);
                    }
                    JobPayload::Decision(req) => {
                        let ev = run_decision_job(&model, &mut ctx, req);
                        let _ = job.tx.send(ev);
                    }
                    JobPayload::Generate(_) => unreachable!(),
                }
            } else {
                break;
            }
        }

        // Admit generation jobs into free slots (preferring matching cached prefix).
        while let Some(front) = waiting.front() {
            if !matches!(front.payload, JobPayload::Generate(_)) {
                break;
            }
            let free_idx = find_best_free_slot(&active, &slot_prefix_hashes, front.prefix_hash);
            let Some(slot_idx) = free_idx else {
                break;
            };
            let job = waiting.pop_front().unwrap();
            let JobPayload::Generate(gen_req) = job.payload.clone() else {
                unreachable!();
            };

            let prompt_text = match format_prompt(&model, &gen_req) {
                Ok(p) => p,
                Err(e) => {
                    let _ = job.tx.send(StreamEvent::Error {
                        message: e.to_string(),
                    });
                    continue;
                }
            };
            let tokens = model.vocab().tokenize(prompt_text.as_bytes(), true, true);
            if tokens.is_empty() {
                let _ = job.tx.send(StreamEvent::Error {
                    message: "Prompt tokenized to empty token sequence".to_string(),
                });
                continue;
            }

            // Apply LoRA adapter if requested (or remove any previously active LoRA).
            if let Some(prev_path) = active_lora.take() {
                if let Some(prev_adapter) = lora_cache.get_mut(&prev_path) {
                    let _ = ctx.lora_adapter_remove(prev_adapter);
                }
            }
            if let Some(ref lora) = gen_req.lora {
                if !lora_cache.contains_key(&lora.path) {
                    if active.iter().any(|s| s.is_some()) {
                        waiting.push_front(job);
                        break;
                    }
                    drop(ctx);
                    if let Ok(adapter) = model.lora_adapter_init(&lora.path) {
                        lora_cache.insert(lora.path.clone(), adapter);
                    }
                    ctx = match create_worker_context(&model, &backend_mgr, &cfg, n_slots) {
                        Ok(c) => c,
                        Err(e) => {
                            let _ = job.tx.send(StreamEvent::Error { message: e });
                            return;
                        }
                    };
                    for hist in &mut slot_token_history {
                        hist.clear();
                    }
                    slot_prefix_hashes.fill(0);
                }
                if let Some(adapter) = lora_cache.get_mut(&lora.path) {
                    if ctx.lora_adapter_set(adapter, lora.scale).is_ok() {
                        active_lora = Some(lora.path.clone());
                    }
                }
            }

            // Prefix KV-cache reuse: find longest common prefix with previous tokens in this slot.
            let prev_tokens = &slot_token_history[slot_idx];
            let lcp = longest_common_prefix(prev_tokens, &tokens).min(tokens.len().saturating_sub(1));
            if lcp == 0 {
                let _ = ctx.kv_cache_seq_rm(slot_idx as i32, None, None);
            } else {
                let _ = ctx.kv_cache_seq_rm(slot_idx as i32, Some(lcp as u32), None);
            }

            let sampler = match build_sampler(&model, &gen_req) {
                Ok(s) => s,
                Err(e) => {
                    let _ = job.tx.send(StreamEvent::Error {
                        message: e.to_string(),
                    });
                    continue;
                }
            };

            slot_prefix_hashes[slot_idx] = job.prefix_hash;
            if let Ok(mut g) = cached_prefixes_metric.write() {
                g[slot_idx] = job.prefix_hash;
            }

            active[slot_idx] = Some(ActiveSlot {
                seq_id: slot_idx as i32,
                job,
                gen_req,
                prompt_tokens: tokens,
                _cached_prefix_len: lcp,
                phase: SlotPhase::Prefill { cursor: lcp },
                sampler,
                pending_utf8: Vec::new(),
                full_output: String::new(),
                n_past: lcp as i32,
            });
        }

        // Cancel disconnected slots immediately.
        for (idx, slot_opt) in active.iter_mut().enumerate() {
            if let Some(slot) = slot_opt {
                if slot.job.tx.is_closed() || slot.job.cancel.load(Ordering::Acquire) {
                    let _ = ctx.kv_cache_seq_rm(slot.seq_id, None, None);
                    slot_token_history[idx].clear();
                    *slot_opt = None;
                }
            }
        }

        let current_active = active.iter().filter(|s| s.is_some()).count();
        active_slots_metric.store(current_active, Ordering::Release);
        if current_active == 0 {
            continue;
        }

        // Continuous batching step: pack prefill chunks + decode tokens into one LlamaBatch.
        batch.clear();
        let mut batch_slots: Vec<(usize, bool)> = Vec::new();
        let max_batch_tokens = cfg.batch_size.max(64);
        let mut decode_batch_indices: Vec<Option<i32>> = vec![None; n_slots];

        for (slot_idx, slot_opt) in active.iter_mut().enumerate() {
            let Some(slot) = slot_opt else { continue };
            if (batch.n_tokens() as usize) >= max_batch_tokens {
                break;
            }
            match slot.phase {
                SlotPhase::Prefill { ref mut cursor } => {
                    let remaining = slot.prompt_tokens.len().saturating_sub(*cursor);
                    let room = max_batch_tokens.saturating_sub(batch.n_tokens() as usize);
                    let take = remaining.min(room).max(1);
                    let end = (*cursor + take).min(slot.prompt_tokens.len());
                    for i in *cursor..end {
                        let is_last_prompt_tok = i + 1 == slot.prompt_tokens.len();
                        let b_idx = batch.n_tokens();
                        let _ = batch.add(
                            slot.prompt_tokens[i],
                            i as i32,
                            &[slot.seq_id],
                            is_last_prompt_tok,
                        );
                        if is_last_prompt_tok {
                            decode_batch_indices[slot_idx] = Some(b_idx);
                        }
                    }
                    *cursor = end;
                    slot.n_past = end as i32;
                    batch_slots.push((slot_idx, end == slot.prompt_tokens.len()));
                    if end == slot.prompt_tokens.len() {
                        slot.phase = SlotPhase::Decode {
                            n_decoded: 0,
                            _last_batch_idx: decode_batch_indices[slot_idx].unwrap_or(0),
                        };
                    }
                }
                SlotPhase::Decode { n_decoded, .. } => {
                    let b_idx = batch.n_tokens();
                    // Last sampled token is stored at end of slot_token_history[slot_idx]
                    let tok = *slot_token_history[slot_idx]
                        .last()
                        .unwrap_or(&slot.prompt_tokens[slot.prompt_tokens.len() - 1]);
                    let _ = batch.add(tok, slot.n_past, &[slot.seq_id], true);
                    slot.n_past += 1;
                    decode_batch_indices[slot_idx] = Some(b_idx);
                    slot.phase = SlotPhase::Decode {
                        n_decoded,
                        _last_batch_idx: b_idx,
                    };
                    batch_slots.push((slot_idx, true));
                }
            }
        }

        if batch.n_tokens() == 0 {
            continue;
        }
        if let Err(e) = ctx.decode(&mut batch) {
            for (slot_idx, _) in batch_slots {
                if let Some(slot) = active[slot_idx].take() {
                    let _ = slot.job.tx.send(StreamEvent::Error {
                        message: format!("llama decode failed: {e}"),
                    });
                }
            }
            continue;
        }

        // Sample next tokens for slots that completed prompt prefill or decode step.
        for (slot_idx, ready_to_sample) in batch_slots {
            if !ready_to_sample {
                continue;
            }
            let Some(mut slot) = active[slot_idx].take() else {
                continue;
            };
            let b_idx = decode_batch_indices[slot_idx].unwrap_or(0);
            let next_tok = slot.sampler.sample(&ctx, b_idx);
            slot.sampler.accept(next_tok);

            let mut finish_reason_done = false;
            let vocab = model.vocab();
            if vocab.is_eog(next_tok) {
                finish_reason_done = true;
            } else {
                let piece = vocab.token_to_piece(next_tok, false, None);
                slot.pending_utf8.extend_from_slice(&piece);
                let chunk = drain_valid_utf8(&mut slot.pending_utf8);
                if !chunk.is_empty() {
                    slot.full_output.push_str(&chunk);
                    if slot.gen_req.stream {
                        let _ = slot.job.tx.send(StreamEvent::Token {
                            response: chunk,
                            done: false,
                        });
                    }
                }
            }

            if slot_token_history[slot_idx].is_empty() {
                slot_token_history[slot_idx] = slot.prompt_tokens.clone();
            }
            slot_token_history[slot_idx].push(next_tok);

            let n_decoded = match slot.phase {
                SlotPhase::Decode { n_decoded, .. } => n_decoded + 1,
                SlotPhase::Prefill { .. } => 1,
            };
            slot.phase = SlotPhase::Decode {
                n_decoded,
                _last_batch_idx: b_idx,
            };

            if finish_reason_done || n_decoded >= slot.gen_req.max_tokens {
                if !slot.pending_utf8.is_empty() {
                    let rem = String::from_utf8_lossy(&slot.pending_utf8).into_owned();
                    slot.pending_utf8.clear();
                    slot.full_output.push_str(&rem);
                    if slot.gen_req.stream && !rem.is_empty() {
                        let _ = slot.job.tx.send(StreamEvent::Token {
                            response: rem,
                            done: false,
                        });
                    }
                }
                if slot.gen_req.stream {
                    let _ = slot.job.tx.send(StreamEvent::Token {
                        response: String::new(),
                        done: true,
                    });
                }
                let (reasoning, clean_body) = split_reasoning_and_response(&slot.full_output);
                let (final_resp, tool_calls) = if slot.gen_req.tools.is_empty() {
                    (Some(clean_body), Vec::new())
                } else {
                    extract_tool_calls(&clean_body)
                };
                let prompt_tokens = slot.prompt_tokens.len();
                let _ = slot.job.tx.send(StreamEvent::Completed {
                    response: final_resp,
                    reasoning,
                    tool_calls,
                    usage: UsageStats {
                        prompt_tokens,
                        completion_tokens: n_decoded,
                        total_tokens: prompt_tokens + n_decoded,
                    },
                });
                if let Some(prev_path) = active_lora.take() {
                    if let Some(prev_adapter) = lora_cache.get_mut(&prev_path) {
                        let _ = ctx.lora_adapter_remove(prev_adapter);
                    }
                }
                // Keep slot_token_history[slot_idx] for prefix reuse on the next job.
            } else {
                active[slot_idx] = Some(slot);
            }
        }
    }
}

fn find_best_free_slot(
    active: &[Option<ActiveSlot>],
    slot_hashes: &[u64],
    prefix_hash: u64,
) -> Option<usize> {
    if prefix_hash != 0 {
        for (i, slot) in active.iter().enumerate() {
            if slot.is_none() && slot_hashes.get(i).copied() == Some(prefix_hash) {
                return Some(i);
            }
        }
    }
    active.iter().position(Option::is_none)
}

fn longest_common_prefix(a: &[LlamaToken], b: &[LlamaToken]) -> usize {
    a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count()
}

fn drain_valid_utf8(buf: &mut Vec<u8>) -> String {
    match std::str::from_utf8(buf) {
        Ok(s) => {
            let out = s.to_string();
            buf.clear();
            out
        }
        Err(e) => {
            let valid_up_to = e.valid_up_to();
            let out = String::from_utf8_lossy(&buf[..valid_up_to]).into_owned();
            buf.drain(..valid_up_to);
            out
        }
    }
}

fn format_prompt(model: &LlamaModel, req: &GenerationJob) -> Result<String, AiError> {
    let mut base = if !req.messages.is_empty() {
        let mut llama_msgs = Vec::with_capacity(req.messages.len() + 1);
        if !req.tools.is_empty() {
            let tools_json = serde_json::to_string(&req.tools).unwrap_or_default();
            let sys_tool = format!(
                "You have access to these tools: {tools_json}. To call a tool, respond with <tool_call>{{\"name\":\"...\",\"arguments\":{{...}}}}</tool_call>."
            );
            if let Ok(m) = LlamaChatMessage::new("system".into(), sys_tool) {
                llama_msgs.push(m);
            }
        }
        for m in &req.messages {
            let txt = match &m.content {
                MessageContent::Text(s) => s.clone(),
                MessageContent::Parts(_) => m.content.text_only(),
            };
            if let Ok(lm) = LlamaChatMessage::new(m.role.clone(), txt) {
                llama_msgs.push(lm);
            }
        }
        let tmpl = model.chat_template(None).ok();
        if let Some(t) = tmpl {
            model
                .apply_chat_template(&t, &llama_msgs, true)
                .unwrap_or_else(|_| fallback_chatml(&req.messages))
        } else {
            fallback_chatml(&req.messages)
        }
    } else if let Some(ref p) = req.prompt {
        p.clone()
    } else {
        return Err(AiError::InvalidInput(
            "Generation request requires 'prompt' or 'messages'".to_string(),
        ));
    };

    if req.reasoning_effort == ReasoningEffort::None && !base.ends_with("/no_think") {
        base.push_str("\n/no_think");
    }
    Ok(base)
}

fn fallback_chatml(messages: &[ChatMessage]) -> String {
    let mut out = String::new();
    for m in messages {
        out.push_str(&format!(
            "<|im_start|>{}\n{}<|im_end|>\n",
            m.role,
            m.content.text_only()
        ));
    }
    out.push_str("<|im_start|>assistant\n");
    out
}

fn build_sampler(model: &LlamaModel, req: &GenerationJob) -> Result<LlamaSampler, AiError> {
    let mut samplers = Vec::new();
    if let Some(ref rf) = req.response_format {
        match rf {
            ResponseFormat::Text => {}
            ResponseFormat::JsonObject => {
                let gbnf = json_schema_to_gbnf(&serde_json::json!({ "type": "object" }))?;
                let g = LlamaSampler::grammar(model, &gbnf, "root")
                    .map_err(|e| AiError::InvalidInput(format!("Grammar init failed: {e}")))?;
                samplers.push(g);
            }
            ResponseFormat::JsonSchema { json_schema } => {
                let gbnf = json_schema_to_gbnf(json_schema)?;
                let g = LlamaSampler::grammar(model, &gbnf, "root")
                    .map_err(|e| AiError::InvalidInput(format!("JSON Schema grammar failed: {e}")))?;
                samplers.push(g);
            }
        }
    }
    if (req.repetition_penalty - 1.0).abs() > 1e-4 {
        samplers.push(LlamaSampler::penalties(
            model.n_vocab(),
            64,
            req.repetition_penalty,
            0.0,
            0.0,
        ));
    }
    if req.temperature <= 0.0 {
        samplers.push(LlamaSampler::greedy());
    } else {
        if req.top_k > 0 {
            samplers.push(LlamaSampler::top_k(req.top_k));
        }
        if req.top_p < 1.0 {
            samplers.push(LlamaSampler::top_p(req.top_p, 1));
        }
        samplers.push(LlamaSampler::temp(req.temperature));
        samplers.push(LlamaSampler::dist(req.seed));
    }
    Ok(LlamaSampler::chain_simple(samplers))
}

fn l2_normalize_truncate(v: &[f32], dims: Option<usize>) -> Vec<f32> {
    let slice = match dims {
        Some(d) if d > 0 && d < v.len() => &v[..d],
        _ => v,
    };
    let norm: f32 = slice.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        slice.iter().map(|x| x / norm).collect()
    } else {
        slice.to_vec()
    }
}

fn run_embedding_job(
    model: &LlamaModel,
    backend_mgr: &LlamaBackendManager,
    cfg: &WorkerConfig,
    req: EmbeddingJob,
) -> StreamEvent {
    let pooling = match req.pooling {
        EmbeddingPooling::Mean => LlamaPoolingType::Mean,
        EmbeddingPooling::Cls => LlamaPoolingType::Cls,
    };
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(cfg.ctx_size.max(512)))
        .with_embeddings(true)
        .with_pooling_type(pooling);
    let mut ectx = match model.new_context(backend_mgr.backend(), ctx_params) {
        Ok(c) => c,
        Err(e) => {
            return StreamEvent::Error {
                message: format!("Embedding context failed: {e}"),
            };
        }
    };
    let vocab = model.vocab();
    let mut out_vecs = Vec::with_capacity(req.texts.len());
    let mut total_prompt = 0usize;
    for text in &req.texts {
        ectx.clear_kv_cache();
        let toks = vocab.tokenize(text.as_bytes(), true, true);
        total_prompt += toks.len();
        let mut batch = LlamaBatch::new(toks.len().max(1), 1);
        for (i, &t) in toks.iter().enumerate() {
            let _ = batch.add(t, i as i32, &[0], i + 1 == toks.len());
        }
        if let Err(e) = ectx.decode(&mut batch) {
            return StreamEvent::Error {
                message: format!("Embedding decode failed: {e}"),
            };
        }
        match ectx.embeddings_ith(0) {
            Ok(emb) => out_vecs.push(l2_normalize_truncate(emb, req.dimensions)),
            Err(e) => {
                return StreamEvent::Error {
                    message: format!("Failed reading embeddings: {e}"),
                };
            }
        }
    }
    let cols = out_vecs.first().map_or(0, Vec::len);
    StreamEvent::Embeddings {
        shape: [out_vecs.len(), cols],
        data: out_vecs,
        usage: UsageStats {
            prompt_tokens: total_prompt,
            completion_tokens: 0,
            total_tokens: total_prompt,
        },
    }
}

fn run_rerank_job(
    model: &LlamaModel,
    backend_mgr: &LlamaBackendManager,
    cfg: &WorkerConfig,
    req: RerankJob,
) -> StreamEvent {
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(cfg.ctx_size.max(512)))
        .with_embeddings(true)
        .with_pooling_type(LlamaPoolingType::Rank);
    let mut rctx = match model.new_context(backend_mgr.backend(), ctx_params) {
        Ok(c) => c,
        Err(e) => {
            return StreamEvent::Error {
                message: format!("Rerank context failed: {e}"),
            };
        }
    };
    let vocab = model.vocab();
    let mut items = Vec::with_capacity(req.contexts.len());
    let mut total_prompt = 0usize;
    for (idx, doc) in req.contexts.iter().enumerate() {
        rctx.clear_kv_cache();
        let combined = format!("{}\n{}", req.query, doc);
        let toks = vocab.tokenize(combined.as_bytes(), true, true);
        total_prompt += toks.len();
        let mut batch = LlamaBatch::new(toks.len().max(1), 1);
        for (i, &t) in toks.iter().enumerate() {
            let _ = batch.add(t, i as i32, &[0], i + 1 == toks.len());
        }
        if let Err(e) = rctx.decode(&mut batch) {
            return StreamEvent::Error {
                message: format!("Rerank decode failed: {e}"),
            };
        }
        let score = rctx
            .embeddings_ith(0)
            .ok()
            .and_then(|s| s.first().copied())
            .unwrap_or(0.0);
        items.push(RerankItem { id: idx, score });
    }
    items.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    if let Some(k) = req.top_k {
        items.truncate(k);
    }
    StreamEvent::Rerank {
        results: items,
        usage: UsageStats {
            prompt_tokens: total_prompt,
            completion_tokens: 0,
            total_tokens: total_prompt,
        },
    }
}

fn run_decision_job(
    model: &LlamaModel,
    ctx: &mut llama_cpp_2::context::LlamaContext<'_>,
    req: DecisionJob,
) -> StreamEvent {
    let vocab = model.vocab();
    ctx.clear_kv_cache();
    let state_toks = vocab.tokenize(req.state_text.as_bytes(), true, true);
    let state_len = state_toks.len();
    let mut batch = LlamaBatch::new(state_len.max(1), 1);
    for (i, &t) in state_toks.iter().enumerate() {
        let _ = batch.add(t, i as i32, &[0], i + 1 == state_len);
    }
    if let Err(e) = ctx.decode(&mut batch) {
        return StreamEvent::Error {
            message: format!("Decision state decode failed: {e}"),
        };
    }

    let mut answers = BTreeMap::new();
    let mut total_prompt = state_len;
    for (q_name, q) in &req.questions {
        let _ = ctx.kv_cache_seq_rm(0, Some(state_len as u32), None);
        let (q_prompt, option_labels): (String, Vec<String>) = match q {
            DecisionQuestion::Noul { instructions } => (
                format!("\nQuestion: {instructions}\nAnswer (yes/no): "),
                vec!["yes".into(), "no".into()],
            ),
            DecisionQuestion::Choice {
                instructions,
                criteria,
            } => {
                let opts = criteria
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                (
                    format!("\nQuestion: {instructions}\nOptions: {opts}\nAnswer: "),
                    criteria.keys().cloned().collect(),
                )
            }
            DecisionQuestion::Score {
                instructions,
                criteria,
            } => {
                let opts = criteria.join("; ");
                (
                    format!("\nQuestion: {instructions}\nScale: {opts}\nScore index: "),
                    (0..criteria.len()).map(|i| i.to_string()).collect(),
                )
            }
        };
        let q_toks = vocab.tokenize(q_prompt.as_bytes(), false, true);
        total_prompt += q_toks.len();
        let mut q_batch = LlamaBatch::new(q_toks.len().max(1), 1);
        for (i, &t) in q_toks.iter().enumerate() {
            let _ = q_batch.add(t, (state_len + i) as i32, &[0], i + 1 == q_toks.len());
        }
        if let Err(e) = ctx.decode(&mut q_batch) {
            return StreamEvent::Error {
                message: format!("Decision question '{q_name}' decode failed: {e}"),
            };
        }
        let logits = ctx.get_logits_ith((q_toks.len().saturating_sub(1)) as i32);
        let opt_logits: Vec<f32> = option_labels
            .iter()
            .map(|lbl| {
                vocab
                    .tokenize(lbl.as_bytes(), false, false)
                    .first()
                    .and_then(|t| logits.get(t.0 as usize).copied())
                    .unwrap_or(-100.0)
            })
            .collect();
        match score_decision_from_logits(q, &opt_logits, req.temperature) {
            Ok(ans) => {
                answers.insert(q_name.clone(), ans);
            }
            Err(e) => {
                return StreamEvent::Error {
                    message: e.to_string(),
                };
            }
        }
    }

    StreamEvent::Decision {
        answers,
        usage: UsageStats {
            prompt_tokens: total_prompt,
            completion_tokens: 0,
            total_tokens: total_prompt,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_drain_buffers_incomplete_multibyte_sequences() {
        let mut buf = vec![b'h', b'i', 0xF0, 0x9F];
        let s1 = drain_valid_utf8(&mut buf);
        assert_eq!(s1, "hi");
        assert_eq!(buf, vec![0xF0, 0x9F]);

        buf.extend_from_slice(&[0x9A, 0x80, b'!']);
        let s2 = drain_valid_utf8(&mut buf);
        assert_eq!(s2, "🚀!");
        assert!(buf.is_empty());
    }

    #[test]
    fn longest_common_prefix_matches_shared_tokens() {
        let a = vec![LlamaToken(1), LlamaToken(2), LlamaToken(3), LlamaToken(4)];
        let b = vec![LlamaToken(1), LlamaToken(2), LlamaToken(9)];
        assert_eq!(longest_common_prefix(&a, &b), 2);
    }
}
