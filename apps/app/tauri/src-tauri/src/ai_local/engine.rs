//! The inference engine: one dedicated thread that owns llama.cpp, the loaded
//! model and runs chat requests one after the other.
//!
//! Why a dedicated thread: llama.cpp calls block for seconds (model load,
//! prompt processing) and its model/context types are tied together by
//! lifetimes. Keeping them on one OS thread keeps the Tauri async runtime
//! free and avoids sharing native handles across threads. The rest of the app
//! talks to it through [`EngineHandle`] (a channel) and receives tokens through
//! an [`EventSink`] callback, so this file does not depend on Tauri and can be
//! exercised from a plain test.
//!
//! Only one model is loaded at a time: loading another drops the previous one
//! first so both never sit in memory together.

use super::backend::{Backend, BackendRecommendation};
use super::error::{AiLocalError, AiResult};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

/// One chat turn. `role` is "system", "user" or "assistant".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Generation settings; every field is optional and has a sensible default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatOptions {
    /// Maximum tokens to generate (default 1024, always limited by the context).
    pub max_tokens: Option<u32>,
    /// 0 = deterministic (greedy). Default 0.8.
    pub temperature: Option<f32>,
    /// Default 0.95.
    pub top_p: Option<f32>,
    /// Default 40.
    pub top_k: Option<i32>,
    /// Default 0.05.
    pub min_p: Option<f32>,
    /// Fixed seed for reproducible output; random when unset.
    pub seed: Option<u32>,
}

pub const DEFAULT_MAX_TOKENS: u32 = 1024;
pub const DEFAULT_TEMPERATURE: f32 = 0.8;
pub const DEFAULT_TOP_P: f32 = 0.95;
pub const DEFAULT_TOP_K: i32 = 40;
pub const DEFAULT_MIN_P: f32 = 0.05;
/// Longest context we allocate by default; enough for chat, quick to fill.
pub const DEFAULT_CONTEXT_CAP: u32 = 8192;

/// What to load and how.
#[derive(Debug, Clone)]
pub struct LoadJob {
    pub model_id: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Backend to use. `explicit` says whether the user picked it (then a
    /// missing device is an error) or it came from the recommendation (then
    /// we fall back to the CPU with a note).
    pub backend: Backend,
    pub explicit: bool,
    pub recommendation: BackendRecommendation,
    /// Context length override (tokens). `None` sizes it from free memory.
    pub context_size: Option<u32>,
}

/// Describes the model that is loaded now. Returned by `ai_local_load_model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedModelInfo {
    pub model_id: String,
    /// Backend actually used.
    pub backend: Backend,
    /// llama.cpp device description, e.g. "NVIDIA GeForce GTX 1650".
    pub device: Option<String>,
    pub gpu_layers: u32,
    pub total_layers: u32,
    pub context_size: u32,
    pub threads: u32,
    /// "model" when the GGUF carries a chat template, "chatml" when we fell
    /// back to the generic ChatML format.
    pub chat_template: String,
    pub load_ms: u64,
    /// Anything the user should know (e.g. GPU fallback).
    pub note: Option<String>,
}

/// Why a generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// The model ended its answer.
    Stop,
    /// `maxTokens` or the context length was reached.
    Length,
    /// `ai_local_cancel` was called.
    Cancelled,
}

/// Payload of `ai-local://token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenEvent {
    pub request_id: String,
    /// Text of this piece (may be several characters, or empty for a partial
    /// UTF-8 sequence that completes in the next piece; empty ones are not sent).
    pub text: String,
    /// 0-based index of the generated token.
    pub index: u32,
}

/// Payload of `ai-local://done`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoneEvent {
    pub request_id: String,
    pub finish_reason: FinishReason,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    /// Time to process the prompt.
    pub prompt_ms: u64,
    /// Generation speed after the prompt (tokens per second).
    pub tokens_per_second: f64,
    /// Whole request, prompt included.
    pub total_ms: u64,
}

/// Payload of `ai-local://error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorEvent {
    pub request_id: String,
    pub code: String,
    pub message: String,
}

/// Everything the engine reports while generating.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    Token(TokenEvent),
    Done(DoneEvent),
    Error(ErrorEvent),
}

/// Receives engine events (the Tauri layer turns them into window events).
pub type EventSink = Arc<dyn Fn(EngineEvent) + Send + Sync>;

/// A chat request queued on the engine thread.
pub struct ChatJob {
    pub request_id: String,
    pub messages: Vec<ChatMessage>,
    pub options: ChatOptions,
    pub cancel: Arc<AtomicBool>,
}

/// Work items for the engine thread. Without an engine (`--no-default-features`)
/// nothing reads them, hence the `dead_code` allowance there.
#[cfg_attr(not(feature = "ai-cpu"), allow(dead_code))]
enum Job {
    Load(Box<LoadJob>, mpsc::Sender<AiResult<LoadedModelInfo>>),
    Unload(mpsc::Sender<()>),
    Chat(ChatJob),
}

/// Cheap, cloneable handle to the engine thread.
#[derive(Clone)]
pub struct EngineHandle {
    jobs: mpsc::Sender<Job>,
}

impl EngineHandle {
    /// Starts the engine thread. Call once per process: llama.cpp's backend
    /// can only be initialised once.
    pub fn spawn(sink: EventSink) -> AiResult<Self> {
        #[cfg(feature = "ai-cpu")]
        {
            let (jobs, receiver) = mpsc::channel();
            std::thread::Builder::new()
                .name("ai-local-engine".into())
                .spawn(move || llama::run(receiver, sink))?;
            Ok(Self { jobs })
        }
        #[cfg(not(feature = "ai-cpu"))]
        {
            let _ = sink;
            Err(AiLocalError::EngineNotBuilt)
        }
    }

    /// Loads a model, replacing the current one. Blocks until done: call it
    /// from a blocking task, not from async code directly.
    pub fn load_blocking(&self, job: LoadJob) -> AiResult<LoadedModelInfo> {
        let (reply, answer) = mpsc::channel();
        self.jobs
            .send(Job::Load(Box::new(job), reply))
            .map_err(|_| engine_stopped())?;
        answer.recv().map_err(|_| engine_stopped())?
    }

    /// Unloads the current model (no-op when none). Blocks until done.
    pub fn unload_blocking(&self) -> AiResult<()> {
        let (reply, answer) = mpsc::channel();
        self.jobs
            .send(Job::Unload(reply))
            .map_err(|_| engine_stopped())?;
        answer.recv().map_err(|_| engine_stopped())
    }

    /// Queues a chat request; results arrive through the event sink.
    pub fn chat(&self, job: ChatJob) -> AiResult<()> {
        self.jobs.send(Job::Chat(job)).map_err(|_| engine_stopped())
    }
}

fn engine_stopped() -> AiLocalError {
    AiLocalError::Engine("the inference thread stopped".into())
}

/// Moves the longest complete UTF-8 prefix out of `pending` and returns it,
/// keeping an unfinished multi-byte character for the next token. Tokens can
/// split characters (emoji, CJK), so pieces cannot be decoded one by one.
/// Invalid bytes become U+FFFD instead of being kept forever.
pub fn take_complete_utf8(pending: &mut Vec<u8>) -> String {
    let mut text = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                text.push_str(valid);
                pending.clear();
                return text;
            }
            Err(error) => {
                let valid_len = error.valid_up_to();
                text.push_str(&String::from_utf8_lossy(&pending[..valid_len]));
                match error.error_len() {
                    // Truly invalid sequence: replace it and keep going.
                    Some(bad_len) => {
                        text.push(char::REPLACEMENT_CHARACTER);
                        pending.drain(..valid_len + bad_len);
                    }
                    // Incomplete character at the end: wait for more bytes.
                    None => {
                        pending.drain(..valid_len);
                        return text;
                    }
                }
            }
        }
    }
}

#[cfg(feature = "ai-cpu")]
mod llama {
    //! llama.cpp implementation of the engine thread.
    use super::*;
    use crate::ai_local::backend::{kv_bytes_per_token, plan_context_size, plan_gpu_layers};
    use llama_cpp_2::context::params::LlamaContextParams;
    use llama_cpp_2::gguf::GgufContext;
    use llama_cpp_2::llama_backend::LlamaBackend;
    use llama_cpp_2::llama_batch::LlamaBatch;
    use llama_cpp_2::model::params::LlamaModelParams;
    use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
    use llama_cpp_2::sampling::LlamaSampler;
    use llama_cpp_2::{
        LlamaBackendDevice, LlamaBackendDeviceType, list_llama_ggml_backend_devices,
    };
    use std::num::NonZeroU32;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    const MIB: u64 = 1024 * 1024;
    /// Tokens processed per decode call while reading the prompt.
    const PROMPT_BATCH: usize = 512;

    struct LoadedModel {
        model: LlamaModel,
        template: LlamaChatTemplate,
        info: LoadedModelInfo,
    }

    pub(super) fn run(jobs: mpsc::Receiver<Job>, sink: EventSink) {
        // llama.cpp logs a lot to stderr; errors reach the UI through our own
        // results, so keep its logs quiet.
        llama_cpp_2::send_logs_to_tracing(
            llama_cpp_2::LogOptions::default().with_logs_enabled(false),
        );
        let backend = LlamaBackend::init();
        let mut loaded: Option<LoadedModel> = None;

        for job in jobs {
            let backend = match &backend {
                Ok(backend) => backend,
                Err(e) => {
                    let error = AiLocalError::Engine(format!("llama.cpp failed to start: {e}"));
                    fail_job(job, error, &sink);
                    continue;
                }
            };
            match job {
                Job::Load(load, reply) => {
                    // Drop the old model first so both never sit in memory.
                    drop(loaded.take());
                    let result = load_model(backend, &load);
                    let _ =
                        reply.send(result.as_ref().map(|m| m.info.clone()).map_err(clone_error));
                    loaded = result.ok();
                }
                Job::Unload(reply) => {
                    loaded = None;
                    let _ = reply.send(());
                }
                Job::Chat(chat) => {
                    let request_id = chat.request_id.clone();
                    let outcome = match &loaded {
                        Some(model) => run_chat(backend, model, &chat, &sink),
                        None => Err(AiLocalError::NoModelLoaded),
                    };
                    match outcome {
                        Ok(done) => sink(EngineEvent::Done(done)),
                        Err(e) => sink(EngineEvent::Error(ErrorEvent {
                            request_id,
                            code: e.code().into(),
                            message: e.to_string(),
                        })),
                    }
                }
            }
        }
    }

    /// Answers a job when the engine cannot run at all.
    fn fail_job(job: Job, error: AiLocalError, sink: &EventSink) {
        match job {
            Job::Load(_, reply) => {
                let _ = reply.send(Err(error));
            }
            Job::Unload(reply) => {
                let _ = reply.send(());
            }
            Job::Chat(chat) => sink(EngineEvent::Error(ErrorEvent {
                request_id: chat.request_id,
                code: error.code().into(),
                message: error.to_string(),
            })),
        }
    }

    /// `AiLocalError` holds an `io::Error` so it is not `Clone`; the load
    /// reply only needs code + message, which `Engine` keeps.
    fn clone_error(e: &AiLocalError) -> AiLocalError {
        match e {
            AiLocalError::BackendUnavailable { backend, reason } => {
                AiLocalError::BackendUnavailable {
                    backend: backend.clone(),
                    reason: reason.clone(),
                }
            }
            AiLocalError::InvalidRequest(m) => AiLocalError::InvalidRequest(m.clone()),
            other => AiLocalError::Engine(other.to_string()),
        }
    }

    fn engine_error(context: &str, e: impl std::fmt::Display) -> AiLocalError {
        AiLocalError::Engine(format!("{context}: {e}"))
    }

    /// Picks the llama.cpp device for `backend`: the GPU of that backend with
    /// the most free memory. `None` means CPU.
    fn pick_device(backend: Backend, devices: &[LlamaBackendDevice]) -> Option<LlamaBackendDevice> {
        if !backend.is_gpu() {
            return None;
        }
        devices
            .iter()
            .filter(|d| {
                matches!(
                    d.device_type,
                    LlamaBackendDeviceType::Gpu | LlamaBackendDeviceType::IntegratedGpu
                )
            })
            .filter(|d| d.backend.eq_ignore_ascii_case(backend.ggml_backend_name()))
            .max_by_key(|d| d.memory_free)
            .cloned()
    }

    /// Reads `<arch>.block_count` from the GGUF header without loading weights.
    fn read_block_count(path: &std::path::Path) -> Option<u32> {
        let gguf = GgufContext::from_file(path)?;
        let arch_index = gguf.find_key("general.architecture");
        let arch = (arch_index >= 0)
            .then(|| gguf.val_str(arch_index))
            .flatten()?;
        let index = gguf.find_key(&format!("{arch}.block_count"));
        if index < 0 || gguf.kv_type(index) != llama_cpp_sys_2::GGUF_TYPE_UINT32 {
            return None;
        }
        Some(gguf.val_u32(index))
    }

    fn load_model(backend: &LlamaBackend, job: &LoadJob) -> AiResult<LoadedModel> {
        let started = Instant::now();
        let devices = list_llama_ggml_backend_devices();
        let mut note = None;
        let device = match pick_device(job.backend, &devices) {
            Some(device) => Some(device),
            None if job.backend.is_gpu() && job.explicit => {
                return Err(AiLocalError::BackendUnavailable {
                    backend: format!("{:?}", job.backend),
                    reason: "no device of this backend was found at runtime (driver missing?)"
                        .into(),
                });
            }
            None if job.backend.is_gpu() => {
                note = Some(format!(
                    "no {:?} device found at runtime; running on the CPU",
                    job.backend
                ));
                None
            }
            None => None,
        };

        let block_count = read_block_count(&job.path);
        let all_layers = block_count.map_or(u32::MAX, |b| b + 1);
        // VRAM we let the model use: 90% of what is free now minus room for
        // compute buffers.
        let gpu_budget = device.as_ref().map_or(0, |d| {
            (d.memory_free as u64 / 100 * 90).saturating_sub(384 * MIB)
        });
        let gpu_layers = match (&device, block_count) {
            (None, _) => 0,
            (Some(_), Some(blocks)) => plan_gpu_layers(job.size_bytes, blocks, gpu_budget),
            // Unknown layer count: all or nothing.
            (Some(_), None) if gpu_budget >= job.size_bytes => u32::MAX,
            (Some(_), None) => 0,
        };
        let backend_used = if gpu_layers == 0 {
            Backend::Cpu
        } else {
            job.backend
        };
        if job.backend.is_gpu() && device.is_some() && gpu_layers == 0 {
            note = Some("not enough free GPU memory for this model; running on the CPU".into());
        }

        let mut params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
        if let (Some(device), true) = (&device, gpu_layers > 0) {
            params = params
                .with_devices(&[device.index])
                .map_err(|e| engine_error("selecting the GPU", e))?;
        }
        let model = LlamaModel::load_from_file(backend, &job.path, &params)
            .map_err(|e| engine_error("loading the model", e))?;

        // Context length from the memory left next to the weights.
        let fully_on_gpu = gpu_layers >= all_layers && gpu_layers > 0;
        let free_for_kv = if fully_on_gpu {
            gpu_budget.saturating_sub(job.size_bytes)
        } else {
            job.recommendation
                .max_model_bytes
                .saturating_sub(job.size_bytes)
        }
        .max(64 * MIB);
        let kv_per_token = kv_bytes_per_token(
            model.n_layer(),
            u32::try_from(model.n_embd()).unwrap_or(0),
            model.n_head(),
            model.n_head_kv(),
        );
        let n_ctx_train = model.n_ctx_train();
        let context_size = match job.context_size {
            Some(requested) => requested.clamp(512, n_ctx_train.max(512)),
            None => plan_context_size(kv_per_token, free_for_kv, n_ctx_train, DEFAULT_CONTEXT_CAP),
        };

        let (template, template_source) = match model.chat_template(None) {
            Ok(template) => (template, "model"),
            Err(_) => (
                LlamaChatTemplate::new("chatml").map_err(|e| engine_error("chat template", e))?,
                "chatml",
            ),
        };

        let total_layers = model.n_layer() + 1;
        Ok(LoadedModel {
            info: LoadedModelInfo {
                model_id: job.model_id.clone(),
                backend: backend_used,
                device: device.filter(|_| gpu_layers > 0).map(|d| d.description),
                gpu_layers: gpu_layers.min(total_layers),
                total_layers,
                context_size,
                threads: job.recommendation.threads,
                chat_template: template_source.into(),
                load_ms: started.elapsed().as_millis() as u64,
                note,
            },
            model,
            template,
        })
    }

    fn build_sampler(options: &ChatOptions) -> LlamaSampler {
        let temperature = options.temperature.unwrap_or(DEFAULT_TEMPERATURE);
        if temperature <= 0.0 {
            return LlamaSampler::greedy();
        }
        LlamaSampler::chain_simple([
            LlamaSampler::top_k(options.top_k.unwrap_or(DEFAULT_TOP_K)),
            LlamaSampler::top_p(options.top_p.unwrap_or(DEFAULT_TOP_P), 1),
            LlamaSampler::min_p(options.min_p.unwrap_or(DEFAULT_MIN_P), 1),
            LlamaSampler::temp(temperature),
            // u32::MAX asks llama.cpp for a random seed.
            LlamaSampler::dist(options.seed.unwrap_or(u32::MAX)),
        ])
    }

    fn run_chat(
        backend: &LlamaBackend,
        loaded: &LoadedModel,
        job: &ChatJob,
        sink: &EventSink,
    ) -> AiResult<DoneEvent> {
        let started = Instant::now();
        let cancelled = || job.cancel.load(Ordering::Relaxed);
        let done = |reason, prompt_tokens, completion_tokens, prompt_ms, tps| DoneEvent {
            request_id: job.request_id.clone(),
            finish_reason: reason,
            prompt_tokens,
            completion_tokens,
            prompt_ms,
            tokens_per_second: tps,
            total_ms: started.elapsed().as_millis() as u64,
        };
        if cancelled() {
            return Ok(done(FinishReason::Cancelled, 0, 0, 0, 0.0));
        }

        // 1. Messages -> prompt with the model's own chat template.
        let messages = job
            .messages
            .iter()
            .map(|m| LlamaChatMessage::new(m.role.clone(), m.content.clone()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                AiLocalError::InvalidRequest(format!("message contains a NUL byte: {e}"))
            })?;
        let prompt = loaded
            .model
            .apply_chat_template(&loaded.template, &messages, true)
            .map_err(|e| engine_error("applying the chat template", e))?;
        let vocab = loaded.model.vocab();
        let prompt_tokens = vocab.tokenize(prompt.as_bytes(), true, true);

        let n_ctx = loaded.info.context_size;
        if prompt_tokens.len() as u64 + 1 >= u64::from(n_ctx) {
            return Err(AiLocalError::InvalidRequest(format!(
                "the conversation is {} tokens, longer than the context ({n_ctx}); shorten it or reload with a larger context",
                prompt_tokens.len()
            )));
        }

        // 2. A fresh context per request: no state leaks between chats.
        let threads = i32::try_from(loaded.info.threads).unwrap_or(4);
        let context_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(PROMPT_BATCH as u32)
            .with_n_threads(threads)
            .with_n_threads_batch(threads);
        let mut context = loaded
            .model
            .new_context(backend, context_params)
            .map_err(|e| engine_error("creating the context", e))?;

        // 3. Read the prompt in batches; only the last token needs logits.
        let mut batch = LlamaBatch::new(PROMPT_BATCH, 1);
        let last_index = prompt_tokens.len() - 1;
        for (chunk_number, chunk) in prompt_tokens.chunks(PROMPT_BATCH).enumerate() {
            if cancelled() {
                return Ok(done(
                    FinishReason::Cancelled,
                    prompt_tokens.len() as u32,
                    0,
                    0,
                    0.0,
                ));
            }
            batch.clear();
            for (offset, &token) in chunk.iter().enumerate() {
                let position = chunk_number * PROMPT_BATCH + offset;
                batch
                    .add(token, position as i32, &[0], position == last_index)
                    .map_err(|e| engine_error("building the prompt batch", e))?;
            }
            context
                .decode(&mut batch)
                .map_err(|e| engine_error("reading the prompt", e))?;
        }
        let prompt_ms = started.elapsed().as_millis() as u64;

        // 4. Generate token by token, streaming text as it completes.
        let generation_started = Instant::now();
        let mut sampler = build_sampler(&job.options);
        let max_tokens = job.options.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS).max(1);
        let mut position = prompt_tokens.len() as i32;
        let mut generated: u32 = 0;
        let mut piece = Vec::new();
        let mut pending_utf8 = Vec::new();
        let finish_reason = loop {
            if cancelled() {
                break FinishReason::Cancelled;
            }
            let token = sampler.sample(&context, batch.n_tokens() - 1);
            if vocab.is_eog(token) {
                break FinishReason::Stop;
            }
            piece.clear();
            vocab.token_to_piece_into(token, &mut piece, false, None);
            pending_utf8.extend_from_slice(&piece);
            let text = take_complete_utf8(&mut pending_utf8);
            if !text.is_empty() {
                sink(EngineEvent::Token(TokenEvent {
                    request_id: job.request_id.clone(),
                    text,
                    index: generated,
                }));
            }
            generated += 1;
            if generated >= max_tokens || position + 1 >= n_ctx as i32 {
                break FinishReason::Length;
            }
            batch.clear();
            batch
                .add(token, position, &[0], true)
                .map_err(|e| engine_error("building the token batch", e))?;
            context
                .decode(&mut batch)
                .map_err(|e| engine_error("generating", e))?;
            position += 1;
        };

        let seconds = generation_started.elapsed().as_secs_f64();
        let tokens_per_second = if seconds > 0.0 {
            f64::from(generated) / seconds
        } else {
            0.0
        };
        Ok(done(
            finish_reason,
            prompt_tokens.len() as u32,
            generated,
            prompt_ms,
            tokens_per_second,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_pieces_wait_for_complete_characters() {
        // "é" is C3 A9; "😀" is F0 9F 98 80.
        let mut pending = vec![b'a', 0xC3];
        assert_eq!(take_complete_utf8(&mut pending), "a");
        assert_eq!(pending, vec![0xC3]);
        pending.push(0xA9);
        assert_eq!(take_complete_utf8(&mut pending), "é");
        assert!(pending.is_empty());

        pending.extend_from_slice(&[0xF0, 0x9F]);
        assert_eq!(take_complete_utf8(&mut pending), "");
        pending.extend_from_slice(&[0x98, 0x80, b'!']);
        assert_eq!(take_complete_utf8(&mut pending), "😀!");
    }

    #[test]
    fn invalid_utf8_becomes_replacement_character() {
        let mut pending = vec![b'x', 0xFF, b'y'];
        assert_eq!(take_complete_utf8(&mut pending), "x\u{FFFD}y");
        assert!(pending.is_empty());
    }

    #[test]
    fn chat_options_accept_camel_case_and_defaults() {
        let options: ChatOptions = serde_json::from_str(r#"{"maxTokens": 64}"#).unwrap();
        assert_eq!(options.max_tokens, Some(64));
        assert_eq!(options.temperature, None);
        let empty: ChatOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, ChatOptions::default());
    }
}
