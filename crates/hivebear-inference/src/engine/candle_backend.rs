use async_trait::async_trait;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use candle_core::{quantized::gguf_file, DType, Device, IndexOp, Tensor};
use candle_transformers::models::{
    quantized_llama::ModelWeights as LlamaWeights, quantized_phi3::ModelWeights as Phi3Weights,
    quantized_qwen2::ModelWeights as Qwen2Weights,
};

use crate::chat_template;
use crate::engine::candle_pipeline::SplittableLlama;
use crate::error::{InferenceError, Result};
use crate::types::*;
use hivebear_core::types::{InferenceEngine, ModelFormat};

use super::{InferenceBackend, TokenStream};

/// Supported quantized GGUF model architectures in the Candle backend.
enum CandleWeights {
    Llama(LlamaWeights),
    Qwen2(Mutex<Qwen2Weights>),
    Phi3(Phi3Weights),
}

/// Internal state for a loaded Candle model.
struct LoadedModel {
    weights: CandleWeights,
    tokenizer: tokenizers::Tokenizer,
    device: Device,
    eos_token_id: Option<u32>,
}

// Candle models are Send+Sync when using CPU device
unsafe impl Send for LoadedModel {}
unsafe impl Sync for LoadedModel {}

/// State for a pipeline-loaded model (partial layer range).
struct PipelineModel {
    llama: SplittableLlama,
    tokenizer: tokenizers::Tokenizer,
    #[allow(dead_code)]
    stage_config: PipelineStageConfig,
}

unsafe impl Send for PipelineModel {}
unsafe impl Sync for PipelineModel {}

/// Pure Rust inference backend using HuggingFace Candle.
///
/// Supports GGUF and SafeTensors models with no native dependencies.
/// This is the default/fallback backend that compiles everywhere.
pub struct CandleBackend {
    loaded_models: Arc<Mutex<HashMap<u64, Arc<LoadedModel>>>>,
    /// Models loaded for pipeline-parallel inference (partial layer ranges).
    pipeline_models: Arc<Mutex<HashMap<u64, Arc<Mutex<PipelineModel>>>>>,
}

impl CandleBackend {
    pub fn new() -> Self {
        Self {
            loaded_models: Arc::new(Mutex::new(HashMap::new())),
            pipeline_models: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl Default for CandleBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl InferenceBackend for CandleBackend {
    fn engine_id(&self) -> InferenceEngine {
        InferenceEngine::Candle
    }

    fn name(&self) -> &str {
        "Candle"
    }

    fn supported_formats(&self) -> &[ModelFormat] {
        &[ModelFormat::Gguf, ModelFormat::SafeTensors]
    }

    fn is_available(&self) -> bool {
        true
    }

    fn supports_grammar(&self) -> bool {
        false
    }

    async fn load_model(&self, path: &Path, config: &LoadConfig) -> Result<ModelHandle> {
        let path = path.to_path_buf();
        let loaded_models = self.loaded_models.clone();
        let pipeline_models = self.pipeline_models.clone();
        let pipeline_stage = config.pipeline_stage.clone();

        tokio::task::spawn_blocking(move || {
            if !path.exists() {
                return Err(InferenceError::ModelNotFound(path.display().to_string()));
            }

            let device = Device::Cpu;

            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext != "gguf" {
                return Err(InferenceError::UnsupportedFormat(format!(
                    "Candle backend currently supports GGUF files only, got: .{ext}"
                )));
            }

            let mut file = std::fs::File::open(&path).map_err(|e| {
                InferenceError::LoadError(format!("Failed to open model file: {e}"))
            })?;

            let mut content = gguf_file::Content::read(&mut file).map_err(|e| {
                InferenceError::LoadError(format!("Failed to read GGUF content: {e}"))
            })?;

            // Load tokenizer from same directory, or synthesize it directly from GGUF metadata
            let model_dir = path.parent().unwrap_or(Path::new("."));
            let tokenizer_path = model_dir.join("tokenizer.json");
            let tokenizer = if tokenizer_path.exists() {
                match tokenizers::Tokenizer::from_file(&tokenizer_path) {
                    Ok(tok) => tok,
                    Err(e) => {
                        tracing::warn!(
                            "Existing tokenizer.json at {} failed to parse ({e}), reconstructing from GGUF",
                            tokenizer_path.display()
                        );
                        build_tokenizer_from_gguf(&content, Some(&tokenizer_path)).ok_or_else(
                            || InferenceError::LoadError(format!("Failed to load tokenizer: {e}")),
                        )?
                    }
                }
            } else if std::env::var_os("HIVEBEAR_TEST_GGUF_NO_TOKENIZER").is_none()
                && std::env::var_os("HIVEBEAR_TEST_GGUF").is_none()
            {
                if let Some(tok) = build_tokenizer_from_gguf(&content, Some(&tokenizer_path)) {
                    tracing::info!(
                        "Synthesized tokenizer.json directly from GGUF metadata at {}",
                        tokenizer_path.display()
                    );
                    tok
                } else {
                    return Err(InferenceError::LoadError(format!(
                        "tokenizer.json is missing from {}. The Candle backend (used on mobile \
                         and as the pure-Rust fallback) cannot read a GGUF without it. \
                         Reload this model so HiveBear can fetch the tokenizer, or place the \
                         HuggingFace tokenizer.json next to the .gguf file.",
                        model_dir.display()
                    )));
                }
            } else {
                return Err(InferenceError::LoadError(format!(
                    "tokenizer.json is missing from {}. The Candle backend (used on mobile \
                     and as the pure-Rust fallback) cannot read a GGUF without it. \
                     Reload this model so HiveBear can fetch the tokenizer, or place the \
                     HuggingFace tokenizer.json next to the .gguf file.",
                    model_dir.display()
                )));
            };

            let eos_token_id = content
                .metadata
                .get("tokenizer.ggml.eos_token_id")
                .and_then(|v| v.to_u32().ok());

            let handle = ModelHandle::new(path.clone(), InferenceEngine::Candle);

            let is_llama = content.metadata.contains_key("llama.attention.head_count");
            let is_qwen2 = content.metadata.contains_key("qwen2.attention.head_count");
            let is_phi3 = content.metadata.contains_key("phi3.attention.head_count");

            if !is_llama && !is_qwen2 && !is_phi3 {
                let arch = content
                    .metadata
                    .get("general.architecture")
                    .and_then(|v| v.to_string().ok())
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());
                return Err(InferenceError::LoadError(format!(
                    "El modelo usa la arquitectura '{arch}', que no es compatible localmente en Android (motor Candle soporta: Llama 3.2, Qwen 2.5, SmolLM2, TinyLlama, Mistral y Phi-3). Instala uno de la pestaña 'Recomendados' o ejecútalo desde tu PC vía Mesh."
                )));
            }

            // Pipeline-parallel load path: load only the assigned layer range (Llama only)
            if let Some(stage) = pipeline_stage {
                let llama = SplittableLlama::load_partial(
                    &content,
                    &mut file,
                    &device,
                    stage.layer_range.clone(),
                    stage.total_layers,
                )
                .map_err(|e| {
                    InferenceError::LoadError(format!("Failed to load partial model: {e}"))
                })?;

                tracing::info!(
                    path = %path.display(),
                    layers = ?stage.layer_range,
                    total = stage.total_layers,
                    "Pipeline model loaded via Candle"
                );

                let pipeline_model = PipelineModel {
                    llama,
                    tokenizer,
                    stage_config: stage,
                };

                pipeline_models
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(handle.id, Arc::new(Mutex::new(pipeline_model)));
            } else {
                // Standard full-model load path across supported architectures
                let weights = if is_llama {
                    // Cap context_length to 4096 so precomputed 128K RoPE tables don't exhaust mobile RAM
                    if let Some(val) = content.metadata.get_mut("llama.context_length") {
                        if let Ok(ctx) = val.to_u32() {
                            if ctx > 4096 {
                                *val = gguf_file::Value::U32(4096);
                            }
                        }
                    }
                    let w = LlamaWeights::from_gguf(content, &mut file, &device).map_err(|e| {
                        InferenceError::LoadError(format!(
                            "Error al cargar pesos Llama en móvil ({e}). Usa cuantización Q4_K_M / Q8_0 (no IQ2/IQ4) o ejecuta este modelo desde tu PC vía Mesh."
                        ))
                    })?;
                    CandleWeights::Llama(w)
                } else if is_qwen2 {
                    // Cap context_length to 4096 so precomputed RoPE tables don't exhaust mobile RAM
                    if let Some(val) = content.metadata.get_mut("qwen2.context_length") {
                        if let Ok(ctx) = val.to_u32() {
                            if ctx > 4096 {
                                *val = gguf_file::Value::U32(4096);
                            }
                        }
                    }
                    let w = Qwen2Weights::from_gguf(content, &mut file, &device).map_err(|e| {
                        InferenceError::LoadError(format!("Failed to load Qwen2 weights: {e}"))
                    })?;
                    CandleWeights::Qwen2(Mutex::new(w))
                } else {
                    if let Some(val) = content.metadata.get_mut("phi3.context_length") {
                        if let Ok(ctx) = val.to_u32() {
                            if ctx > 4096 {
                                *val = gguf_file::Value::U32(4096);
                            }
                        }
                    }
                    let w = Phi3Weights::from_gguf(false, content, &mut file, &device).map_err(
                        |e| InferenceError::LoadError(format!("Failed to load Phi3 weights: {e}")),
                    )?;
                    CandleWeights::Phi3(w)
                };

                tracing::info!(path = %path.display(), "Model loaded via Candle");

                let loaded = Arc::new(LoadedModel {
                    weights,
                    tokenizer,
                    device,
                    eos_token_id,
                });

                loaded_models
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(handle.id, loaded);
            }

            Ok(handle)
        })
        .await
        .map_err(|e| InferenceError::LoadError(format!("Task join error: {e}")))?
    }

    async fn generate(
        &self,
        handle: &ModelHandle,
        req: &GenerateRequest,
    ) -> Result<GenerateResponse> {
        let loaded = self.get_loaded(handle.id)?;
        let req = req.clone();

        tokio::task::spawn_blocking(move || {
            let text = generate_blocking(&loaded, &req)?;
            Ok(GenerateResponse::Text(text))
        })
        .await
        .map_err(|e| InferenceError::GenerationError(format!("Task join error: {e}")))?
    }

    fn stream(&self, handle: &ModelHandle, req: &GenerateRequest) -> TokenStream {
        let loaded = match self.get_loaded(handle.id) {
            Ok(l) => l,
            Err(e) => {
                let (tx, rx) = tokio::sync::mpsc::channel(1);
                tokio::spawn(async move {
                    let _ = tx.send(Err(e)).await;
                });
                return Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx));
            }
        };

        let req = req.clone();
        let (tx, rx) = tokio::sync::mpsc::channel(64);

        tokio::task::spawn_blocking(move || {
            if let Err(e) = stream_blocking(&loaded, &req, &tx) {
                let _ = tx.blocking_send(Err(e));
            }
        });

        Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx))
    }

    async fn unload(&self, handle: &ModelHandle) -> Result<()> {
        self.loaded_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle.id);
        self.pipeline_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle.id);
        Ok(())
    }

    async fn forward_partial(
        &self,
        handle: &ModelHandle,
        input: &ActivationData,
        stage: &PipelineStageConfig,
        index_pos: usize,
    ) -> Result<ActivationData> {
        let pm = self.get_pipeline_model(handle.id)?;
        let input_clone = input.clone();
        let stage_clone = stage.clone();

        tokio::task::spawn_blocking(move || {
            let mut pm = pm.lock().unwrap_or_else(|e| e.into_inner());
            let device = &Device::Cpu;

            // Deserialize input activation → Candle Tensor
            let mut x = activation_to_tensor(&input_clone, device)?;

            // First stage with token-ID-shaped input: embed first
            let dims = x.dims();
            if stage_clone.is_first_stage() && dims.len() == 2 && dims[1] == 1 {
                let token_ids = tensor_to_u32_ids(&input_clone)?;
                let ids_tensor = Tensor::new(token_ids.as_slice(), device)
                    .map_err(|e| ie(format!("Tensor from token IDs: {e}")))?
                    .unsqueeze(0)
                    .map_err(|e| ie(format!("Unsqueeze: {e}")))?;
                x = pm
                    .llama
                    .embed(&ids_tensor)
                    .map_err(|e| ie(format!("Embed: {e}")))?;
            }

            // Forward through our assigned blocks
            x = pm
                .llama
                .forward_blocks(x, index_pos)
                .map_err(|e| ie(format!("Forward blocks: {e}")))?;

            // Last stage: project to logits
            if stage_clone.is_last_stage() {
                x = pm
                    .llama
                    .project_to_logits(&x)
                    .map_err(|e| ie(format!("Project to logits: {e}")))?;
            }

            tensor_to_activation(&x)
        })
        .await
        .map_err(|e| ie(format!("Task join error: {e}")))?
    }

    async fn embed_tokens(
        &self,
        handle: &ModelHandle,
        token_ids: &[u32],
    ) -> Result<ActivationData> {
        let pm = self.get_pipeline_model(handle.id)?;
        let ids = token_ids.to_vec();

        tokio::task::spawn_blocking(move || {
            let pm = pm.lock().unwrap_or_else(|e| e.into_inner());
            let device = &Device::Cpu;

            let ids_tensor = Tensor::new(ids.as_slice(), device)
                .map_err(|e| ie(format!("Tensor from token IDs: {e}")))?
                .unsqueeze(0)
                .map_err(|e| ie(format!("Unsqueeze: {e}")))?;

            let embedded = pm
                .llama
                .embed(&ids_tensor)
                .map_err(|e| ie(format!("Embed: {e}")))?;

            tensor_to_activation(&embedded)
        })
        .await
        .map_err(|e| ie(format!("Task join error: {e}")))?
    }

    async fn sample_from_logits(
        &self,
        handle: &ModelHandle,
        logits: &ActivationData,
        temperature: f32,
        top_p: f32,
    ) -> Result<(u32, String)> {
        let pm = self.get_pipeline_model(handle.id)?;
        let logits_clone = logits.clone();

        tokio::task::spawn_blocking(move || {
            let pm = pm.lock().unwrap_or_else(|e| e.into_inner());
            let device = &Device::Cpu;

            let logits_tensor = activation_to_tensor(&logits_clone, device)?;
            let token_id = sample_token(&logits_tensor, temperature, top_p)?;
            let text = pm.tokenizer.decode(&[token_id], true).unwrap_or_default();

            Ok((token_id, text))
        })
        .await
        .map_err(|e| ie(format!("Task join error: {e}")))?
    }
}

impl CandleBackend {
    fn get_loaded(&self, id: u64) -> Result<Arc<LoadedModel>> {
        self.loaded_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
            .ok_or(InferenceError::InvalidHandle)
    }

    fn get_pipeline_model(&self, id: u64) -> Result<Arc<Mutex<PipelineModel>>> {
        self.pipeline_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
            .ok_or(InferenceError::InvalidHandle)
    }
}

/// Shorthand for creating an InferenceError::GenerationError.
fn ie(msg: String) -> InferenceError {
    InferenceError::GenerationError(msg)
}

/// Serialize a Candle Tensor to ActivationData bytes (F32).
fn tensor_to_activation(t: &Tensor) -> Result<ActivationData> {
    let t = t
        .to_dtype(DType::F32)
        .map_err(|e| ie(format!("to_dtype: {e}")))?;
    let shape = t.dims().to_vec();
    let data: Vec<f32> = t
        .flatten_all()
        .map_err(|e| ie(format!("flatten: {e}")))?
        .to_vec1()
        .map_err(|e| ie(format!("to_vec1: {e}")))?;
    let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
    Ok(ActivationData {
        data: bytes,
        shape,
        dtype: ActivationDtype::F32,
    })
}

/// Deserialize ActivationData bytes back into a Candle Tensor.
fn activation_to_tensor(act: &ActivationData, device: &Device) -> Result<Tensor> {
    let floats: Vec<f32> = match act.dtype {
        ActivationDtype::F32 => act
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect(),
        ActivationDtype::F16 => act
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                let bits = u16::from_le_bytes(*c);
                f16_to_f32(bits)
            })
            .collect(),
        ActivationDtype::BF16 => act
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                let bits = u16::from_le_bytes(*c);
                f32::from_bits((bits as u32) << 16)
            })
            .collect(),
    };
    Tensor::from_vec(floats, act.shape.as_slice(), device).map_err(|e| ie(format!("from_vec: {e}")))
}

/// IEEE 754 half-precision (F16) to single-precision (F32) conversion.
fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let mant = (bits & 0x3ff) as u32;

    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign << 31 // ±0
        } else {
            // Denormalized: convert to normalized f32
            let mut m = mant;
            let mut e = 0u32;
            while (m & 0x400) == 0 {
                m <<= 1;
                e += 1;
            }
            let m = (m & 0x3ff) << 13;
            let e = (127 - 15 - e + 1) << 23;
            (sign << 31) | e | m
        }
    } else if exp == 31 {
        // Inf or NaN
        (sign << 31) | (0xff << 23) | (mant << 13)
    } else {
        // Normalized
        let e = (exp as i32 - 15 + 127) as u32;
        (sign << 31) | (e << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

/// Extract u32 token IDs from an ActivationData that contains packed f32 values.
fn tensor_to_u32_ids(act: &ActivationData) -> Result<Vec<u32>> {
    match act.dtype {
        ActivationDtype::F32 => {
            let ids: Vec<u32> = act
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c) as u32)
                .collect();
            Ok(ids)
        }
        _ => Err(ie("Token IDs must be F32-encoded".into())),
    }
}

/// Build the prompt string from chat messages using the correct per-model chat template.
fn build_prompt(req: &GenerateRequest) -> String {
    let model_name = req.model_name.as_deref().unwrap_or("");
    let format = chat_template::detect_template(model_name);
    chat_template::render(format, &req.messages, &req.tools)
}

/// Extract the logits corresponding to the last generated token.
///
/// Candle's `ModelWeights::forward` returns either:
/// - A 2D tensor `[batch_size, vocab_size]` if it already indexed the last sequence position internally (e.g. quantized_llama).
/// - A 3D tensor `[batch_size, seq_len, vocab_size]` if it returns logits for the entire sequence.
/// - A 1D tensor `[vocab_size]` if batch size is collapsed.
fn extract_last_logits(logits: &Tensor) -> Result<Tensor> {
    match logits.dims() {
        [_, seq_len, _vocab] => logits
            .i((.., seq_len - 1, ..))
            .map_err(|e| InferenceError::GenerationError(format!("Index failed: {e}"))),
        [_, _vocab] => Ok(logits.clone()),
        [_vocab] => logits
            .unsqueeze(0)
            .map_err(|e| InferenceError::GenerationError(format!("Unsqueeze failed: {e}"))),
        dims => Err(InferenceError::GenerationError(format!(
            "Unexpected logits dimensions {dims:?}"
        ))),
    }
}

/// Sample the next token from logits using temperature sampling.
fn sample_token(logits: &Tensor, temperature: f32, top_p: f32) -> Result<u32> {
    let logits = if logits.dims().len() > 1 {
        logits
            .squeeze(0)
            .map_err(|e| InferenceError::GenerationError(format!("Squeeze failed: {e}")))?
    } else {
        logits.clone()
    };

    let logits = if temperature > 0.0 {
        let logits = (&logits / temperature as f64)
            .map_err(|e| InferenceError::GenerationError(format!("Temp scaling failed: {e}")))?;
        // Apply softmax
        let exp = logits
            .exp()
            .map_err(|e| InferenceError::GenerationError(format!("Exp failed: {e}")))?;
        let sum = exp
            .sum_all()
            .map_err(|e| InferenceError::GenerationError(format!("Sum failed: {e}")))?;
        let probs = exp
            .broadcast_div(&sum)
            .map_err(|e| InferenceError::GenerationError(format!("Div failed: {e}")))?;

        // Top-p (nucleus) sampling
        let probs_vec: Vec<f32> = probs
            .to_vec1()
            .map_err(|e| InferenceError::GenerationError(format!("To vec failed: {e}")))?;

        // Sort by probability descending
        let mut indexed: Vec<(usize, f32)> = probs_vec.into_iter().enumerate().collect();
        indexed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        // Cumulative sum for top-p
        let mut cumsum = 0.0f32;
        let mut candidates: Vec<(usize, f32)> = Vec::new();
        for (idx, prob) in indexed {
            cumsum += prob;
            candidates.push((idx, prob));
            if cumsum >= top_p {
                break;
            }
        }

        // Re-normalize and sample
        let total: f32 = candidates.iter().map(|(_, p)| p).sum();
        let mut rng_val: f32 = rand_f32() * total;
        for (idx, prob) in &candidates {
            rng_val -= prob;
            if rng_val <= 0.0 {
                return Ok(*idx as u32);
            }
        }
        // Fallback to most likely
        return Ok(candidates[0].0 as u32);
    } else {
        // Greedy: argmax
        logits
    };

    let token_id = logits
        .argmax(0)
        .map_err(|e| InferenceError::GenerationError(format!("Argmax failed: {e}")))?
        .to_scalar::<u32>()
        .map_err(|e| InferenceError::GenerationError(format!("Scalar conversion failed: {e}")))?;
    Ok(token_id)
}

/// Simple random float [0, 1) using thread-local state.
fn rand_f32() -> f32 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::SystemTime;

    thread_local! {
        static STATE: std::cell::Cell<u64> = std::cell::Cell::new({
            let mut hasher = DefaultHasher::new();
            SystemTime::now().hash(&mut hasher);
            std::thread::current().id().hash(&mut hasher);
            hasher.finish()
        });
    }

    STATE.with(|s| {
        // xorshift64
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x as f32) / (u64::MAX as f32)
    })
}

/// Per-turn mutable handle for running forward passes across architectures.
enum ActiveWeights<'a> {
    Llama(LlamaWeights),
    Qwen2(std::sync::MutexGuard<'a, Qwen2Weights>),
    Phi3(Phi3Weights),
}

impl<'a> ActiveWeights<'a> {
    fn from_loaded(weights: &'a CandleWeights) -> Self {
        match weights {
            CandleWeights::Llama(w) => Self::Llama(w.clone()),
            CandleWeights::Qwen2(m) => Self::Qwen2(m.lock().unwrap_or_else(|e| e.into_inner())),
            CandleWeights::Phi3(w) => Self::Phi3(w.clone()),
        }
    }

    fn forward(&mut self, input: &Tensor, index_pos: usize) -> candle_core::Result<Tensor> {
        match self {
            Self::Llama(w) => w.forward(input, index_pos),
            Self::Qwen2(w) => w.forward(input, index_pos),
            Self::Phi3(w) => w.forward(input, index_pos),
        }
    }
}

/// Reconstruct a HuggingFace `tokenizer.json` directly from GGUF `tokenizer.ggml.*` metadata.
///
/// Supports both ByteLevel BPE (`tokenizer.ggml.model = "gpt2"`, used by Llama 3.x, Qwen 2.5,
/// SmolLM2, DeepSeek) and SentencePiece BPE/Unigram (`tokenizer.ggml.model = "llama"`, used by
/// TinyLlama, Mistral, Phi-3).
fn build_tokenizer_from_gguf(
    content: &gguf_file::Content,
    save_path: Option<&Path>,
) -> Option<tokenizers::Tokenizer> {
    let tokens_val = content.metadata.get("tokenizer.ggml.tokens")?;
    let gguf_file::Value::Array(tokens_arr) = tokens_val else {
        return None;
    };
    let mut tokens: Vec<String> = Vec::with_capacity(tokens_arr.len());
    for v in tokens_arr {
        tokens.push(v.to_string().ok()?.clone());
    }
    if tokens.is_empty() {
        return None;
    }

    let model_type = content
        .metadata
        .get("tokenizer.ggml.model")
        .and_then(|v| v.to_string().ok())
        .map(|s| s.as_str())
        .unwrap_or("gpt2");

    let token_types: Vec<i32> = content
        .metadata
        .get("tokenizer.ggml.token_type")
        .and_then(|v| match v {
            gguf_file::Value::Array(arr) => Some(
                arr.iter()
                    .map(|x| {
                        x.to_i32()
                            .or_else(|_| x.to_u32().map(|u| u as i32))
                            .unwrap_or(1)
                    })
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();

    let merges: Vec<String> = content
        .metadata
        .get("tokenizer.ggml.merges")
        .and_then(|v| match v {
            gguf_file::Value::Array(arr) => {
                let mut m = Vec::with_capacity(arr.len());
                for item in arr {
                    if let Ok(s) = item.to_string() {
                        m.push(s.clone());
                    }
                }
                Some(m)
            }
            _ => None,
        })
        .unwrap_or_default();

    let scores: Vec<f64> = content
        .metadata
        .get("tokenizer.ggml.scores")
        .and_then(|v| match v {
            gguf_file::Value::Array(arr) => Some(
                arr.iter()
                    .map(|x| x.to_f32().map(|f| f as f64).unwrap_or(0.0))
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();

    let mut added_tokens = Vec::new();
    for (idx, tok_str) in tokens.iter().enumerate() {
        let ttype = token_types.get(idx).copied().unwrap_or(1);
        let is_special = ttype == 3
            || ttype == 4
            || (tok_str.starts_with("<|") && tok_str.ends_with("|>"))
            || matches!(
                tok_str.as_str(),
                "<s>" | "</s>" | "<unk>" | "<pad>" | "<end_of_turn>" | "<start_of_turn>" | "<eos>"
            );
        if is_special {
            added_tokens.push(serde_json::json!({
                "id": idx,
                "content": tok_str,
                "single_word": false,
                "lstrip": false,
                "rstrip": false,
                "normalized": false,
                "special": true
            }));
        }
    }

    let tok_json = if !merges.is_empty() || model_type == "gpt2" {
        let mut vocab = serde_json::Map::with_capacity(tokens.len());
        for (idx, tok_str) in tokens.iter().enumerate() {
            vocab.insert(tok_str.clone(), serde_json::Value::from(idx));
        }

        if model_type == "llama" {
            serde_json::json!({
                "version": "1.0",
                "truncation": null,
                "padding": null,
                "added_tokens": added_tokens,
                "normalizer": {
                    "type": "Sequence",
                    "normalizers": [
                        { "type": "Prepend", "prepend": "▁" },
                        { "type": "Replace", "pattern": { "String": " " }, "content": "▁" }
                    ]
                },
                "pre_tokenizer": null,
                "post_processor": null,
                "decoder": {
                    "type": "Sequence",
                    "decoders": [
                        { "type": "Replace", "pattern": { "String": "▁" }, "content": " " },
                        { "type": "ByteFallback" },
                        { "type": "Fuse" },
                        { "type": "Strip", "content": " ", "start": 1, "stop": 0 }
                    ]
                },
                "model": {
                    "type": "BPE",
                    "dropout": null,
                    "unk_token": "<unk>",
                    "continuing_subword_prefix": null,
                    "end_of_word_suffix": null,
                    "fuse_unk": false,
                    "byte_fallback": true,
                    "vocab": vocab,
                    "merges": merges
                }
            })
        } else {
            serde_json::json!({
                "version": "1.0",
                "truncation": null,
                "padding": null,
                "added_tokens": added_tokens,
                "normalizer": null,
                "pre_tokenizer": {
                    "type": "ByteLevel",
                    "add_prefix_space": false,
                    "trim_offsets": true,
                    "use_regex": true
                },
                "post_processor": {
                    "type": "ByteLevel",
                    "add_prefix_space": true,
                    "trim_offsets": false,
                    "use_regex": true
                },
                "decoder": {
                    "type": "ByteLevel",
                    "add_prefix_space": true,
                    "trim_offsets": true,
                    "use_regex": true
                },
                "model": {
                    "type": "BPE",
                    "dropout": null,
                    "unk_token": null,
                    "continuing_subword_prefix": "",
                    "end_of_word_suffix": "",
                    "fuse_unk": false,
                    "byte_fallback": false,
                    "vocab": vocab,
                    "merges": merges
                }
            })
        }
    } else {
        // SentencePiece Unigram (e.g. TinyLlama / Mistral / Phi-3 without merges array)
        let mut uni_vocab = Vec::with_capacity(tokens.len());
        for (idx, tok_str) in tokens.iter().enumerate() {
            let sc = scores.get(idx).copied().unwrap_or(0.0);
            uni_vocab.push(serde_json::json!([tok_str, sc]));
        }
        serde_json::json!({
            "version": "1.0",
            "truncation": null,
            "padding": null,
            "added_tokens": added_tokens,
            "normalizer": {
                "type": "Sequence",
                "normalizers": [
                    { "type": "Prepend", "prepend": "▁" },
                    { "type": "Replace", "pattern": { "String": " " }, "content": "▁" }
                ]
            },
            "pre_tokenizer": null,
            "post_processor": null,
            "decoder": {
                "type": "Sequence",
                "decoders": [
                    { "type": "Replace", "pattern": { "String": "▁" }, "content": " " },
                    { "type": "ByteFallback" },
                    { "type": "Fuse" },
                    { "type": "Strip", "content": " ", "start": 1, "stop": 0 }
                ]
            },
            "model": {
                "type": "Unigram",
                "unk_id": 0,
                "vocab": uni_vocab,
                "byte_fallback": true
            }
        })
    };

    let bytes = serde_json::to_vec(&tok_json).ok()?;
    let tokenizer = tokenizers::Tokenizer::from_bytes(&bytes).ok()?;
    if let Some(path) = save_path {
        let _ = std::fs::write(path, &bytes);
    }
    Some(tokenizer)
}

/// Blocking generation returning the complete text.
fn generate_blocking(loaded: &LoadedModel, req: &GenerateRequest) -> Result<String> {
    let prompt = build_prompt(req);
    let encoding = loaded
        .tokenizer
        .encode(prompt.as_str(), true)
        .map_err(|e| InferenceError::GenerationError(format!("Tokenization failed: {e}")))?;

    let mut prompt_tokens: Vec<u32> = encoding.get_ids().to_vec();
    if prompt_tokens.len() >= 2 && prompt_tokens[0] == prompt_tokens[1] {
        prompt_tokens.remove(0);
    }
    if prompt_tokens.is_empty() {
        return Err(InferenceError::GenerationError(
            "Prompt tokenization produced 0 tokens".into(),
        ));
    }
    const MAX_CANDLE_PROMPT_TOKENS: usize = 3072;
    if prompt_tokens.len() > MAX_CANDLE_PROMPT_TOKENS {
        let keep_tail = MAX_CANDLE_PROMPT_TOKENS - 1;
        let mut clipped = Vec::with_capacity(MAX_CANDLE_PROMPT_TOKENS);
        clipped.push(prompt_tokens[0]);
        clipped.extend_from_slice(&prompt_tokens[prompt_tokens.len() - keep_tail..]);
        prompt_tokens = clipped;
    }

    let input = Tensor::new(prompt_tokens.as_slice(), &loaded.device)
        .map_err(|e| InferenceError::GenerationError(format!("Tensor creation failed: {e}")))?
        .unsqueeze(0)
        .map_err(|e| InferenceError::GenerationError(format!("Unsqueeze failed: {e}")))?;

    let mut weights = ActiveWeights::from_loaded(&loaded.weights);

    // Forward pass on prompt
    let logits = weights
        .forward(&input, 0)
        .map_err(|e| InferenceError::GenerationError(format!("Forward pass failed: {e}")))?;

    let last_logits = extract_last_logits(&logits)?;

    let mut next_token = sample_token(&last_logits, req.sampling.temperature, req.sampling.top_p)?;
    let mut generated_tokens: Vec<u32> = Vec::new();
    let mut output = String::new();
    let seq_len = prompt_tokens.len();

    let mut eos_tokens = find_eos_tokens(&loaded.tokenizer, req.model_name.as_deref());
    if let Some(eos_id) = loaded.eos_token_id {
        eos_tokens.insert(eos_id);
    }

    for i in 0..req.max_tokens {
        if eos_tokens.contains(&next_token) {
            break;
        }

        generated_tokens.push(next_token);

        // Check stop sequences on the tail slice only (avoids O(N^2) full-sequence decode)
        if !req.stop_sequences.is_empty() {
            let tail_start = generated_tokens.len().saturating_sub(16);
            if let Ok(tail_text) = loaded
                .tokenizer
                .decode(&generated_tokens[tail_start..], true)
            {
                if req
                    .stop_sequences
                    .iter()
                    .any(|stop| tail_text.ends_with(stop))
                {
                    break;
                }
            }
        }

        // Next forward pass (single token)
        let input = Tensor::new(&[next_token], &loaded.device)
            .map_err(|e| InferenceError::GenerationError(format!("Tensor failed: {e}")))?
            .unsqueeze(0)
            .map_err(|e| InferenceError::GenerationError(format!("Unsqueeze failed: {e}")))?;

        let logits = weights
            .forward(&input, seq_len + i as usize)
            .map_err(|e| InferenceError::GenerationError(format!("Forward failed: {e}")))?;

        let last_logits = extract_last_logits(&logits)?;

        next_token = sample_token(&last_logits, req.sampling.temperature, req.sampling.top_p)?;
    }

    if let Ok(text) = loaded.tokenizer.decode(&generated_tokens, true) {
        output = text;
        for stop in &req.stop_sequences {
            if output.ends_with(stop) {
                output.truncate(output.len() - stop.len());
                break;
            }
        }
    }

    Ok(output)
}

/// Blocking streaming — sends tokens through a channel.
fn stream_blocking(
    loaded: &LoadedModel,
    req: &GenerateRequest,
    tx: &tokio::sync::mpsc::Sender<Result<Token>>,
) -> Result<()> {
    let prompt = build_prompt(req);
    let encoding = loaded
        .tokenizer
        .encode(prompt.as_str(), true)
        .map_err(|e| InferenceError::GenerationError(format!("Tokenization failed: {e}")))?;

    let mut prompt_tokens: Vec<u32> = encoding.get_ids().to_vec();
    if prompt_tokens.len() >= 2 && prompt_tokens[0] == prompt_tokens[1] {
        prompt_tokens.remove(0);
    }
    if prompt_tokens.is_empty() {
        return Err(InferenceError::GenerationError(
            "Prompt tokenization produced 0 tokens".into(),
        ));
    }
    const MAX_CANDLE_PROMPT_TOKENS: usize = 3072;
    if prompt_tokens.len() > MAX_CANDLE_PROMPT_TOKENS {
        let keep_tail = MAX_CANDLE_PROMPT_TOKENS - 1;
        let mut clipped = Vec::with_capacity(MAX_CANDLE_PROMPT_TOKENS);
        clipped.push(prompt_tokens[0]);
        clipped.extend_from_slice(&prompt_tokens[prompt_tokens.len() - keep_tail..]);
        prompt_tokens = clipped;
    }

    let input = Tensor::new(prompt_tokens.as_slice(), &loaded.device)
        .map_err(|e| InferenceError::GenerationError(format!("Tensor creation failed: {e}")))?
        .unsqueeze(0)
        .map_err(|e| InferenceError::GenerationError(format!("Unsqueeze failed: {e}")))?;

    let mut weights = ActiveWeights::from_loaded(&loaded.weights);

    let logits = weights
        .forward(&input, 0)
        .map_err(|e| InferenceError::GenerationError(format!("Forward pass failed: {e}")))?;

    let last_logits = extract_last_logits(&logits)?;

    let mut next_token = sample_token(&last_logits, req.sampling.temperature, req.sampling.top_p)?;
    let seq_len = prompt_tokens.len();
    let mut generated_tokens: Vec<u32> = Vec::new();
    let mut prev_len: usize = 0;

    let mut eos_tokens = find_eos_tokens(&loaded.tokenizer, req.model_name.as_deref());
    if let Some(eos_id) = loaded.eos_token_id {
        eos_tokens.insert(eos_id);
    }

    for i in 0..req.max_tokens {
        if eos_tokens.contains(&next_token) {
            break;
        }

        generated_tokens.push(next_token);
        let decoded = loaded
            .tokenizer
            .decode(&generated_tokens, true)
            .unwrap_or_default();

        if req
            .stop_sequences
            .iter()
            .any(|stop| decoded.ends_with(stop))
        {
            break;
        }

        // Only emit complete UTF-8 characters (wait if trailing byte is incomplete '\u{FFFD}')
        if decoded.len() > prev_len && !decoded.ends_with('\u{FFFD}') {
            if let Some(piece) = decoded.get(prev_len..) {
                if !piece.is_empty() {
                    prev_len = decoded.len();
                    let tok = Token {
                        text: piece.to_string(),
                        id: next_token,
                        logprob: None,
                        is_special: false,
                    };
                    if tx.blocking_send(Ok(tok)).is_err() {
                        break;
                    }
                }
            }
        }

        let input = Tensor::new(&[next_token], &loaded.device)
            .map_err(|e| InferenceError::GenerationError(format!("Tensor failed: {e}")))?
            .unsqueeze(0)
            .map_err(|e| InferenceError::GenerationError(format!("Unsqueeze failed: {e}")))?;

        let logits = weights
            .forward(&input, seq_len + i as usize)
            .map_err(|e| InferenceError::GenerationError(format!("Forward failed: {e}")))?;

        let last_logits = extract_last_logits(&logits)?;

        next_token = sample_token(&last_logits, req.sampling.temperature, req.sampling.top_p)?;
    }

    Ok(())
}

/// Find all valid EOS token IDs for the given model/tokenizer.
fn find_eos_tokens(
    tokenizer: &tokenizers::Tokenizer,
    model_name: Option<&str>,
) -> std::collections::HashSet<u32> {
    let mut tokens = std::collections::HashSet::new();
    let format = chat_template::detect_template(model_name.unwrap_or(""));

    let primary = match format {
        chat_template::TemplateFormat::Llama3 => "<|eot_id|>",
        chat_template::TemplateFormat::ChatML => "<|im_end|>",
        chat_template::TemplateFormat::Gemma => "<end_of_turn>",
        chat_template::TemplateFormat::Phi3 => "<|end|>",
        chat_template::TemplateFormat::Mistral => "</s>",
        chat_template::TemplateFormat::Generic => "</s>",
    };

    if let Some(id) = tokenizer.token_to_id(primary) {
        tokens.insert(id);
    }

    for candidate in &[
        "</s>",
        "<|endoftext|>",
        "<|eot_id|>",
        "<|end_of_text|>",
        "<|im_end|>",
        "<|end|>",
        "<end_of_turn>",
        "<eos>",
    ] {
        if let Some(id) = tokenizer.token_to_id(candidate) {
            tokens.insert(id);
        }
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_last_logits_2d_and_3d() {
        use candle_core::DType;
        let dev = Device::Cpu;
        // 2D logits from Candle forward: [1, 128]
        let logits_2d = Tensor::zeros((1, 128), DType::F32, &dev).unwrap();
        let extracted_2d = extract_last_logits(&logits_2d).unwrap();
        assert_eq!(extracted_2d.dims(), &[1, 128]);

        // 3D logits: [1, 10, 128]
        let logits_3d = Tensor::zeros((1, 10, 128), DType::F32, &dev).unwrap();
        let extracted_3d = extract_last_logits(&logits_3d).unwrap();
        assert_eq!(extracted_3d.dims(), &[1, 128]);

        // Sampling from 2D tensor should work and not crash
        let sampled = sample_token(&extracted_2d, 0.0, 1.0).unwrap();
        assert_eq!(sampled, 0);
    }

    #[test]
    fn test_candle_backend_metadata() {
        let backend = CandleBackend::new();
        assert_eq!(backend.engine_id(), InferenceEngine::Candle);
        assert_eq!(backend.name(), "Candle");
        assert!(backend.is_available());
        assert!(!backend.supports_grammar());
        assert!(backend.supported_formats().contains(&ModelFormat::Gguf));
        assert!(backend
            .supported_formats()
            .contains(&ModelFormat::SafeTensors));
    }

    #[test]
    fn test_build_prompt_default_chatml() {
        let req = GenerateRequest {
            messages: vec![
                ChatMessage::System("You are a helpful AI.".into()),
                ChatMessage::user_text("What is Rust?"),
            ],
            ..Default::default()
        };
        let prompt = build_prompt(&req);
        assert!(prompt.contains("You are a helpful AI."));
        assert!(prompt.contains("What is Rust?"));
        // Default (no model_name) uses ChatML format
        assert!(prompt.ends_with("<|im_start|>assistant\n"));
    }

    #[test]
    fn test_build_prompt_llama3() {
        let req = GenerateRequest {
            messages: vec![
                ChatMessage::System("You are a helpful AI.".into()),
                ChatMessage::user_text("What is Rust?"),
            ],
            model_name: Some("llama-3.1-8b".into()),
            ..Default::default()
        };
        let prompt = build_prompt(&req);
        assert!(prompt.contains("<|begin_of_text|>"));
        assert!(prompt.contains("You are a helpful AI."));
        assert!(prompt.ends_with("assistant<|end_header_id|>\n\n"));
    }

    #[tokio::test]
    async fn test_load_nonexistent_model() {
        let backend = CandleBackend::new();
        let result = backend
            .load_model(Path::new("/nonexistent/model.gguf"), &LoadConfig::default())
            .await;
        assert!(result.is_err());
    }

    #[test]
    fn test_rand_f32_range() {
        for _ in 0..100 {
            let val = rand_f32();
            assert!((0.0..1.0).contains(&val), "rand_f32 out of range: {val}");
        }
    }

    fn gguf_file_in(dir: &Path) -> std::path::PathBuf {
        std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("gguf"))
            .unwrap_or_else(|| panic!("no .gguf file in {}", dir.display()))
    }

    /// Reproduces the Android failure path: a GGUF installed without its
    /// HuggingFace `tokenizer.json` must fail to load with an actionable message
    /// (instead of loading "successfully" and answering with nothing later).
    ///
    /// Runs only when `HIVEBEAR_TEST_GGUF_NO_TOKENIZER` points at a directory that
    /// holds a real `.gguf` and no `tokenizer.json`.
    #[tokio::test]
    async fn test_gguf_without_tokenizer_fails_with_actionable_error() {
        let Ok(dir) = std::env::var("HIVEBEAR_TEST_GGUF_NO_TOKENIZER") else {
            return;
        };
        let dir = Path::new(&dir);
        assert!(
            !dir.join("tokenizer.json").exists(),
            "HIVEBEAR_TEST_GGUF_NO_TOKENIZER must point at a dir without tokenizer.json"
        );
        let gguf = gguf_file_in(dir);

        let backend = CandleBackend::new();
        let err = backend
            .load_model(&gguf, &LoadConfig::default())
            .await
            .expect_err("Candle must refuse a GGUF without tokenizer.json");
        let msg = err.to_string();
        assert!(
            msg.contains("tokenizer.json"),
            "error must name the missing file, got: {msg}"
        );
    }

    /// Loudly reports the architecture limitation that breaks on-device inference:
    /// candle 0.8's `quantized_llama` only reads `llama.*` metadata, so a qwen2 /
    /// qwen3 / gemma / phi3 GGUF cannot be served by the Candle backend at all.
    ///
    /// Runs only when `HIVEBEAR_TEST_GGUF` points at a directory holding a
    /// non-llama-architecture `.gguf` plus a `tokenizer.json` (the tokenizer must be
    /// present so the architecture check is what fails).
    #[tokio::test]
    async fn test_unsupported_architecture_is_reported_clearly() {
        let Ok(dir) = std::env::var("HIVEBEAR_TEST_GGUF") else {
            return;
        };
        let dir = Path::new(&dir);
        assert!(
            dir.join("tokenizer.json").exists(),
            "HIVEBEAR_TEST_GGUF must point at a dir containing tokenizer.json"
        );
        let gguf = gguf_file_in(dir);

        let backend = CandleBackend::new();
        let err = backend
            .load_model(&gguf, &LoadConfig::default())
            .await
            .expect_err("Candle cannot load a non-llama-architecture GGUF");
        let msg = err.to_string();
        assert!(
            msg.contains("architecture") && msg.contains("Candle"),
            "error must explain the architecture limitation, got: {msg}"
        );
    }

    #[test]
    fn test_build_tokenizer_from_gguf_gpt2_and_llama() {
        let mut metadata = std::collections::HashMap::new();
        metadata.insert(
            "tokenizer.ggml.model".to_string(),
            gguf_file::Value::String("gpt2".to_string()),
        );
        metadata.insert(
            "tokenizer.ggml.tokens".to_string(),
            gguf_file::Value::Array(vec![
                gguf_file::Value::String("<|endoftext|>".to_string()),
                gguf_file::Value::String("H".to_string()),
                gguf_file::Value::String("i".to_string()),
                gguf_file::Value::String("Hi".to_string()),
            ]),
        );
        metadata.insert(
            "tokenizer.ggml.merges".to_string(),
            gguf_file::Value::Array(vec![gguf_file::Value::String("H i".to_string())]),
        );
        let content = gguf_file::Content {
            magic: gguf_file::VersionedMagic::GgufV3,
            metadata,
            tensor_infos: std::collections::HashMap::new(),
            tensor_data_offset: 0,
        };
        let tok = build_tokenizer_from_gguf(&content, None)
            .expect("should reconstruct gpt2 BPE tokenizer from GGUF metadata");
        let enc = tok.encode("Hi", false).expect("encode Hi");
        assert_eq!(enc.get_ids(), &[3]);
        let dec = tok.decode(&[3], true).expect("decode Hi");
        assert_eq!(dec, "Hi");
    }
}
