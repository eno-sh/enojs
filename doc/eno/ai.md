# Built-In AI Engine (`eno:ai`)

`eno:ai` (`crates/eno-ai`) is Eno's native multi-user inference engine and load balancer powered by `llama.cpp` (`llama-cpp-2`), exposing a Cloudflare Workers AI-style JavaScript API (`await ai.run(model, input, options)`).

```ts
import { ai } from "eno:ai";
// Also available globally via `eno.ai`
```

---

## 1. Build Modes & Feature Flags

Enable AI support in `eno-cli` with `--features ai` (defaulting to `ai-plugins` + `ai-cpu` + `ai-mtmd` in `eno-ai`):

| Mode / Feature | Description |
|---|---|
| `ai-plugins` (default) | Builds with `GGML_BACKEND_DL` dynamic backend loading (`ggml-cpu-*`, `ggml-vulkan`, `ggml-cuda`, `ggml-rocm`, `ggml-metal`) loaded from `backendsDir` (defaulting next to the `eno` binary). Missing GPU drivers gracefully fall back to CPU. |
| `ai-static` | Mutually exclusive with `ai-plugins`. Statically links `libllama`/`libggml` and C++ runtime with one compile-time backend (`ai-cpu`, `ai-vulkan`, `ai-cuda`, `ai-rocm`, `ai-metal`). |
| `ai-mtmd` | Multimodal projector (`libmtmd`) support for vision, audio, and video frame inputs. |
| `ai-llguidance` | Strict JSON Schema / grammar constrained decoding. |
| `ai-rpc` | Remote `GGML_RPC` offloading support. |
| `ai-diffusion` | Pluggable `DiffusionBackend` hooks for image/video generation. |

---

## 2. Device Discovery, Configuration & Model Lifecycle

### `ai.devices()`
Returns an array of detected CPU and GPU backends (`DeviceInfo[]`):
`{ id, backend, backend_kind, name, description, type: "cpu" | "gpu" | "igpu" | "accel", vram_total_mb, vram_free_mb }`.

### `ai.configure(opts)`
Configures global pool, routing, and directory defaults:

```ts
ai.configure({
  modelsDir: "./models",
  backendsDir: "./ggml-backends",
  device: "auto",                 // "auto" | "gpu" | "cpu" | "hybrid" | DeviceSpec
  maxLoadedModels: 3,
  slotsPerModel: 8,
  maxQueueSize: 128,
  defaultCtxSize: 8192,
  strategy: "prefix-cache",       // "prefix-cache" | "least-loaded" | "round-robin"
  gpus: "auto",                   // "auto" | "cpu" | number[]
  multiGpuMode: "data-parallel",  // "data-parallel" | "tensor-split"
});
```

Returns the active config (snake_case fields: `models_dir`, `backends_dir`, `device`, `max_loaded_models`, `slots_per_model`, `max_queue_size`, `strategy`, `gpus`, `multi_gpu_mode`, `default_ctx_size`).

### Explicit `DeviceSpec` Object
Override device placement globally, per-model in `ai.load()`, or per-request in `ai.run(..., options)`:
- Shorthand strings: `"auto"`, `"gpu"`, `"cpu"`, `"hybrid"`
- Object: `{ backend?: "vulkan"|"cuda"|"rocm"|"metal"|"cpu"|"rpc", devices?: number[], main_gpu?: number, gpu_layers?: number | "all", split_mode?: "none"|"layer"|"row", tensor_split?: number[], threads?: number }`

### `ai.load(model, opts?)`, `ai.unload(model)`, `ai.stats()`
- `await ai.load(model, opts?)`: pre-loads a model alias (resolved under `modelsDir`) or `.gguf` file path and returns `{ model, worker_ids }`.
  - `opts`: `{ device?, gpu_layers?: "all" | -1 | number, split_mode?, threads?, ctx_size?, slots?, mmproj?, draft_model? }`.
- `await ai.unload(model)`: unloads workers for `model` and returns `boolean`.
- `ai.stats()`: returns `{ backends: { linking_mode, backends_dir, loaded_plugins, skipped_plugins, cpu_count, gpu_count }, loaded_models, max_loaded_models, strategy, multi_gpu_mode, workers: [...] }`.

---

## 3. `ai.run(model, input, options?)` Reference

`options`: `{ signal?: AbortSignal, device?: DeviceSpec }`.
Errors include `.code`: `DeviceUnavailableError`, `QueueFullError`, `ModelNotFoundError`, `InvalidInputError`, `CancelledError`, `EngineError`.

### A. Text Generation, Chat, Streaming, Tools, JSON Schema & LoRA

```ts
// Non-streaming chat + reasoning + LoRA
const res = await ai.run("qwen3-8b", {
  messages: [
    { role: "system", content: "You are a concise ops assistant." },
    { role: "user", content: "Explain TCP TIME_WAIT." },
  ],
  max_tokens: 512,
  temperature: 0.7,
  top_p: 0.9,
  top_k: 40,
  repetition_penalty: 1.1,
  seed: 42,
  reasoning_effort: "medium", // "none" | "minimal" | "low" | "medium" | "high" | "max"
  lora: "ops-adapter.gguf",   // or { path: "ops-adapter.gguf", scale: 1.0 }
}, { device: "gpu" });
// Returns: { response, reasoning?, tool_calls?, usage: { prompt_tokens, completion_tokens, total_tokens } }

// Streaming AsyncIterable
const stream = await ai.run("qwen3-8b", {
  prompt: "Write a checklist.",
  stream: true,
}, { signal: abortController.signal });

for await (const chunk of stream) {
  process.stdout.write(chunk.response);
}

// Tool calling
const toolRes = await ai.run("qwen3-8b", {
  messages: [{ role: "user", content: "Check disk on /var." }],
  tools: [{
    name: "check_disk",
    description: "Get disk usage.",
    parameters: { type: "object", properties: { mount: { type: "string" } }, required: ["mount"] },
  }],
});

// Strict JSON Schema structured output
const structured = await ai.run("qwen3-8b", {
  prompt: "Parse: node-04 hit 94C.",
  response_format: {
    type: "json_schema",
    json_schema: { type: "object", properties: { host: { type: "string" }, temp_c: { type: "number" } }, required: ["host", "temp_c"] },
  },
});
// structured.response is parsed directly into a JS object: { host: "node-04", temp_c: 94 }
```

### B. Decision Models (`clef-omni` / `noul`, `choice`, `score`)

Detected when `input.questions` is present:

```ts
const decision = await ai.run("clef-omni", {
  state: { ticket_id: "INC-4092", message: "Checkout returning 503." },
  temperature: 1.0,
  questions: {
    urgent: { type: "noul", instructions: "Is this urgent?" },
    team: {
      type: "choice",
      instructions: "Which team?",
      criteria: { payments: "Checkout/billing", infra: "Outages/DNS", other: "Other" },
    },
    severity: {
      type: "score",
      instructions: "Rate severity.",
      criteria: ["0 - Minor", "1 - Degraded", "2 - Critical"],
    },
  },
});
// Returns: { model, answers, usage: { prompt_tokens, output_tokens: 0 } }
```

### C. Vision, Video (`libmtmd`) & Audio (STT / TTS)

- **Video / Image Chat**: pass `image` (`Uint8Array`), `video` (`Uint8Array | string`, with `video_fps`, `max_frames`, `include_audio`), or `messages` with multimodal content parts.
- **Speech-to-Text (`audio` without `messages`/`prompt`)**:
  `{ audio: Uint8Array, task?: "transcribe" | "translate", language?, vad_filter?: boolean }` -> `{ text, vtt?, words?: [{ word, start, end }] }`.
- **Text-to-Speech (`voice` present, or `text` on `"aura"`/`"tts"` models)**:
  `{ text, voice?, encoding?: "mp3" | "wav" | "opus" | "pcm", sample_rate?: 24000 }` -> `Uint8Array`.

### D. Embeddings, Reranking, Translation, Summarization & Diffusion

- **Embeddings** (`text` without `target_lang`, or `inputs`):
  `{ text: ["a", "b"], pooling?: "mean" | "cls", dimensions? }` -> `{ shape: [number, number], data: number[][], usage }`.
- **Reranking** (`contexts` present):
  `{ query, contexts: [{ text: "..." }], top_k? }` -> `{ response: [{ id: number, score: number }], usage }`.
- **Translation** (`target_lang` present):
  `{ text, source_lang?: "auto", target_lang }` -> `{ translated_text, usage }`.
- **Summarization** (`input_text` present):
  `{ input_text, max_length? }` -> `{ summary, usage }`.
- **Image / Video Diffusion** (`width` / `steps` / `num_frames` present; requires registered `DiffusionBackend`):
  - Image: `{ prompt, width?: 1024, height?: 1024, steps?: 20, guidance?: 3.5, seed? }` -> `Uint8Array`.
  - Video: `{ prompt, image?, width?: 832, height?: 480, num_frames: 81, fps?: 16, seed? }` -> `Uint8Array`.
