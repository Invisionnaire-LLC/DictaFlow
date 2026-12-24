pub mod lmstudio;
pub mod ollama;
pub mod prompt;
pub mod rules;
mod status;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use parking_lot::{Mutex, RwLock};
use reqwest::blocking::{Client, Response};
use serde::{de::DeserializeOwned, Serialize};

use self::lmstudio::{LmStudioCleaner, DEFAULT_BASE_URL as LMSTUDIO_DEFAULT_BASE_URL};
use self::ollama::OllamaCleaner;
pub use self::status::CleanupStatus;
use self::status::{explain, server_error_message, CleanupError, Failure, Health};

/// A model offered by a cleanup backend. `size` is 0 when the backend doesn't
/// report it (LM Studio's `/v1/models` has no size field).
#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub name: String,
    pub size: u64,
}

/// Warmup may have to load the model from disk, which takes far longer than the
/// per-dictation budget.
const WARMUP_TIMEOUT: Duration = Duration::from_secs(60);

/// A local LLM that polishes text. Ollama and LM Studio play the same role and
/// differ only in wire protocol.
pub trait Cleaner: Send + Sync {
    /// One cleanup request. `timeout` overrides the client's default (the
    /// dictation latency budget).
    fn request(&self, raw: &str, timeout: Option<Duration>) -> Result<String>;
    fn model(&self) -> String;
    fn set_model(&self, model: String);
    fn list_models(&self) -> Result<Vec<ModelInfo>>;

    fn clean(&self, raw: &str) -> Result<String> {
        self.request(raw, None)
    }

    /// Fire a cheap request so the model is loaded before the first dictation.
    fn warmup(&self) -> Result<()> {
        self.request("hello", Some(WARMUP_TIMEOUT)).map(|_| ())
    }
}

fn http_client(timeout: Duration) -> Client {
    Client::builder()
        .timeout(timeout)
        .build()
        .expect("reqwest client")
}

/// POST `body` as JSON and decode the JSON reply.
fn post_json<B: Serialize, R: DeserializeOwned>(
    client: &Client,
    url: &str,
    body: &B,
    timeout: Option<Duration>,
    label: &str,
) -> Result<R> {
    let mut req = client.post(url).json(body);
    if let Some(t) = timeout {
        req = req.timeout(t);
    }
    let resp = req.send().with_context(|| format!("{label} request"))?;
    check_status(resp, label)?
        .json()
        .with_context(|| format!("{label} decode"))
}

fn get_json<R: DeserializeOwned>(client: &Client, url: &str, label: &str) -> Result<R> {
    let resp = client
        .get(url)
        .send()
        .with_context(|| format!("{label} request"))?;
    check_status(resp, label)?
        .json()
        .with_context(|| format!("{label} decode"))
}

/// Turn an HTTP error into one that carries the server's own explanation.
fn check_status(resp: Response, label: &str) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    Err(CleanupError::Http {
        label: label.to_string(),
        status,
        message: server_error_message(&resp.text().unwrap_or_default()),
    }
    .into())
}

/// Strip any chatty preamble from model output. An empty reply, or one the server
/// cut off at the token limit (`stop_reason` "length"), is an error so the caller
/// falls back to the rules output.
fn finish_output(label: &str, raw: &str, stop_reason: Option<&str>) -> Result<String> {
    if stop_reason == Some("length") {
        return Err(CleanupError::Rejected("was cut off at the length limit"))
            .with_context(|| format!("{label} cleanup"));
    }
    let stripped = prompt::strip_preamble(raw);
    if stripped.is_empty() {
        return Err(CleanupError::Rejected("was empty"))
            .with_context(|| format!("{label} cleanup"));
    }
    Ok(stripped)
}

fn sorted_models(models: impl IntoIterator<Item = ModelInfo>) -> Vec<ModelInfo> {
    let mut models: Vec<ModelInfo> = models.into_iter().collect();
    models.sort_by(|a, b| a.name.cmp(&b.name));
    models
}

/// Canonical backend name. Anything unrecognized falls back to Ollama (default).
pub fn normalize_backend(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().as_str() {
        "lmstudio" => "lmstudio",
        _ => "ollama",
    }
}

/// Builds the boxed `Cleaner` for the named backend. Unrecognized names fall
/// back to Ollama. `lmstudio_model` empty means "first available".
pub fn make_cleaner(
    backend: &str,
    timeout: Duration,
    ollama_model: &str,
    lmstudio_model: &str,
    lmstudio_base_url: &str,
) -> Box<dyn Cleaner> {
    match normalize_backend(backend) {
        "lmstudio" => {
            let base = if lmstudio_base_url.trim().is_empty() {
                LMSTUDIO_DEFAULT_BASE_URL
            } else {
                lmstudio_base_url
            };
            Box::new(LmStudioCleaner::new(
                timeout,
                base.to_string(),
                lmstudio_model.to_string(),
            ))
        }
        _ => Box::new(OllamaCleaner::new(timeout, ollama_model.to_string())),
    }
}

/// Composes deterministic rules with an LLM pass. If the LLM fails or times
/// out, returns the rules-cleaned output. User always gets something back.
/// The active LLM backend is swappable at runtime via `set_backend`.
pub struct HybridCleaner {
    /// Cloned out per call, so a slow LLM request never blocks a backend swap.
    backend: RwLock<Arc<dyn Cleaner>>,
    backend_name: RwLock<String>,
    /// The configured LM Studio base URL, kept so the UI can show it even while
    /// Ollama is the active backend. Empty string when never configured.
    base_url: RwLock<String>,
    /// Replaced whenever the engine or model changes, so an attempt still running
    /// with the old one can't report on the new one.
    health: RwLock<Arc<Mutex<Health>>>,
}

impl HybridCleaner {
    pub fn new(backend_name: String, base_url: String, cleaner: Box<dyn Cleaner>) -> Self {
        HybridCleaner {
            backend: RwLock::new(Arc::from(cleaner)),
            backend_name: RwLock::new(normalize_backend(&backend_name).to_string()),
            base_url: RwLock::new(base_url),
            health: RwLock::default(),
        }
    }

    fn health(&self) -> Arc<Mutex<Health>> {
        self.health.read().clone()
    }

    /// How the last cleanup attempt went.
    pub fn status(&self) -> CleanupStatus {
        self.health().lock().status()
    }

    /// True once when dictations start missing AI cleanup, until it works again.
    pub fn take_off_notice(&self) -> bool {
        self.health().lock().take_off_notice()
    }

    /// The active engine, as the user knows it.
    fn server_name(&self) -> &'static str {
        match self.backend_name.read().as_str() {
            "lmstudio" => "LM Studio",
            _ => "Ollama",
        }
    }

    pub fn backend_name(&self) -> String {
        self.backend_name.read().clone()
    }

    pub fn base_url(&self) -> String {
        self.base_url.read().clone()
    }

    fn active(&self) -> Arc<dyn Cleaner> {
        self.backend.read().clone()
    }

    pub fn model(&self) -> String {
        self.active().model()
    }

    pub fn set_model(&self, model: String) {
        self.active().set_model(model);
        *self.health.write() = Arc::default();
    }

    pub fn list_models(&self) -> Result<Vec<ModelInfo>> {
        self.active().list_models()
    }

    /// Swap the active backend (called when the user changes engine).
    pub fn set_backend(&self, backend_name: String, base_url: String, cleaner: Box<dyn Cleaner>) {
        *self.backend.write() = Arc::from(cleaner);
        *self.backend_name.write() = normalize_backend(&backend_name).to_string();
        *self.base_url.write() = base_url;
        *self.health.write() = Arc::default();
    }

    pub fn clean(&self, raw: &str) -> String {
        let rules_output = rules::apply(raw);
        let rules_output = crate::dictionary::apply_replacements(&rules_output);
        if should_skip_llm(raw, &rules_output) {
            tracing::debug!("hybrid source=rules_only in={}", rules_output.len());
            return rules_output;
        }
        let health = self.health();
        let server = self.server_name();
        match self.active().clean(&rules_output) {
            Ok(out) if !prompt::is_faithful(&rules_output, &out) => {
                tracing::warn!(
                    "hybrid fallback to rules: reply changed the text too much (in={} out={})",
                    rules_output.len(),
                    out.len()
                );
                let changed = CleanupError::Rejected("changed the text too much").into();
                let (failure, reason) = explain(server, &changed);
                health.lock().failed(failure, reason, true);
                rules_output
            }
            Ok(out) => {
                tracing::info!(
                    "hybrid source=llm_ok in={} out={}",
                    rules_output.len(),
                    out.len()
                );
                health.lock().worked();
                out
            }
            Err(e) => {
                tracing::warn!("hybrid fallback to rules: {:?}", e);
                let (failure, reason) = explain(server, &e);
                health.lock().failed(failure, reason, true);
                rules_output
            }
        }
    }

    pub fn warmup(&self) {
        let health = self.health();
        let server = self.server_name();
        let Err(e) = self.active().warmup() else {
            health.lock().worked();
            return;
        };
        tracing::warn!("cleanup warmup skipped: {:?}", e);
        match explain(server, &e) {
            // The model is up; how well it replies to a test word doesn't matter.
            (Failure::Rejected, _) => health.lock().worked(),
            (failure, reason) => health.lock().failed(failure, reason, false),
        }
    }
}

fn normalize_for_compare(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn should_skip_llm(raw: &str, rules_output: &str) -> bool {
    let raw_n = normalize_for_compare(raw);
    let rules_n = normalize_for_compare(rules_output);
    if raw_n == rules_n {
        return true;
    }
    // Very short utterances rarely benefit from an LLM pass.
    rules_n.split_whitespace().count() <= 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Always replies with the same text, whatever it is asked to clean.
    struct FixedReply(&'static str);

    impl Cleaner for FixedReply {
        fn request(&self, _raw: &str, _timeout: Option<Duration>) -> Result<String> {
            Ok(self.0.to_string())
        }
        fn model(&self) -> String {
            String::new()
        }
        fn set_model(&self, _model: String) {}
        fn list_models(&self) -> Result<Vec<ModelInfo>> {
            Ok(Vec::new())
        }
    }

    fn clean_with(reply: &'static str, raw: &str) -> String {
        HybridCleaner::new("ollama".into(), String::new(), Box::new(FixedReply(reply))).clean(raw)
    }

    #[test]
    fn keeps_a_faithful_reply() {
        let out = clean_with(
            "We finished the audit, today.",
            "we finished the audit today",
        );
        assert_eq!(out, "We finished the audit, today.");
    }

    #[test]
    fn falls_back_to_rules_when_the_reply_loses_text() {
        let raw = "we finished the audit today and the next release will be faster";
        let out = clean_with("We finished.", raw);
        assert_eq!(
            out,
            "We finished the audit today and the next release will be faster."
        );
    }

    #[test]
    fn status_starts_over_when_the_model_changes() {
        let cleaner = HybridCleaner::new(
            "ollama".into(),
            String::new(),
            Box::new(FixedReply("We finished.")),
        );
        assert_eq!(cleaner.status().working, None);
        cleaner.clean("we finished the audit today and the next release will be faster");
        assert_eq!(cleaner.status().working, Some(false));
        assert!(!cleaner.take_off_notice());
        cleaner.set_model("other".into());
        assert_eq!(cleaner.status(), CleanupStatus::default());
    }

    #[test]
    fn rejects_replies_cut_off_at_the_token_limit() {
        assert!(finish_output("test", "Hello", Some("length")).is_err());
        assert_eq!(
            finish_output("test", "Hello", Some("stop")).unwrap(),
            "Hello"
        );
        assert_eq!(finish_output("test", "Hello", None).unwrap(), "Hello");
    }
}
