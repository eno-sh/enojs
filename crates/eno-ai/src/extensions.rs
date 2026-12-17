use crate::AiError;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text {
        text: String,
    },
    Image {
        #[serde(default)]
        bytes: Option<Vec<u8>>,
        #[serde(default)]
        path: Option<PathBuf>,
    },
    Audio {
        #[serde(default)]
        bytes: Option<Vec<u8>>,
        #[serde(default)]
        path: Option<PathBuf>,
    },
    Video {
        #[serde(default)]
        bytes: Option<Vec<u8>>,
        #[serde(default)]
        path: Option<PathBuf>,
        #[serde(default = "default_video_fps")]
        fps: f32,
        #[serde(default = "default_max_frames")]
        max_frames: usize,
        #[serde(default)]
        include_audio: bool,
    },
}

fn default_video_fps() -> f32 {
    2.0
}

fn default_max_frames() -> usize {
    16
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: MessageContent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn text_only(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub parameters: Option<JsonValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: JsonValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    Text,
    JsonObject,
    JsonSchema { json_schema: JsonValue },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoraSpec {
    pub path: String,
    #[serde(default = "default_lora_scale")]
    pub scale: f32,
}

fn default_lora_scale() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
    None,
    Minimal,
    Low,
    #[default]
    Medium,
    High,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EmbeddingPooling {
    #[default]
    Mean,
    Cls,
}

// ---------------------------------------------------------------------------
// Decision Scoring Engine (Cloudflare Clef / clef-omni compatible)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum DecisionQuestion {
    Noul {
        instructions: String,
    },
    Choice {
        instructions: String,
        criteria: BTreeMap<String, String>,
    },
    Score {
        instructions: String,
        criteria: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DecisionAnswer {
    Noul {
        probability: f64,
    },
    Choice {
        choice: String,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: usize,
        confidence: f64,
        probabilities: Vec<f64>,
    },
}

/// Numerically stable softmax over candidate option logits.
pub fn softmax_logits(logits: &[f32], temperature: f32) -> Vec<f64> {
    if logits.is_empty() {
        return Vec::new();
    }
    let t = f64::from(temperature.max(1e-5));
    let scaled: Vec<f64> = logits.iter().map(|&x| f64::from(x) / t).collect();
    let max_val = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut exps: Vec<f64> = scaled.iter().map(|&x| (x - max_val).exp()).collect();
    let sum: f64 = exps.iter().sum();
    if sum > 0.0 && sum.is_finite() {
        for v in &mut exps {
            *v /= sum;
        }
    } else {
        let uniform = 1.0 / (exps.len() as f64);
        exps.fill(uniform);
    }
    exps
}

pub fn score_decision_from_logits(
    question: &DecisionQuestion,
    option_logits: &[f32],
    temperature: f32,
) -> Result<DecisionAnswer, AiError> {
    let probs = softmax_logits(option_logits, temperature);
    match question {
        DecisionQuestion::Noul { .. } => {
            if probs.len() < 2 {
                return Err(AiError::Engine(
                    "Noul decision question requires yes/no logits".to_string(),
                ));
            }
            Ok(DecisionAnswer::Noul {
                probability: probs[0],
            })
        }
        DecisionQuestion::Choice { criteria, .. } => {
            let keys: Vec<String> = criteria.keys().cloned().collect();
            if keys.len() != probs.len() || keys.is_empty() {
                return Err(AiError::InvalidInput(
                    "Choice criteria count does not match evaluated logits".to_string(),
                ));
            }
            let mut best_idx = 0;
            let mut best_p = -1.0f64;
            let mut map = BTreeMap::new();
            for (i, (k, p)) in keys.iter().zip(probs.iter().copied()).enumerate() {
                if p > best_p {
                    best_p = p;
                    best_idx = i;
                }
                map.insert(k.clone(), p);
            }
            Ok(DecisionAnswer::Choice {
                choice: keys[best_idx].clone(),
                confidence: best_p,
                probabilities: map,
            })
        }
        DecisionQuestion::Score { criteria, .. } => {
            if criteria.len() != probs.len() || criteria.is_empty() {
                return Err(AiError::InvalidInput(
                    "Score criteria count does not match evaluated logits".to_string(),
                ));
            }
            let mut best_idx = 0;
            let mut best_p = -1.0f64;
            for (i, &p) in probs.iter().enumerate() {
                if p > best_p {
                    best_p = p;
                    best_idx = i;
                }
            }
            Ok(DecisionAnswer::Score {
                score: best_idx,
                confidence: best_p,
                probabilities: probs,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// JSON Schema -> GBNF Grammar Compiler (for strict structured outputs)
// ---------------------------------------------------------------------------

struct GbnfBuilder {
    rules: Vec<(String, String)>,
    counter: usize,
    defs: JsonValue,
}

impl GbnfBuilder {
    fn new(root_schema: &JsonValue) -> Self {
        let defs = root_schema
            .get("$defs")
            .or_else(|| root_schema.get("definitions"))
            .cloned()
            .unwrap_or(JsonValue::Null);
        Self {
            rules: Vec::new(),
            counter: 0,
            defs,
        }
    }

    fn next_name(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}-{}", self.counter)
    }

    fn add_rule(&mut self, name: String, expr: String) {
        self.rules.push((name, expr));
    }

    fn compile_schema(&mut self, schema: &JsonValue) -> Result<String, AiError> {
        if let Some(ref_str) = schema.get("$ref").and_then(|v| v.as_str()) {
            let key = ref_str
                .rsplit('/')
                .next()
                .ok_or_else(|| AiError::InvalidInput(format!("Invalid $ref: {ref_str}")))?;
            if let Some(target) = self.defs.get(key).cloned() {
                return self.compile_schema(&target);
            }
            return Err(AiError::InvalidInput(format!(
                "Unresolved JSON Schema $ref '{ref_str}'"
            )));
        }

        if let Some(enum_vals) = schema.get("enum").and_then(|v| v.as_array()) {
            let mut alts = Vec::with_capacity(enum_vals.len());
            for v in enum_vals {
                alts.push(gbnf_literal(&v.to_string()));
            }
            let name = self.next_name("enum");
            self.add_rule(name.clone(), alts.join(" | "));
            return Ok(name);
        }

        if let Some(cval) = schema.get("const") {
            let name = self.next_name("const");
            self.add_rule(name.clone(), gbnf_literal(&cval.to_string()));
            return Ok(name);
        }

        if let Some(alts_arr) = schema
            .get("anyOf")
            .or_else(|| schema.get("oneOf"))
            .and_then(|v| v.as_array())
        {
            let mut names = Vec::with_capacity(alts_arr.len());
            for sub in alts_arr {
                names.push(self.compile_schema(sub)?);
            }
            let name = self.next_name("union");
            self.add_rule(name.clone(), names.join(" | "));
            return Ok(name);
        }

        let ty = schema.get("type").and_then(|v| v.as_str());
        match ty {
            Some("string") => Ok("string".to_string()),
            Some("number") => Ok("number".to_string()),
            Some("integer") => Ok("integer".to_string()),
            Some("boolean") => Ok("boolean".to_string()),
            Some("null") => Ok("null".to_string()),
            Some("array") => {
                let item_rule = match schema.get("items") {
                    Some(it) => self.compile_schema(it)?,
                    None => "value".to_string(),
                };
                let name = self.next_name("arr");
                let expr = format!(
                    "\"[\" ws ({item_rule} (\",\" ws {item_rule})*)? \"]\" ws"
                );
                self.add_rule(name.clone(), expr);
                Ok(name)
            }
            Some("object") | None if schema.get("properties").is_some() => {
                let props = schema
                    .get("properties")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let name = self.next_name("obj");
                if props.is_empty() {
                    self.add_rule(name.clone(), "\"{\" ws \"}\" ws".to_string());
                    return Ok(name);
                }
                let mut field_parts = Vec::with_capacity(props.len());
                for (k, prop_schema) in &props {
                    let val_rule = self.compile_schema(prop_schema)?;
                    let key_lit = gbnf_literal(&serde_json::to_string(k).unwrap_or_default());
                    field_parts.push(format!("{key_lit} ws \":\" ws {val_rule}"));
                }
                let joined = field_parts.join(" \",\" ws ");
                self.add_rule(name.clone(), format!("\" {{\" ws {joined} \"}}\" ws").replace("\" {\"", "\"{\""));
                Ok(name)
            }
            Some("object") => Ok("object".to_string()),
            _ => Ok("value".to_string()),
        }
    }

    fn finish(self, root_rule: &str) -> String {
        let mut out = format!("root ::= {root_rule}\n");
        for (name, expr) in self.rules {
            out.push_str(&format!("{name} ::= {expr}\n"));
        }
        out.push_str(
            r#"
ws ::= [ \t\n\r]*
null ::= "null" ws
boolean ::= ("true" | "false") ws
integer ::= ("-"? ([0-9] | [1-9] [0-9]*)) ws
number ::= ("-"? ([0-9] | [1-9] [0-9]*) ("." [0-9]+)? ([eE] [-+]? [0-9]+)?) ws
string ::= "\"" ([^"\\\x7F\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F]{4}))* "\"" ws
array ::= "[" ws (value ("," ws value)*)? "]" ws
object ::= "{" ws (string ":" ws value ("," ws string ":" ws value)*)? "}" ws
value ::= object | array | string | number | boolean | null
"#,
        );
        out
    }
}

fn gbnf_literal(raw: &str) -> String {
    let escaped = raw
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{escaped}\" ws")
}

pub fn json_schema_to_gbnf(schema: &JsonValue) -> Result<String, AiError> {
    let mut b = GbnfBuilder::new(schema);
    let root_rule = b.compile_schema(schema)?;
    Ok(b.finish(&root_rule))
}

// ---------------------------------------------------------------------------
// Reasoning & Tool-Call Post-Processing
// ---------------------------------------------------------------------------

pub fn split_reasoning_and_response(raw: &str) -> (Option<String>, String) {
    if let Some(start) = raw.find("<think>") {
        if let Some(rel_end) = raw[start + 7..].find("</think>") {
            let end = start + 7 + rel_end;
            let reasoning = raw[start + 7..end].trim().to_string();
            let before = raw[..start].trim();
            let after = raw[end + 8..].trim();
            let response = match (before.is_empty(), after.is_empty()) {
                (true, true) => String::new(),
                (false, true) => before.to_string(),
                (true, false) => after.to_string(),
                (false, false) => format!("{before}\n{after}"),
            };
            return (Some(reasoning), response);
        }
    }
    (None, raw.to_string())
}

pub fn extract_tool_calls(raw: &str) -> (Option<String>, Vec<ToolCall>) {
    let mut calls = Vec::new();
    let mut cleaned = String::with_capacity(raw.len());
    let mut rest = raw;
    let mut idx = 0usize;
    while let Some(start) = rest.find("<tool_call>") {
        cleaned.push_str(&rest[..start]);
        let after_tag = &rest[start + 11..];
        if let Some(end) = after_tag.find("</tool_call>") {
            let json_str = after_tag[..end].trim();
            if let Ok(v) = serde_json::from_str::<JsonValue>(json_str) {
                if let Some(name) = v.get("name").and_then(|n| n.as_str()) {
                    idx += 1;
                    let args = v
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| JsonValue::Object(Default::default()));
                    calls.push(ToolCall {
                        id: format!("call_{idx}"),
                        name: name.to_string(),
                        arguments: args,
                    });
                }
            }
            rest = &after_tag[end + 12..];
        } else {
            cleaned.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    cleaned.push_str(rest);
    let trimmed = cleaned.trim().to_string();
    let resp = if trimmed.is_empty() && !calls.is_empty() {
        None
    } else {
        Some(trimmed)
    };
    (resp, calls)
}

// ---------------------------------------------------------------------------
// Video Frame / Audio Extraction Helper (for llama.cpp libmtmd)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ExtractedVideo {
    pub frames: Vec<Vec<u8>>,
    pub audio_wav: Option<Vec<u8>>,
}

pub fn extract_video_frames(
    bytes: Option<&[u8]>,
    path: Option<&PathBuf>,
    fps: f32,
    max_frames: usize,
    include_audio: bool,
) -> Result<ExtractedVideo, AiError> {
    let tmp_dir = std::env::temp_dir().join(format!(
        "eno-ai-vid-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp_dir)
        .map_err(|e| AiError::Engine(format!("Failed creating video temp dir: {e}")))?;

    let input_path = if let Some(p) = path {
        p.clone()
    } else if let Some(b) = bytes {
        let p = tmp_dir.join("input.bin");
        std::fs::write(&p, b)
            .map_err(|e| AiError::Engine(format!("Failed writing temp video buffer: {e}")))?;
        p
    } else {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(AiError::InvalidInput(
            "Video input requires bytes or file path".to_string(),
        ));
    };

    let frame_pattern = tmp_dir.join("frame_%04d.jpg");
    let vf = format!("fps={}", fps.max(0.1));
    let status = std::process::Command::new("ffmpeg")
        .arg("-y")
        .arg("-v")
        .arg("error")
        .arg("-i")
        .arg(&input_path)
        .arg("-vf")
        .arg(&vf)
        .arg("-frames:v")
        .arg(max_frames.max(1).to_string())
        .arg(&frame_pattern)
        .status();

    let Ok(st) = status else {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(AiError::Engine(
            "Video extraction requires `ffmpeg` on PATH".to_string(),
        ));
    };
    if !st.success() {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(AiError::Engine(
            "ffmpeg failed extracting video frames".to_string(),
        ));
    }

    let mut frame_paths: Vec<PathBuf> = std::fs::read_dir(&tmp_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("frame_") && n.ends_with(".jpg"))
        })
        .collect();
    frame_paths.sort();

    let mut frames = Vec::with_capacity(frame_paths.len());
    for fp in frame_paths {
        if let Ok(data) = std::fs::read(&fp) {
            frames.push(data);
        }
    }

    let mut audio_wav = None;
    if include_audio {
        let wav_path = tmp_dir.join("audio.wav");
        if let Ok(ast) = std::process::Command::new("ffmpeg")
            .arg("-y")
            .arg("-v")
            .arg("error")
            .arg("-i")
            .arg(&input_path)
            .arg("-vn")
            .arg("-acodec")
            .arg("pcm_s16le")
            .arg("-ar")
            .arg("16000")
            .arg("-ac")
            .arg("1")
            .arg(&wav_path)
            .status()
        {
            if ast.success() {
                audio_wav = std::fs::read(&wav_path).ok();
            }
        }
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
    Ok(ExtractedVideo { frames, audio_wav })
}

// ---------------------------------------------------------------------------
// Pluggable Diffusion / TTS / STT Backends
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageGenRequest {
    pub model: String,
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub guidance: f32,
    pub seed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoGenRequest {
    pub model: String,
    pub prompt: String,
    pub image: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub num_frames: u32,
    pub fps: u32,
    pub seed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsRequest {
    pub model: String,
    pub text: String,
    pub voice: Option<String>,
    pub encoding: String,
    pub sample_rate: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttRequest {
    pub model: String,
    pub audio: Vec<u8>,
    pub task: String,
    pub language: Option<String>,
    pub vad_filter: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttWord {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SttResponse {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vtt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<SttWord>>,
}

pub trait DiffusionBackend: Send + Sync {
    fn generate_image(&self, req: &ImageGenRequest) -> Result<Vec<u8>, AiError>;
    fn generate_video(&self, req: &VideoGenRequest) -> Result<Vec<u8>, AiError>;
}

pub trait TtsBackend: Send + Sync {
    fn synthesize(&self, req: &TtsRequest) -> Result<Vec<u8>, AiError>;
}

pub trait SttBackend: Send + Sync {
    fn transcribe(&self, req: &SttRequest) -> Result<SttResponse, AiError>;
}

#[derive(Default)]
pub struct ExtensionBackends {
    pub diffusion: RwLock<HashMap<String, Arc<dyn DiffusionBackend>>>,
    pub tts: RwLock<HashMap<String, Arc<dyn TtsBackend>>>,
    pub stt: RwLock<HashMap<String, Arc<dyn SttBackend>>>,
}

impl ExtensionBackends {
    pub fn register_diffusion(&self, name: impl Into<String>, backend: Arc<dyn DiffusionBackend>) {
        if let Ok(mut g) = self.diffusion.write() {
            g.insert(name.into(), backend);
        }
    }

    pub fn register_tts(&self, name: impl Into<String>, backend: Arc<dyn TtsBackend>) {
        if let Ok(mut g) = self.tts.write() {
            g.insert(name.into(), backend);
        }
    }

    pub fn register_stt(&self, name: impl Into<String>, backend: Arc<dyn SttBackend>) {
        if let Ok(mut g) = self.stt.write() {
            g.insert(name.into(), backend);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decision_noul_choice_and_score_softmax() {
        let q_noul = DecisionQuestion::Noul {
            instructions: "Is urgent?".into(),
        };
        let ans_noul = score_decision_from_logits(&q_noul, &[2.5, -0.5], 1.0).unwrap();
        match ans_noul {
            DecisionAnswer::Noul { probability } => assert!(probability > 0.9),
            _ => panic!("expected noul answer"),
        }

        let mut criteria = BTreeMap::new();
        criteria.insert("infra".into(), "Servers".into());
        criteria.insert("payments".into(), "Billing".into());
        let q_choice = DecisionQuestion::Choice {
            instructions: "Route?".into(),
            criteria,
        };
        let ans_choice = score_decision_from_logits(&q_choice, &[0.1, 3.0], 1.0).unwrap();
        match ans_choice {
            DecisionAnswer::Choice {
                choice,
                confidence,
                probabilities,
            } => {
                assert_eq!(choice, "payments");
                assert!(confidence > 0.9);
                assert!((probabilities.values().sum::<f64>() - 1.0).abs() < 1e-6);
            }
            _ => panic!("expected choice answer"),
        }

        let q_score = DecisionQuestion::Score {
            instructions: "Severity".into(),
            criteria: vec!["0".into(), "1".into(), "2".into()],
        };
        let ans_score = score_decision_from_logits(&q_score, &[0.0, 0.2, 4.0], 1.0).unwrap();
        match ans_score {
            DecisionAnswer::Score {
                score,
                probabilities,
                ..
            } => {
                assert_eq!(score, 2);
                assert_eq!(probabilities.len(), 3);
            }
            _ => panic!("expected score answer"),
        }
    }

    #[test]
    fn compiles_json_schema_to_gbnf() {
        let schema = json!({
            "type": "object",
            "properties": {
                "host": { "type": "string" },
                "temp_c": { "type": "number" },
                "tags": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["host", "temp_c"]
        });
        let gbnf = json_schema_to_gbnf(&schema).unwrap();
        assert!(gbnf.contains("root ::="));
        assert!(gbnf.contains("\\\"host\\\""));
        assert!(gbnf.contains("\\\"temp_c\\\""));
    }

    #[test]
    fn splits_reasoning_and_tool_calls() {
        let raw = "<think>analyzing logs</think>\n<tool_call>{\"name\":\"check_disk\",\"arguments\":{\"mount\":\"/var\"}}</tool_call>";
        let (reasoning, body) = split_reasoning_and_response(raw);
        assert_eq!(reasoning.as_deref(), Some("analyzing logs"));
        let (final_text, calls) = extract_tool_calls(&body);
        assert!(final_text.is_none());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "check_disk");
        assert_eq!(calls[0].arguments["mount"], "/var");
    }
}
