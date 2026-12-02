use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::provider::{
    CompletionOutcome, LlmProvider, TextDeltaCallback, resolve_endpoint_url, sanitize_api_key,
};
use crate::types::{Message, Role, ToolCall, ToolDefinition};

pub struct OpenAiProvider {
    client: Client,
    endpoint_url: String,
    api_key: Option<String>,
}

impl OpenAiProvider {
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> Result<Self> {
        let client = Client::builder()
            .build()
            .context("failed to build HTTP client")?;
        let base_url = base_url.into();
        Ok(Self {
            client,
            endpoint_url: resolve_endpoint_url(&base_url, "/chat/completions"),
            api_key: sanitize_api_key(api_key),
        })
    }
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<ApiMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ApiTool>,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct ApiMessage {
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<ApiToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Debug, Serialize)]
struct ApiToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: ApiFunctionCall,
}

#[derive(Debug, Serialize)]
struct ApiFunctionCall {
    name: String,
    arguments: String,
}

#[derive(Debug, Serialize)]
struct ApiTool {
    #[serde(rename = "type")]
    kind: &'static str,
    function: ApiToolFunction,
}

#[derive(Debug, Serialize)]
struct ApiToolFunction {
    name: String,
    description: String,
    parameters: Value,
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: StreamDelta,
}

#[derive(Debug, Default, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct StreamToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<StreamFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct StreamFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Default)]
struct ToolCallAccumulator {
    id: String,
    name: String,
    arguments: String,
}

fn to_api_message(msg: &Message) -> ApiMessage {
    let role = match msg.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };

    let tool_calls = if msg.tool_calls.is_empty() {
        None
    } else {
        Some(
            msg.tool_calls
                .iter()
                .map(|tc| ApiToolCall {
                    id: tc.id.clone(),
                    kind: "function",
                    function: ApiFunctionCall {
                        name: tc.name.clone(),
                        arguments: tc.arguments.clone(),
                    },
                })
                .collect(),
        )
    };

    ApiMessage {
        role,
        content: msg.content.clone(),
        tool_calls,
        tool_call_id: msg.tool_call_id.clone(),
        name: msg.name.clone(),
    }
}

fn to_api_tool(tool: &ToolDefinition) -> ApiTool {
    ApiTool {
        kind: "function",
        function: ApiToolFunction {
            name: tool.name.clone(),
            description: tool.description.clone(),
            parameters: tool.parameters.clone(),
        },
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    async fn stream_completion(
        &self,
        model: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
        cancel: CancellationToken,
        on_delta: TextDeltaCallback<'_>,
    ) -> Result<CompletionOutcome> {
        let url = &self.endpoint_url;
        let body = ChatCompletionRequest {
            model,
            messages: messages.iter().map(to_api_message).collect(),
            tools: tools.iter().map(to_api_tool).collect(),
            stream: true,
        };

        let mut req = self
            .client
            .post(url)
            .header(ACCEPT, "text/event-stream")
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }

        let response = tokio::select! {
            _ = cancel.cancelled() => return Ok(CompletionOutcome::Cancelled),
            res = req.send() => res.with_context(|| format!("request to {url} failed"))?,
        };

        let status = response.status();
        if !status.is_success() {
            let err_body = response.text().await.unwrap_or_default();
            if status == StatusCode::UNAUTHORIZED && self.api_key.is_none() {
                bail!(
                    "API error ({status}): {err_body}\n(hint: no API key configured; run /login or set OPENAI_API_KEY)"
                );
            }
            bail!("API error ({status}): {err_body}");
        }

        let mut stream = response.bytes_stream();
        let mut sse_buf: Vec<u8> = Vec::new();
        let mut full_content = String::new();
        let mut tool_calls: BTreeMap<usize, ToolCallAccumulator> = BTreeMap::new();
        let mut done = false;

        while !done {
            let next_chunk = tokio::select! {
                _ = cancel.cancelled() => return Ok(CompletionOutcome::Cancelled),
                chunk = stream.next() => chunk,
            };

            let Some(chunk) = next_chunk else {
                break;
            };
            let bytes = chunk.context("error reading SSE stream")?;
            sse_buf.extend_from_slice(&bytes);

            while let Some(newline_pos) = sse_buf.iter().position(|&b| b == b'\n') {
                let mut line_bytes = sse_buf.drain(..=newline_pos).collect::<Vec<u8>>();
                line_bytes.pop(); // remove '\n'
                if line_bytes.last() == Some(&b'\r') {
                    line_bytes.pop();
                }
                let raw_line = String::from_utf8_lossy(&line_bytes);

                if process_sse_line(&raw_line, &mut full_content, &mut tool_calls, on_delta)? {
                    done = true;
                    break;
                }
            }
        }

        if !done && !sse_buf.is_empty() {
            if sse_buf.last() == Some(&b'\r') {
                sse_buf.pop();
            }
            let remaining = String::from_utf8_lossy(&sse_buf);
            if !remaining.trim().is_empty() {
                let _ = process_sse_line(&remaining, &mut full_content, &mut tool_calls, on_delta)?;
            }
        }

        let assembled_calls: Vec<ToolCall> = tool_calls
            .into_values()
            .map(|acc| ToolCall {
                id: acc.id,
                name: acc.name,
                arguments: acc.arguments,
            })
            .collect();

        let content = if full_content.is_empty() {
            None
        } else {
            Some(full_content)
        };

        Ok(CompletionOutcome::Completed(Message::assistant(
            content,
            assembled_calls,
        )))
    }
}

fn process_sse_line(
    line: &str,
    full_content: &mut String,
    tool_calls: &mut BTreeMap<usize, ToolCallAccumulator>,
    on_delta: TextDeltaCallback<'_>,
) -> Result<bool> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return Ok(false);
    }

    let Some(data) = trimmed.strip_prefix("data:") else {
        return Ok(false);
    };
    let payload = data.trim();
    if payload == "[DONE]" {
        return Ok(true);
    }

    let chunk: StreamChunk = serde_json::from_str(payload)
        .with_context(|| format!("failed to parse SSE JSON chunk: {payload}"))?;

    for choice in chunk.choices {
        if let Some(delta_text) = choice.delta.content
            && !delta_text.is_empty()
        {
            full_content.push_str(&delta_text);
            on_delta(&delta_text);
        }

        if let Some(tc_deltas) = choice.delta.tool_calls {
            for tc in tc_deltas {
                let entry = tool_calls.entry(tc.index).or_default();
                if let Some(id) = tc.id {
                    entry.id.push_str(&id);
                }
                if let Some(func) = tc.function {
                    if let Some(name) = func.name {
                        entry.name.push_str(&name);
                    }
                    if let Some(args) = func.arguments {
                        entry.arguments.push_str(&args);
                    }
                }
            }
        }
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_tool_call_sse_chunks() {
        let lines = [
            r#"data: {"choices":[{"delta":{"content":"Let me check. "}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"run_shell","arguments":"{\"command\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls -la\"}"}}]}}]}"#,
            "data: [DONE]",
        ];

        let mut content = String::new();
        let mut calls = BTreeMap::new();
        let mut streamed = String::new();
        let mut done = false;

        for line in lines {
            if process_sse_line(line, &mut content, &mut calls, &mut |d| streamed.push_str(d))
                .unwrap()
            {
                done = true;
                break;
            }
        }

        assert!(done);
        assert_eq!(content, "Let me check. ");
        assert_eq!(streamed, "Let me check. ");
        assert_eq!(calls.len(), 1);
        let tc = &calls[&0];
        assert_eq!(tc.id, "call_1");
        assert_eq!(tc.name, "run_shell");
        assert_eq!(tc.arguments, r#"{"command":"ls -la"}"#);
    }
}
