use crate::AiError;
use crate::backend::DeviceSpec;
use crate::extensions::{
    ChatMessage, ContentPart, DecisionQuestion, EmbeddingPooling, ImageGenRequest, LoraSpec,
    MessageContent, ReasoningEffort, ResponseFormat, SttRequest, ToolDef, TtsRequest,
    VideoGenRequest, extract_video_frames,
};
use crate::router::{
    AiRouter, GpusConfig, LoadModelOptions, MultiGpuMode, RoutingStrategy,
};
use crate::worker::{
    DecisionJob, EmbeddingJob, GenerationJob, InferenceJob, JobPayload, RerankJob, StreamEvent,
    hash_prompt_prefix,
};
use eno_ext::host::runtime_host;
use eno_ext::{
    BuiltinModuleFactory, EnoSubsystem, ModuleFnFactory, SubsystemId, SubsystemMetadata,
    spawn_promise,
};
use eno_js::{ErrorKind, JsValue, JsVm};
use serde_json::{Value as JsonValue, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Mutex, mpsc};

pub struct EnoAiSubsystem;

impl EnoSubsystem for EnoAiSubsystem {
    fn metadata(&self) -> SubsystemMetadata {
        SubsystemMetadata {
            id: SubsystemId::Custom("ai".to_string()),
            name: "eno-ai",
            specifier: "eno:ai",
            phase: 4,
            engine: "llama.cpp",
            feature_flag: Some("ai"),
            compile_enabled: true,
            implemented: true,
            summary: "Native Cloudflare Workers AI-compatible LLM, multimodal, decision, embedding & load balancer engine (eno:ai)",
        }
    }

    fn modules(&self) -> Vec<Box<dyn BuiltinModuleFactory>> {
        vec![Box::new(ModuleFnFactory::new("eno:ai", &[], register_eno_ai))]
    }
}

pub fn register_eno_ai(vm: &JsVm) -> Result<JsValue, JsValue> {
    let ai = vm.create_object();

    // ai.devices() -> DeviceInfo[]
    vm.set_method(ai, "devices", 0, |vm, _, _| {
        let devs = AiRouter::global().devices();
        json_to_js(vm, &serde_json::to_value(devs).unwrap_or(JsonValue::Array(vec![])))
    })?;

    // ai.stats() -> RouterStats
    vm.set_method(ai, "stats", 0, |vm, _, _| {
        let stats = AiRouter::global().stats();
        json_to_js(vm, &serde_json::to_value(stats).unwrap_or(JsonValue::Null))
    })?;

    // ai.configure(opts) -> RouterConfig
    vm.set_method(ai, "configure", 1, |vm, _, args| {
        let obj = args.first().copied().unwrap_or_else(JsValue::undefined);
        let json_val = js_to_json(vm, obj)?;
        let cfg = configure_from_json(&json_val);
        json_to_js(vm, &serde_json::to_value(cfg).unwrap_or(JsonValue::Null))
    })?;

    // ai.load(model, opts?) -> Promise<{ model, worker_ids }>
    vm.set_method(ai, "load", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let model = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let opts_json = match args.get(1).copied() {
            Some(v) if v.is_object_like() => js_to_json(vm, v)?,
            _ => JsonValue::Object(Default::default()),
        };

        let load_opts = parse_load_options(&opts_json)?;
        spawn_promise(vm, &host, async move {
            let model_clone = model.clone();
            let res = tokio::task::spawn_blocking(move || {
                AiRouter::global().load(&model_clone, load_opts)
            })
            .await
            .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?;

            match res {
                Ok(worker_ids) => {
                    let payload = json!({ "model": model, "worker_ids": worker_ids });
                    Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &payload))
                        as Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>)
                }
                Err(e) => Err(ai_err_tuple(e)),
            }
        })
    })?;

    // ai.unload(model) -> Promise<boolean>
    vm.set_method(ai, "unload", 1, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let model = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        spawn_promise(vm, &host, async move {
            let removed = tokio::task::spawn_blocking(move || AiRouter::global().unload(&model))
                .await
                .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?;
            Ok(Box::new(move |vm: &JsVm| Ok(vm.bool(removed)))
                as Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>)
        })
    })?;

    // ai.run(model, input, options?) -> Promise<...>
    vm.set_method(ai, "run", 2, |vm, _, args| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let model = vm.to_utf8(args.first().copied().unwrap_or_else(JsValue::undefined))?;
        let input_val = args.get(1).copied().unwrap_or_else(JsValue::undefined);
        let opts_val = args.get(2).copied().unwrap_or_else(JsValue::undefined);

        let cancel = Arc::new(AtomicBool::new(false));
        let mut device_override: Option<DeviceSpec> = None;

        if opts_val.is_object_like() {
            if let Ok(sig) = vm.get(opts_val, "signal") {
                if sig.is_object_like() {
                    if let Ok(aborted) = vm.get(sig, "aborted") {
                        if aborted.to_bool() {
                            cancel.store(true, Ordering::Release);
                        }
                    }
                    let cancel_cb = cancel.clone();
                    if let Ok(cb) = vm.create_function("onAbort", 0, move |vm, _, _| {
                        cancel_cb.store(true, Ordering::Release);
                        Ok(vm.undefined())
                    }) {
                        if let Ok(add_fn) = vm.get(sig, "addEventListener") {
                            let _ = vm.call(add_fn, sig, &[vm.string("abort"), cb]);
                        }
                    }
                }
            }
            if let Ok(dev) = vm.get(opts_val, "device") {
                if !dev.is_undefined() && !dev.is_null() {
                    let dev_json = js_to_json(vm, dev)?;
                    device_override = serde_json::from_value(dev_json).ok();
                }
            }
        }

        // Extract any raw Uint8Array media before serializing input to JSON
        let raw_image = extract_optional_bytes(vm, input_val, "image");
        let raw_audio = extract_optional_bytes(vm, input_val, "audio");
        let raw_video = extract_optional_bytes(vm, input_val, "video");
        let input_json = js_to_json(vm, input_val)?;

        spawn_promise(vm, &host, async move {
            if cancel.load(Ordering::Acquire) {
                return Err(ai_err_tuple(AiError::Cancelled(
                    "Request aborted via AbortSignal".to_string(),
                )));
            }
            execute_run_async(
                model,
                input_json,
                raw_image,
                raw_audio,
                raw_video,
                device_override,
                cancel,
            )
            .await
        })
    })?;

    let exports = vm.create_object();
    vm.set(exports, "ai", ai)?;
    vm.set(exports, "default", ai)?;
    Ok(exports)
}

type PromiseBuilder = Box<dyn FnOnce(&JsVm) -> Result<JsValue, JsValue>>;

async fn execute_run_async(
    model: String,
    input: JsonValue,
    raw_image: Option<Vec<u8>>,
    raw_audio: Option<Vec<u8>>,
    raw_video: Option<Vec<u8>>,
    device_override: Option<DeviceSpec>,
    cancel: Arc<AtomicBool>,
) -> Result<PromiseBuilder, (Option<String>, String)> {
    let router = AiRouter::global();

    // 1. Decision model (Clef / clef-omni)
    if input.get("questions").is_some() {
        let state_text = match input.get("state") {
            Some(JsonValue::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        let q_map = input
            .get("questions")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                ai_err_tuple(AiError::InvalidInput(
                    "questions must be an object map".to_string(),
                ))
            })?;
        if q_map.len() > 64 {
            return Err(ai_err_tuple(AiError::InvalidInput(
                "Decision questions exceed maximum of 64".to_string(),
            )));
        }
        let mut questions = BTreeMap::new();
        for (k, v) in q_map {
            let q: DecisionQuestion = serde_json::from_value(v.clone()).map_err(|e| {
                ai_err_tuple(AiError::InvalidInput(format!(
                    "Invalid decision question '{k}': {e}"
                )))
            })?;
            questions.insert(k.clone(), q);
        }
        let temperature = input
            .get("temperature")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0) as f32;
        let prefix_hash = hash_prompt_prefix(&state_text);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = InferenceJob {
            payload: JobPayload::Decision(DecisionJob {
                state_text,
                questions,
                temperature,
            }),
            prefix_hash,
            tx,
            cancel,
        };
        router
            .submit_job(&model, device_override.as_ref(), job)
            .map_err(ai_err_tuple)?;
        return match rx.recv().await {
            Some(StreamEvent::Decision { answers, usage }) => {
                let payload = json!({
                    "model": model,
                    "answers": answers,
                    "usage": { "prompt_tokens": usage.prompt_tokens, "output_tokens": 0 }
                });
                Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &payload)))
            }
            Some(StreamEvent::Error { message }) => {
                Err((Some("EngineError".to_string()), message))
            }
            _ => Err((
                Some("EngineError".to_string()),
                "Decision worker closed unexpectedly".to_string(),
            )),
        };
    }

    // 2. Reranker (contexts + query)
    if input.get("contexts").is_some() {
        let query = input
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let contexts: Vec<String> = input
            .get("contexts")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| {
                        item.get("text")
                            .and_then(|t| t.as_str())
                            .or_else(|| item.as_str())
                            .unwrap_or("")
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let top_k = input.get("top_k").and_then(|v| v.as_u64()).map(|n| n as usize);
        let prefix_hash = hash_prompt_prefix(&query);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = InferenceJob {
            payload: JobPayload::Rerank(RerankJob {
                query,
                contexts,
                top_k,
            }),
            prefix_hash,
            tx,
            cancel,
        };
        router
            .submit_job(&model, device_override.as_ref(), job)
            .map_err(ai_err_tuple)?;
        return match rx.recv().await {
            Some(StreamEvent::Rerank { results, usage }) => {
                let payload = json!({ "response": results, "usage": usage });
                Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &payload)))
            }
            Some(StreamEvent::Error { message }) => {
                Err((Some("EngineError".to_string()), message))
            }
            _ => Err((
                Some("EngineError".to_string()),
                "Rerank worker closed unexpectedly".to_string(),
            )),
        };
    }

    // 3. TTS pack dispatch
    if input.get("voice").is_some()
        || (input.get("text").is_some()
            && (model.contains("aura") || model.contains("tts")))
    {
        let req = TtsRequest {
            model: model.clone(),
            text: input
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            voice: input
                .get("voice")
                .and_then(|v| v.as_str())
                .map(String::from),
            encoding: input
                .get("encoding")
                .and_then(|v| v.as_str())
                .unwrap_or("mp3")
                .to_string(),
            sample_rate: input
                .get("sample_rate")
                .and_then(|v| v.as_u64())
                .map(|n| n as u32)
                .unwrap_or(24000),
        };
        let backend = router
            .extensions
            .read()
            .ok()
            .and_then(|e| {
                e.tts
                    .read()
                    .ok()
                    .and_then(|m| m.get(&model).or_else(|| m.values().next()).cloned())
            })
            .ok_or_else(|| {
                ai_err_tuple(AiError::Engine(format!(
                    "No TTS backend registered for model '{model}'"
                )))
            })?;
        let bytes = tokio::task::spawn_blocking(move || backend.synthesize(&req))
            .await
            .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?
            .map_err(ai_err_tuple)?;
        return Ok(Box::new(move |vm: &JsVm| vm.create_uint8_array(&bytes)));
    }

    // 4. STT pack dispatch
    if (raw_audio.is_some() || input.get("audio").is_some())
        && input.get("messages").is_none()
        && input.get("prompt").is_none()
    {
        let audio = raw_audio.unwrap_or_default();
        let req = SttRequest {
            model: model.clone(),
            audio,
            task: input
                .get("task")
                .and_then(|v| v.as_str())
                .unwrap_or("transcribe")
                .to_string(),
            language: input
                .get("language")
                .and_then(|v| v.as_str())
                .map(String::from),
            vad_filter: input
                .get("vad_filter")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        };
        let backend = router
            .extensions
            .read()
            .ok()
            .and_then(|e| {
                e.stt
                    .read()
                    .ok()
                    .and_then(|m| m.get(&model).or_else(|| m.values().next()).cloned())
            })
            .ok_or_else(|| {
                ai_err_tuple(AiError::Engine(format!(
                    "No STT backend registered for model '{model}'"
                )))
            })?;
        let resp = tokio::task::spawn_blocking(move || backend.transcribe(&req))
            .await
            .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?
            .map_err(ai_err_tuple)?;
        let val = serde_json::to_value(resp).unwrap_or(JsonValue::Null);
        return Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &val)));
    }

    // 5. Diffusion image/video generation pack dispatch
    if input.get("width").is_some()
        || input.get("steps").is_some()
        || input.get("num_frames").is_some()
    {
        let backend = router
            .extensions
            .read()
            .ok()
            .and_then(|e| {
                e.diffusion
                    .read()
                    .ok()
                    .and_then(|m| m.get(&model).or_else(|| m.values().next()).cloned())
            })
            .ok_or_else(|| {
                ai_err_tuple(AiError::Engine(format!(
                    "No DiffusionBackend registered for model '{model}' (enable `ai-diffusion` or register a pack)"
                )))
            })?;
        let prompt = input
            .get("prompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if input.get("num_frames").is_some() {
            let req = VideoGenRequest {
                model: model.clone(),
                prompt,
                image: raw_image,
                width: input.get("width").and_then(|v| v.as_u64()).unwrap_or(832) as u32,
                height: input.get("height").and_then(|v| v.as_u64()).unwrap_or(480) as u32,
                num_frames: input
                    .get("num_frames")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(81) as u32,
                fps: input.get("fps").and_then(|v| v.as_u64()).unwrap_or(16) as u32,
                seed: input.get("seed").and_then(|v| v.as_u64()),
            };
            let bytes = tokio::task::spawn_blocking(move || backend.generate_video(&req))
                .await
                .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?
                .map_err(ai_err_tuple)?;
            return Ok(Box::new(move |vm: &JsVm| vm.create_uint8_array(&bytes)));
        } else {
            let req = ImageGenRequest {
                model: model.clone(),
                prompt,
                width: input.get("width").and_then(|v| v.as_u64()).unwrap_or(1024) as u32,
                height: input.get("height").and_then(|v| v.as_u64()).unwrap_or(1024) as u32,
                steps: input.get("steps").and_then(|v| v.as_u64()).unwrap_or(20) as u32,
                guidance: input.get("guidance").and_then(|v| v.as_f64()).unwrap_or(3.5) as f32,
                seed: input.get("seed").and_then(|v| v.as_u64()),
            };
            let bytes = tokio::task::spawn_blocking(move || backend.generate_image(&req))
                .await
                .map_err(|e| (Some("EngineError".to_string()), format!("Join error: {e}")))?
                .map_err(ai_err_tuple)?;
            return Ok(Box::new(move |vm: &JsVm| vm.create_uint8_array(&bytes)));
        }
    }

    // 6. Embeddings (`text` or `inputs` without `target_lang`)
    if (input.get("text").is_some() && input.get("target_lang").is_none())
        || input.get("inputs").is_some()
    {
        let mut texts = Vec::new();
        if let Some(t) = input.get("text") {
            match t {
                JsonValue::String(s) => texts.push(s.clone()),
                JsonValue::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            texts.push(s.to_string());
                        }
                    }
                }
                _ => {}
            }
        } else if let Some(JsonValue::Array(arr)) = input.get("inputs") {
            for item in arr {
                if let Some(s) = item.get("text").and_then(|v| v.as_str()) {
                    texts.push(s.to_string());
                } else {
                    texts.push("[multimodal-item]".to_string());
                }
            }
        }
        let pooling = match input.get("pooling").and_then(|v| v.as_str()) {
            Some("cls") => EmbeddingPooling::Cls,
            _ => EmbeddingPooling::Mean,
        };
        let dimensions = input
            .get("dimensions")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        let prefix_hash = hash_prompt_prefix(texts.first().map(|s| s.as_str()).unwrap_or(""));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let job = InferenceJob {
            payload: JobPayload::Embed(EmbeddingJob {
                texts,
                pooling,
                dimensions,
            }),
            prefix_hash,
            tx,
            cancel,
        };
        router
            .submit_job(&model, device_override.as_ref(), job)
            .map_err(ai_err_tuple)?;
        return match rx.recv().await {
            Some(StreamEvent::Embeddings { shape, data, usage }) => {
                let payload = json!({ "shape": shape, "data": data, "usage": usage });
                Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &payload)))
            }
            Some(StreamEvent::Error { message }) => {
                Err((Some("EngineError".to_string()), message))
            }
            _ => Err((
                Some("EngineError".to_string()),
                "Embedding worker closed unexpectedly".to_string(),
            )),
        };
    }

    // 7. Generation / Chat / Multimodal / Translation / Summarization shortcuts
    let mut gen_job = build_generation_job(&input, raw_image, raw_video)?;
    let is_translation = input.get("target_lang").is_some();
    let is_summary = input.get("input_text").is_some();
    let is_json_schema = matches!(
        gen_job.response_format,
        Some(ResponseFormat::JsonSchema { .. })
    );

    if is_translation {
        let src = input
            .get("source_lang")
            .and_then(|v| v.as_str())
            .unwrap_or("auto");
        let dst = input
            .get("target_lang")
            .and_then(|v| v.as_str())
            .unwrap_or("en");
        let text = input.get("text").and_then(|v| v.as_str()).unwrap_or("");
        gen_job.prompt = Some(format!(
            "Translate the following text from {src} to {dst}. Return only the translation.\n\n{text}"
        ));
    } else if is_summary {
        let text = input
            .get("input_text")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if let Some(max_len) = input.get("max_length").and_then(|v| v.as_u64()) {
            gen_job.max_tokens = max_len as usize;
        }
        gen_job.prompt = Some(format!("Summarize the following text concisely:\n\n{text}"));
    }

    let prefix_seed = gen_job
        .prompt
        .clone()
        .or_else(|| gen_job.messages.first().map(|m| m.content.text_only()))
        .unwrap_or_default();
    let prefix_hash = hash_prompt_prefix(&prefix_seed);
    let stream_mode = gen_job.stream;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let job = InferenceJob {
        payload: JobPayload::Generate(gen_job),
        prefix_hash,
        tx,
        cancel: cancel.clone(),
    };

    router
        .submit_job(&model, device_override.as_ref(), job)
        .map_err(ai_err_tuple)?;

    if stream_mode {
        let rx_shared = Arc::new(Mutex::new(rx));
        let cancel_stream = cancel;
        return Ok(Box::new(move |vm: &JsVm| {
            build_async_iterable_stream(vm, rx_shared, cancel_stream)
        }));
    }

    while let Some(ev) = rx.recv().await {
        match ev {
            StreamEvent::Completed {
                response,
                reasoning,
                tool_calls,
                usage,
            } => {
                let resp_val = if is_json_schema {
                    if let Some(ref s) = response {
                        serde_json::from_str::<JsonValue>(s).unwrap_or_else(|_| json!(s))
                    } else {
                        JsonValue::Null
                    }
                } else {
                    json!(response)
                };
                let payload = if is_translation {
                    json!({ "translated_text": response.unwrap_or_default(), "usage": usage })
                } else if is_summary {
                    json!({ "summary": response.unwrap_or_default(), "usage": usage })
                } else {
                    let mut obj = serde_json::Map::new();
                    obj.insert("response".to_string(), resp_val);
                    if let Some(r) = reasoning {
                        obj.insert("reasoning".to_string(), json!(r));
                    }
                    if !tool_calls.is_empty() {
                        obj.insert("tool_calls".to_string(), json!(tool_calls));
                    }
                    obj.insert("usage".to_string(), json!(usage));
                    JsonValue::Object(obj)
                };
                return Ok(Box::new(move |vm: &JsVm| json_to_js(vm, &payload)));
            }
            StreamEvent::Error { message } => {
                return Err((Some("EngineError".to_string()), message));
            }
            StreamEvent::Token { .. } => continue,
            _ => {}
        }
    }

    Err((
        Some("EngineError".to_string()),
        "Worker stream ended before completion".to_string(),
    ))
}

fn build_async_iterable_stream(
    vm: &JsVm,
    rx: Arc<Mutex<mpsc::UnboundedReceiver<StreamEvent>>>,
    cancel: Arc<AtomicBool>,
) -> Result<JsValue, JsValue> {
    let iter = vm.create_object();
    let rx_next = rx.clone();
    let cancel_next = cancel.clone();
    vm.set_method(iter, "next", 0, move |vm, _, _| {
        let host = runtime_host(vm)
            .ok_or_else(|| vm.create_error(ErrorKind::Error, "RuntimeHost missing", None))?;
        let rx_c = rx_next.clone();
        let cancel_c = cancel_next.clone();
        spawn_promise(vm, &host, async move {
            let mut guard = rx_c.lock().await;
            while let Some(ev) = guard.recv().await {
                match ev {
                    StreamEvent::Token { response, done } => {
                        if done {
                            return Ok(Box::new(move |vm: &JsVm| {
                                let res = vm.create_object();
                                vm.set(res, "done", vm.bool(true))?;
                                vm.set(res, "value", vm.undefined())?;
                                Ok(res)
                            }) as PromiseBuilder);
                        }
                        return Ok(Box::new(move |vm: &JsVm| {
                            let val = vm.create_object();
                            vm.set_str(val, "response", &response)?;
                            vm.set(val, "done", vm.bool(false))?;
                            let res = vm.create_object();
                            vm.set(res, "done", vm.bool(false))?;
                            vm.set(res, "value", val)?;
                            Ok(res)
                        }) as PromiseBuilder);
                    }
                    StreamEvent::Completed { .. } => {
                        return Ok(Box::new(move |vm: &JsVm| {
                            let res = vm.create_object();
                            vm.set(res, "done", vm.bool(true))?;
                            vm.set(res, "value", vm.undefined())?;
                            Ok(res)
                        }) as PromiseBuilder);
                    }
                    StreamEvent::Error { message } => {
                        return Err((Some("EngineError".to_string()), message));
                    }
                    _ => {}
                }
            }
            let _ = cancel_c;
            Ok(Box::new(move |vm: &JsVm| {
                let res = vm.create_object();
                vm.set(res, "done", vm.bool(true))?;
                vm.set(res, "value", vm.undefined())?;
                Ok(res)
            }) as PromiseBuilder)
        })
    })?;

    vm.set_method(iter, "return", 0, move |vm, _, _| {
        cancel.store(true, Ordering::Release);
        let res = vm.create_object();
        vm.set(res, "done", vm.bool(true))?;
        vm.set(res, "value", vm.undefined())?;
        Ok(res)
    })?;

    let attach = vm.eval_script(
        "(function(o){ o[Symbol.asyncIterator] = function(){ return this; }; })",
        "<eno:ai:stream>",
    )?;
    vm.call(attach, vm.undefined(), &[iter])?;
    Ok(iter)
}

fn build_generation_job(
    input: &JsonValue,
    raw_image: Option<Vec<u8>>,
    raw_video: Option<Vec<u8>>,
) -> Result<GenerationJob, (Option<String>, String)> {
    let mut job = GenerationJob::default();
    if let Some(p) = input.get("prompt").and_then(|v| v.as_str()) {
        job.prompt = Some(p.to_string());
    }
    if let Some(msgs) = input.get("messages").and_then(|v| v.as_array()) {
        for m in msgs {
            let role = m
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("user")
                .to_string();
            let content = match m.get("content") {
                Some(JsonValue::String(s)) => MessageContent::Text(s.clone()),
                Some(JsonValue::Array(parts)) => {
                    let parsed: Vec<ContentPart> = parts
                        .iter()
                        .filter_map(|p| serde_json::from_value(p.clone()).ok())
                        .collect();
                    MessageContent::Parts(parsed)
                }
                _ => MessageContent::Text(String::new()),
            };
            job.messages.push(ChatMessage { role, content });
        }
    }

    // Video understanding metadata / ffmpeg frame extraction notice
    if raw_video.is_some() || input.get("video").is_some() {
        let fps = input
            .get("video_fps")
            .and_then(|v| v.as_f64())
            .unwrap_or(2.0) as f32;
        let max_frames = input
            .get("max_frames")
            .and_then(|v| v.as_u64())
            .unwrap_or(32) as usize;
        let include_audio = input
            .get("include_audio")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let path_opt = input.get("video").and_then(|v| v.as_str()).map(PathBuf::from);
        if let Ok(extracted) = extract_video_frames(
            raw_video.as_deref(),
            path_opt.as_ref(),
            fps,
            max_frames,
            include_audio,
        ) {
            let note = format!(
                "\n[Attached video: {} sampled frames{}]",
                extracted.frames.len(),
                if extracted.audio_wav.is_some() {
                    " + audio track"
                } else {
                    ""
                }
            );
            if let Some(ref mut p) = job.prompt {
                p.push_str(&note);
            }
        }
    }
    if raw_image.is_some() {
        if let Some(ref mut p) = job.prompt {
            p.push_str("\n[Attached image]");
        }
    }

    if let Some(n) = input.get("max_tokens").and_then(|v| v.as_u64()) {
        job.max_tokens = n as usize;
    }
    if let Some(t) = input.get("temperature").and_then(|v| v.as_f64()) {
        job.temperature = t as f32;
    }
    if let Some(tp) = input.get("top_p").and_then(|v| v.as_f64()) {
        job.top_p = tp as f32;
    }
    if let Some(tk) = input.get("top_k").and_then(|v| v.as_i64()) {
        job.top_k = tk as i32;
    }
    if let Some(rp) = input.get("repetition_penalty").and_then(|v| v.as_f64()) {
        job.repetition_penalty = rp as f32;
    }
    if let Some(s) = input.get("seed").and_then(|v| v.as_u64()) {
        job.seed = s as u32;
    }
    if let Some(st) = input.get("stream").and_then(|v| v.as_bool()) {
        job.stream = st;
    }
    if let Some(re) = input.get("reasoning_effort") {
        if let Ok(parsed) = serde_json::from_value::<ReasoningEffort>(re.clone()) {
            job.reasoning_effort = parsed;
        }
    }
    if let Some(tools) = input.get("tools").and_then(|v| v.as_array()) {
        for t in tools {
            if let Ok(parsed) = serde_json::from_value::<ToolDef>(t.clone()) {
                job.tools.push(parsed);
            }
        }
    }
    if let Some(rf) = input.get("response_format") {
        if let Ok(parsed) = serde_json::from_value::<ResponseFormat>(rf.clone()) {
            job.response_format = Some(parsed);
        }
    }
    if let Some(lora) = input.get("lora") {
        match lora {
            JsonValue::String(path) => {
                job.lora = Some(LoraSpec {
                    path: path.clone(),
                    scale: 1.0,
                });
            }
            JsonValue::Object(_) => {
                if let Ok(parsed) = serde_json::from_value::<LoraSpec>(lora.clone()) {
                    job.lora = Some(parsed);
                }
            }
            _ => {}
        }
    }
    Ok(job)
}

fn parse_load_options(v: &JsonValue) -> Result<LoadModelOptions, JsValue> {
    let mut opts = LoadModelOptions::default();
    if let Some(d) = v.get("device") {
        if let Ok(spec) = serde_json::from_value::<DeviceSpec>(d.clone()) {
            opts.device = Some(spec);
        }
    }
    if let Some(gl) = v.get("gpu_layers") {
        if gl.as_str() == Some("all") || gl.as_i64() == Some(-1) {
            opts.gpu_layers = Some(u32::MAX);
        } else if let Some(n) = gl.as_u64() {
            opts.gpu_layers = Some(n as u32);
        }
    }
    if let Some(sm) = v.get("split_mode") {
        opts.split_mode = serde_json::from_value(sm.clone()).ok();
    }
    if let Some(th) = v.get("threads").and_then(|x| x.as_u64()) {
        opts.threads = Some(th as u32);
    }
    if let Some(c) = v.get("ctx_size").and_then(|x| x.as_u64()) {
        opts.ctx_size = Some(c as u32);
    }
    if let Some(s) = v.get("slots").and_then(|x| x.as_u64()) {
        opts.slots = Some(s as usize);
    }
    if let Some(mm) = v.get("mmproj").and_then(|x| x.as_str()) {
        opts.mmproj = Some(PathBuf::from(mm));
    }
    if let Some(dm) = v.get("draft_model").and_then(|x| x.as_str()) {
        opts.draft_model = Some(PathBuf::from(dm));
    }
    Ok(opts)
}

pub fn configure_from_json(json_val: &JsonValue) -> crate::router::RouterConfig {
    let router = AiRouter::global();
    let mut cfg = router.config();
    if let Some(m) = json_val.get("modelsDir").and_then(|v| v.as_str()) {
        cfg.models_dir = PathBuf::from(m);
    }
    if let Some(b) = json_val.get("backendsDir").and_then(|v| v.as_str()) {
        cfg.backends_dir = Some(PathBuf::from(b));
    }
    if let Some(d) = json_val.get("device") {
        if let Ok(spec) = serde_json::from_value::<DeviceSpec>(d.clone()) {
            cfg.device = spec;
        }
    }
    if let Some(n) = json_val.get("maxLoadedModels").and_then(|v| v.as_u64()) {
        cfg.max_loaded_models = (n as usize).max(1);
    }
    if let Some(n) = json_val.get("slotsPerModel").and_then(|v| v.as_u64()) {
        cfg.slots_per_model = (n as usize).max(1);
    }
    if let Some(n) = json_val.get("maxQueueSize").and_then(|v| v.as_u64()) {
        cfg.max_queue_size = (n as usize).max(1);
    }
    if let Some(n) = json_val.get("defaultCtxSize").and_then(|v| v.as_u64()) {
        cfg.default_ctx_size = (n as u32).max(512);
    }
    if let Some(s) = json_val.get("strategy") {
        if let Ok(strat) = serde_json::from_value::<RoutingStrategy>(s.clone()) {
            cfg.strategy = strat;
        }
    }
    if let Some(g) = json_val.get("gpus") {
        if let Ok(gpus) = serde_json::from_value::<GpusConfig>(g.clone()) {
            cfg.gpus = gpus;
        }
    }
    if let Some(mg) = json_val.get("multiGpuMode") {
        if let Ok(mode) = serde_json::from_value::<MultiGpuMode>(mg.clone()) {
            cfg.multi_gpu_mode = mode;
        }
    }
    router.configure(cfg.clone());
    cfg
}

pub fn load_from_json(model: &str, opts_json: &JsonValue) -> Result<Vec<usize>, AiError> {
    let mut opts = LoadModelOptions::default();
    if let Some(d) = opts_json.get("device") {
        if let Ok(spec) = serde_json::from_value::<DeviceSpec>(d.clone()) {
            opts.device = Some(spec);
        }
    }
    if let Some(gl) = opts_json.get("gpu_layers") {
        if gl.as_str() == Some("all") || gl.as_i64() == Some(-1) {
            opts.gpu_layers = Some(u32::MAX);
        } else if let Some(n) = gl.as_u64() {
            opts.gpu_layers = Some(n as u32);
        }
    }
    if let Some(sm) = opts_json.get("split_mode") {
        opts.split_mode = serde_json::from_value(sm.clone()).ok();
    }
    if let Some(th) = opts_json.get("threads").and_then(|x| x.as_u64()) {
        opts.threads = Some(th as u32);
    }
    if let Some(c) = opts_json.get("ctx_size").and_then(|x| x.as_u64()) {
        opts.ctx_size = Some(c as u32);
    }
    if let Some(s) = opts_json.get("slots").and_then(|x| x.as_u64()) {
        opts.slots = Some(s as usize);
    }
    if let Some(mm) = opts_json.get("mmproj").and_then(|x| x.as_str()) {
        opts.mmproj = Some(PathBuf::from(mm));
    }
    if let Some(dm) = opts_json.get("draft_model").and_then(|x| x.as_str()) {
        opts.draft_model = Some(PathBuf::from(dm));
    }
    AiRouter::global().load(model, opts)
}

pub async fn run_from_json(
    model: String,
    input: JsonValue,
    device_override: Option<DeviceSpec>,
) -> Result<JsonValue, AiError> {
    let router = AiRouter::global();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut gen_job = build_generation_job(&input, None, None)
        .map_err(|(_, msg)| AiError::InvalidInput(msg))?;
    gen_job.stream = false;
    let is_json_schema = matches!(
        gen_job.response_format,
        Some(crate::extensions::ResponseFormat::JsonSchema { .. })
    );
    let prefix_seed = gen_job
        .prompt
        .clone()
        .or_else(|| gen_job.messages.first().map(|m| m.content.text_only()))
        .unwrap_or_default();
    let prefix_hash = hash_prompt_prefix(&prefix_seed);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let job = InferenceJob {
        payload: JobPayload::Generate(gen_job),
        prefix_hash,
        tx,
        cancel,
    };
    router.submit_job(&model, device_override.as_ref(), job)?;
    while let Some(ev) = rx.recv().await {
        match ev {
            StreamEvent::Completed {
                response,
                reasoning,
                tool_calls,
                usage,
            } => {
                let resp_val = if is_json_schema {
                    if let Some(ref s) = response {
                        serde_json::from_str::<JsonValue>(s).unwrap_or_else(|_| json!(s))
                    } else {
                        JsonValue::Null
                    }
                } else {
                    json!(response)
                };
                let mut obj = serde_json::Map::new();
                obj.insert("response".to_string(), resp_val);
                if let Some(r) = reasoning {
                    obj.insert("reasoning".to_string(), json!(r));
                }
                if !tool_calls.is_empty() {
                    obj.insert("tool_calls".to_string(), json!(tool_calls));
                }
                obj.insert("usage".to_string(), json!(usage));
                return Ok(JsonValue::Object(obj));
            }
            StreamEvent::Error { message } => return Err(AiError::Engine(message)),
            _ => continue,
        }
    }
    Err(AiError::Engine("Worker stream ended before completion".to_string()))
}

fn extract_optional_bytes(vm: &JsVm, obj: JsValue, key: &str) -> Option<Vec<u8>> {
    if !obj.is_object_like() {
        return None;
    }
    let val = vm.get(obj, key).ok()?;
    if val.is_undefined() || val.is_null() {
        return None;
    }
    vm.extract_bytes(val)
}

fn json_to_js(vm: &JsVm, val: &JsonValue) -> Result<JsValue, JsValue> {
    let s = serde_json::to_string(val)
        .map_err(|e| vm.create_error(ErrorKind::Error, &format!("JSON serialize failed: {e}"), None))?;
    vm.json_parse(&s)
}

fn js_to_json(vm: &JsVm, val: JsValue) -> Result<JsonValue, JsValue> {
    if val.is_undefined() || val.is_null() {
        return Ok(JsonValue::Null);
    }
    let s_val = vm.json_stringify(val, vm.undefined(), vm.undefined())?;
    if s_val.is_undefined() {
        return Ok(JsonValue::Null);
    }
    let s = vm.to_utf8(s_val)?;
    serde_json::from_str(&s)
        .map_err(|e| vm.create_error(ErrorKind::TypeError, &format!("JSON parse failed: {e}"), None))
}

fn ai_err_tuple(err: AiError) -> (Option<String>, String) {
    let code = match &err {
        AiError::DeviceUnavailable(_) => "DeviceUnavailableError",
        AiError::QueueFull(_) => "QueueFullError",
        AiError::ModelNotFound(_) => "ModelNotFoundError",
        AiError::InvalidInput(_) => "InvalidInputError",
        AiError::Cancelled(_) => "CancelledError",
        AiError::Engine(_) => "EngineError",
    };
    (Some(code.to_string()), err.to_string())
}
