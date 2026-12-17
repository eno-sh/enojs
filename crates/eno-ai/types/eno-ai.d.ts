declare module "eno:ai" {
  export type DeviceBackend = "vulkan" | "cuda" | "rocm" | "metal" | "cpu" | "rpc";
  export type DeviceTarget = "auto" | "gpu" | "cpu" | "hybrid";
  export type SplitMode = "none" | "layer" | "row";
  export type RoutingStrategy = "prefix-cache" | "least-loaded" | "round-robin";
  export type MultiGpuMode = "data-parallel" | "tensor-split";
  export type ReasoningEffort = "none" | "minimal" | "low" | "medium" | "high" | "max";

  export interface DevicePlacement {
    backend?: DeviceBackend;
    devices?: number[];
    main_gpu?: number;
    gpu_layers?: number | "all";
    split_mode?: SplitMode;
    tensor_split?: number[];
    threads?: number;
  }

  export type DeviceSpec = DeviceTarget | DevicePlacement;

  export interface DeviceInfo {
    id: number;
    backend: DeviceBackend;
    name: string;
    type: "gpu" | "cpu";
    vram_total_mb: number;
    vram_free_mb: number;
  }

  export interface AiConfigureOptions {
    modelsDir?: string;
    backendsDir?: string;
    device?: DeviceSpec;
    maxLoadedModels?: number;
    slotsPerModel?: number;
    maxQueueSize?: number;
    defaultCtxSize?: number;
    strategy?: RoutingStrategy;
    gpus?: "auto" | "cpu" | number[];
    multiGpuMode?: MultiGpuMode;
  }

  export interface LoadModelOptions {
    device?: DeviceSpec;
    gpu_layers?: number | "all";
    split_mode?: SplitMode;
    threads?: number;
    ctx_size?: number;
    slots?: number;
    mmproj?: string;
    draft_model?: string;
  }

  export interface UsageStats {
    prompt_tokens: number;
    completion_tokens: number;
    total_tokens: number;
  }

  export interface ToolDefinition {
    name: string;
    description?: string;
    parameters: Record<string, unknown>;
  }

  export interface ToolCall {
    id: string;
    name: string;
    arguments: Record<string, unknown>;
  }

  export interface ChatMessage {
    role: "system" | "user" | "assistant" | "tool";
    content: string | Array<Record<string, unknown>>;
  }

  export interface GenerationInput {
    prompt?: string;
    messages?: ChatMessage[];
    max_tokens?: number;
    temperature?: number;
    top_p?: number;
    top_k?: number;
    repetition_penalty?: number;
    seed?: number;
    stream?: boolean;
    reasoning_effort?: ReasoningEffort;
    tools?: ToolDefinition[];
    response_format?: { type: "json_object" } | { type: "json_schema"; json_schema: Record<string, unknown> };
    lora?: string | { path: string; scale?: number };
    image?: Uint8Array | number[] | string;
    audio?: Uint8Array | number[] | string;
    video?: Uint8Array | number[] | string;
    video_fps?: number;
    max_frames?: number;
    include_audio?: boolean;
  }

  export interface GenerationResult {
    response: string | Record<string, unknown> | null;
    reasoning?: string;
    tool_calls?: ToolCall[];
    usage: UsageStats;
  }

  export interface StreamChunk {
    response: string;
    done?: boolean;
  }

  export type DecisionQuestion =
    | { type: "noul"; instructions: string }
    | { type: "choice"; instructions: string; criteria: Record<string, string> }
    | { type: "score"; instructions: string; criteria: string[] };

  export interface DecisionInput {
    state: string | Record<string, unknown>;
    images?: Array<Uint8Array | string>;
    audio?: Array<Uint8Array | string>;
    videos?: Array<Uint8Array | string>;
    questions: Record<string, DecisionQuestion>;
    temperature?: number;
  }

  export interface DecisionResult {
    model: string;
    answers: Record<string, unknown>;
    usage: { prompt_tokens: number; output_tokens: number };
  }

  export interface EmbeddingInput {
    text?: string | string[];
    inputs?: Array<{ text?: string; image?: Uint8Array | string; video?: Uint8Array | string }>;
    pooling?: "mean" | "cls";
    dimensions?: number;
  }

  export interface EmbeddingResult {
    shape: [number, number];
    data: number[][];
    usage: UsageStats;
  }

  export interface RerankInput {
    query: string;
    contexts: Array<{ text: string } | string>;
    top_k?: number;
  }

  export interface RerankResult {
    response: Array<{ id: number; score: number }>;
    usage: UsageStats;
  }

  export interface RunOptions {
    device?: DeviceSpec;
    signal?: AbortSignal;
  }

  export interface WorkerStats {
    worker_id: number;
    model_id: string;
    device: DeviceTarget;
    gpu_layers: number;
    gpu_indices: number[];
    slots_total: number;
    active_slots: number;
    free_slots: number;
    queued_jobs: number;
  }

  export interface RouterStats {
    backends: Record<string, unknown>;
    loaded_models: number;
    max_loaded_models: number;
    strategy: RoutingStrategy;
    multi_gpu_mode: MultiGpuMode;
    workers: WorkerStats[];
  }

  export interface EnoAi {
    devices(): DeviceInfo[];
    configure(options: AiConfigureOptions): AiConfigureOptions;
    load(model: string, options?: LoadModelOptions): Promise<{ model: string; worker_ids: number[] }>;
    unload(model: string): Promise<boolean>;
    stats(): RouterStats;

    run(model: string, input: GenerationInput & { stream: true }, options?: RunOptions): Promise<AsyncIterable<StreamChunk>>;
    run(model: string, input: DecisionInput, options?: RunOptions): Promise<DecisionResult>;
    run(model: string, input: RerankInput, options?: RunOptions): Promise<RerankResult>;
    run(model: string, input: EmbeddingInput, options?: RunOptions): Promise<EmbeddingResult>;
    run(model: string, input: GenerationInput, options?: RunOptions): Promise<GenerationResult>;
    run(model: string, input: Record<string, unknown>, options?: RunOptions): Promise<unknown>;
  }

  export const ai: EnoAi;
  export default ai;
}
