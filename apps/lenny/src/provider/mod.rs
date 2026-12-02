pub mod openai;
pub mod openai_responses;

use anyhow::Result;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::config::{ApiMode, Config};
use crate::provider::openai::OpenAiProvider;
use crate::provider::openai_responses::OpenAiResponsesProvider;
use crate::types::{Message, ToolDefinition};

#[derive(Debug)]
pub enum CompletionOutcome {
    Completed(Message),
    Cancelled,
}

pub type TextDeltaCallback<'a> = &'a mut (dyn FnMut(&str) + Send);

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn stream_completion(
        &self,
        model: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
        cancel: CancellationToken,
        on_delta: TextDeltaCallback<'_>,
    ) -> Result<CompletionOutcome>;
}

pub fn build_provider(config: &Config) -> Result<Box<dyn LlmProvider>> {
    match config.api_mode {
        ApiMode::Responses => Ok(Box::new(OpenAiResponsesProvider::new(
            &config.base_url,
            config.api_key.clone(),
        )?)),
        ApiMode::ChatCompletions => Ok(Box::new(OpenAiProvider::new(
            &config.base_url,
            config.api_key.clone(),
        )?)),
    }
}

pub(crate) fn sanitize_api_key(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

pub(crate) fn resolve_endpoint_url(base_url: &str, target_suffix: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');

    // Already points directly at the target endpoint (e.g. .../v1/responses).
    if trimmed.ends_with(target_suffix) {
        return trimmed.to_string();
    }

    // If the user pasted the other OpenAI endpoint, swap the suffix cleanly.
    let stripped = if let Some(prefix) = trimmed.strip_suffix("/chat/completions") {
        prefix
    } else if let Some(prefix) = trimmed.strip_suffix("/responses") {
        prefix
    } else {
        trimmed
    };

    // Bare OpenAI host without /v1 (e.g. https://api.openai.com) needs /v1.
    if stripped.eq_ignore_ascii_case("https://api.openai.com")
        || stripped.eq_ignore_ascii_case("http://api.openai.com")
    {
        return format!("{stripped}/v1{target_suffix}");
    }

    format!("{stripped}{target_suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_responses_and_chat_endpoint_urls_without_duplication() {
        assert_eq!(
            resolve_endpoint_url("https://api.openai.com/v1", "/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint_url("https://api.openai.com/v1/responses", "/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint_url("https://api.openai.com/v1/responses/", "/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint_url("https://api.openai.com", "/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint_url("https://api.openai.com/v1/chat/completions", "/responses"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            resolve_endpoint_url("http://localhost:11434/v1/chat/completions", "/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            resolve_endpoint_url("http://localhost:11434/v1", "/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
    }

    #[test]
    fn sanitizes_api_keys() {
        assert_eq!(sanitize_api_key(None), None);
        assert_eq!(sanitize_api_key(Some("   ".to_string())), None);
        assert_eq!(
            sanitize_api_key(Some("  sk-test-123  ".to_string())).as_deref(),
            Some("sk-test-123")
        );
        assert_eq!(
            sanitize_api_key(Some("Bearer sk-test-123".to_string())).as_deref(),
            Some("sk-test-123")
        );
    }
}
