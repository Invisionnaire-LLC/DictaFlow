use std::time::Duration;

use anyhow::Result;
use parking_lot::RwLock;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

use super::prompt::{build_prompt, num_predict_cap};
use super::{finish_output, get_json, http_client, post_json, sorted_models, Cleaner, ModelInfo};

pub const ENDPOINT: &str = "http://127.0.0.1:11434/api/generate";
pub const TAGS_ENDPOINT: &str = "http://127.0.0.1:11434/api/tags";
/// How long Settings waits to hear where a model runs.
const LOOKUP_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Serialize)]
struct GenerateRequest<'a> {
    model: &'a str,
    prompt: String,
    stream: bool,
    keep_alive: i32,
    options: GenerateOptions,
}

#[derive(Serialize)]
struct GenerateOptions {
    temperature: f32,
    top_k: i32,
    num_predict: i32,
}

#[derive(Deserialize)]
struct GenerateResponse {
    response: String,
    /// "length" when the reply hit `num_predict`.
    #[serde(default)]
    done_reason: Option<String>,
}

#[derive(Deserialize)]
struct TagsResponse {
    models: Vec<TagModel>,
}

#[derive(Deserialize)]
struct TagModel {
    name: String,
    size: Option<u64>,
    /// Set for a model that runs on Ollama's servers, whatever it is called here.
    #[serde(default)]
    remote_host: Option<String>,
}

fn to_models(tags: TagsResponse) -> Vec<ModelInfo> {
    sorted_models(tags.models.into_iter().map(|m| ModelInfo {
        cloud: m.remote_host.is_some_and(|host| !host.is_empty()) || has_cloud_name(&m.name),
        name: m.name,
        size: m.size.unwrap_or_default(),
    }))
}

/// Ollama names the models it runs itself like "gpt-oss:120b-cloud" or "kimi-k2:cloud".
fn has_cloud_name(model: &str) -> bool {
    let tag = model.rsplit_once(':').map_or("", |(_, tag)| tag.trim());
    let tag = tag.to_ascii_lowercase();
    tag == "cloud" || tag.ends_with("-cloud")
}

/// Whether Ollama would send the text to its own servers for this model.
pub fn runs_in_cloud(model: &str) -> bool {
    has_cloud_name(model)
        || OllamaCleaner::new(LOOKUP_TIMEOUT, model.to_string())
            .list_models()
            .is_ok_and(|models| is_listed_as_cloud(&models, model))
}

/// "notes" is short for "notes:latest".
fn is_listed_as_cloud(models: &[ModelInfo], model: &str) -> bool {
    models
        .iter()
        .any(|m| m.cloud && (m.name == model || m.name.strip_suffix(":latest") == Some(model)))
}

pub struct OllamaCleaner {
    client: Client,
    model: RwLock<String>,
}

impl OllamaCleaner {
    pub fn new(timeout: Duration, model: String) -> Self {
        OllamaCleaner {
            client: http_client(timeout, ENDPOINT),
            model: RwLock::new(model),
        }
    }
}

impl Cleaner for OllamaCleaner {
    fn model(&self) -> String {
        self.model.read().clone()
    }

    fn set_model(&self, model: String) {
        *self.model.write() = model;
    }

    fn list_models(&self) -> Result<Vec<ModelInfo>> {
        Ok(to_models(get_json(
            &self.client,
            TAGS_ENDPOINT,
            "ollama tags",
        )?))
    }

    fn request(&self, raw_text: &str, timeout: Option<Duration>) -> Result<String> {
        let model = self.model();
        let body = GenerateRequest {
            model: &model,
            prompt: build_prompt(raw_text),
            stream: false,
            // Keep the model resident so later dictations skip the load.
            keep_alive: -1,
            options: GenerateOptions {
                temperature: 0.0,
                top_k: 1,
                num_predict: num_predict_cap(raw_text),
            },
        };
        let decoded: GenerateResponse =
            post_json(&self.client, ENDPOINT, &body, timeout, "ollama")?;
        finish_output("ollama", &decoded.response, decoded.done_reason.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_models_run_on_ollamas_servers() {
        let tags = r#"{"models":[
            {"name":"gemma3:1b","size":815319791},
            {"name":"gpt-oss:120b-cloud","size":384},
            {"name":"kimi-k2:CLOUD"},
            {"name":"my-notes:latest","remote_host":"https://ollama.com:443","size":300},
            {"name":"cloud-writer:7b","remote_host":""}
        ]}"#;
        let models = to_models(serde_json::from_str(tags).unwrap());
        let cloud: Vec<&str> = models
            .iter()
            .filter(|m| m.cloud)
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(
            cloud,
            ["gpt-oss:120b-cloud", "kimi-k2:CLOUD", "my-notes:latest"]
        );
        for (model, in_cloud) in [
            ("my-notes", true),
            ("my-notes:latest", true),
            ("my-notes:7b", false),
            ("gemma3:1b", false),
            ("cloud-writer:7b", false),
        ] {
            assert_eq!(is_listed_as_cloud(&models, model), in_cloud, "{model}");
        }
    }
}
