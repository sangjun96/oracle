use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::provider::{
    CompletionOutcome, LlmProvider, TextDeltaCallback, resolve_endpoint_url, sanitize_api_key,
};
use crate::types::{Message, Role, ToolCall, ToolDefinition};

pub struct OpenAiResponsesProvider {
    client: Client,
    endpoint_url: String,
    api_key: Option<String>,
}

impl OpenAiResponsesProvider {
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> Result<Self> {
        let client = Client::builder()
            .build()
            .context("failed to build HTTP client")?;
        let base_url = base_url.into();
        Ok(Self {
            client,
            endpoint_url: resolve_endpoint_url(&base_url, "/responses"),
            api_key: sanitize_api_key(api_key),
        })
    }
}

#[derive(Debug, Serialize)]
struct ResponsesRequest<'a> {
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<String>,
    input: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ResponsesTool>,
    store: bool,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct ResponsesTool {
    #[serde(rename = "type")]
    kind: &'static str,
    name: String,
    description: String,
    parameters: Value,
    strict: bool,
}

#[derive(Debug, Deserialize)]
struct ResponsesEvent {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    output_index: Option<usize>,
    #[serde(default)]
    item: Option<ResponsesItem>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    response: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ResponsesItem {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    call_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Default)]
struct ToolCallAccumulator {
    call_id: String,
    name: String,
    arguments: String,
}

fn build_request_parts(messages: &[Message]) -> (Option<String>, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut input = Vec::new();

    for msg in messages {
        match msg.role {
            Role::System => {
                if let Some(text) = &msg.content
                    && !text.is_empty()
                {
                    system_parts.push(text.clone());
                }
            }
            Role::User => {
                input.push(json!({
                    "type": "message",
                    "role": "user",
                    "content": msg.content.clone().unwrap_or_default(),
                }));
            }
            Role::Assistant => {
                if let Some(text) = &msg.content
                    && !text.is_empty()
                {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": text,
                    }));
                }
                for tc in &msg.tool_calls {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": tc.id,
                        "name": tc.name,
                        "arguments": tc.arguments,
                    }));
                }
            }
            Role::Tool => {
                if let Some(call_id) = &msg.tool_call_id {
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": msg.content.clone().unwrap_or_default(),
                    }));
                }
            }
        }
    }

    let instructions = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };

    (instructions, input)
}

fn to_responses_tool(tool: &ToolDefinition) -> ResponsesTool {
    ResponsesTool {
        kind: "function",
        name: tool.name.clone(),
        description: tool.description.clone(),
        parameters: tool.parameters.clone(),
        // Responses API defaults `strict` to `true`, which rejects optional parameters
        // and keywords like `minimum` unless `additionalProperties: false` and all
        // properties are listed in `required`.
        strict: false,
    }
}

#[async_trait]
impl LlmProvider for OpenAiResponsesProvider {
    async fn stream_completion(
        &self,
        model: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
        cancel: CancellationToken,
        on_delta: TextDeltaCallback<'_>,
    ) -> Result<CompletionOutcome> {
        let url = &self.endpoint_url;
        let (instructions, input) = build_request_parts(messages);
        let body = ResponsesRequest {
            model,
            instructions,
            input,
            tools: tools.iter().map(to_responses_tool).collect(),
            store: false,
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
                id: acc.call_id,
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
    if trimmed.is_empty() || trimmed.starts_with(':') || trimmed.starts_with("event:") {
        return Ok(false);
    }

    let Some(data) = trimmed.strip_prefix("data:") else {
        return Ok(false);
    };
    let payload = data.trim();
    if payload == "[DONE]" {
        return Ok(true);
    }

    let event: ResponsesEvent = serde_json::from_str(payload)
        .with_context(|| format!("failed to parse Responses SSE event: {payload}"))?;

    match event.kind.as_str() {
        "response.output_text.delta" | "response.refusal.delta" => {
            if let Some(delta) = event.delta
                && !delta.is_empty()
            {
                full_content.push_str(&delta);
                on_delta(&delta);
            }
        }
        "response.output_text.done" => {
            if full_content.is_empty()
                && let Some(text) = event.text
                && !text.is_empty()
            {
                full_content.push_str(&text);
                on_delta(&text);
            }
        }
        "response.output_item.added" => {
            if let (Some(idx), Some(item)) = (event.output_index, event.item)
                && item.kind == "function_call"
            {
                let entry = tool_calls.entry(idx).or_default();
                if let Some(call_id) = item.call_id.or(item.id) {
                    entry.call_id = call_id;
                }
                if let Some(name) = item.name {
                    entry.name = name;
                }
                if let Some(args) = item.arguments
                    && !args.is_empty()
                {
                    entry.arguments = args;
                }
            }
        }
        "response.function_call_arguments.delta" => {
            if let (Some(idx), Some(delta)) = (event.output_index, event.delta) {
                tool_calls.entry(idx).or_default().arguments.push_str(&delta);
            }
        }
        "response.function_call_arguments.done" => {
            if let Some(idx) = event.output_index {
                let entry = tool_calls.entry(idx).or_default();
                if let Some(name) = event.name {
                    entry.name = name;
                }
                if let Some(args) = event.arguments {
                    entry.arguments = args;
                }
            }
        }
        "response.output_item.done" => {
            if let (Some(idx), Some(item)) = (event.output_index, event.item)
                && item.kind == "function_call"
            {
                let entry = tool_calls.entry(idx).or_default();
                if let Some(call_id) = item.call_id.or(item.id) {
                    entry.call_id = call_id;
                }
                if let Some(name) = item.name {
                    entry.name = name;
                }
                if let Some(args) = item.arguments {
                    entry.arguments = args;
                }
            }
        }
        "response.completed" | "response.incomplete" => {
            return Ok(true);
        }
        "response.failed" => {
            let detail = event
                .response
                .as_ref()
                .and_then(|r| r.get("error"))
                .or(event.error.as_ref())
                .map(|e| e.to_string())
                .unwrap_or_else(|| "response failed".to_string());
            bail!("Responses API error: {detail}");
        }
        "error" => {
            let detail = event
                .error
                .map(|e| e.to_string())
                .unwrap_or_else(|| payload.to_string());
            bail!("Responses API error: {detail}");
        }
        _ => {}
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_endpoint_url_without_duplicating_responses_suffix() {
        let p1 = OpenAiResponsesProvider::new("https://api.openai.com/v1/responses", None).unwrap();
        assert_eq!(p1.endpoint_url, "https://api.openai.com/v1/responses");

        let p2 = OpenAiResponsesProvider::new("https://api.openai.com/v1", None).unwrap();
        assert_eq!(p2.endpoint_url, "https://api.openai.com/v1/responses");
    }

    #[test]
    fn serializes_responses_request_with_non_strict_tools_and_items() {
        let messages = vec![
            Message::system("Be concise."),
            Message::user("pwd"),
            Message::assistant(
                None,
                vec![ToolCall {
                    id: "call_1".to_string(),
                    name: "run_shell".to_string(),
                    arguments: r#"{"command":"pwd"}"#.to_string(),
                }],
            ),
            Message::tool_result("call_1", "run_shell", "/tmp\n"),
        ];
        let tools = [ToolDefinition {
            name: "run_shell".to_string(),
            description: "Run shell command".to_string(),
            parameters: json!({
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            }),
        }];

        let (instructions, input) = build_request_parts(&messages);
        let body = ResponsesRequest {
            model: "gpt-4o-mini",
            instructions,
            input,
            tools: tools.iter().map(to_responses_tool).collect(),
            store: false,
            stream: true,
        };

        let val = serde_json::to_value(&body).unwrap();
        assert_eq!(val["instructions"], "Be concise.");
        assert_eq!(val["store"], false);
        assert_eq!(val["stream"], true);
        assert_eq!(val["tools"][0]["type"], "function");
        assert_eq!(val["tools"][0]["strict"], false);
        assert_eq!(val["input"][0]["type"], "message");
        assert_eq!(val["input"][0]["role"], "user");
        assert_eq!(val["input"][1]["type"], "function_call");
        assert_eq!(val["input"][1]["call_id"], "call_1");
        assert_eq!(val["input"][2]["type"], "function_call_output");
        assert_eq!(val["input"][2]["call_id"], "call_1");
    }

    #[test]
    fn parses_responses_text_and_function_call_events() {
        let lines = [
            "event: response.output_text.delta",
            r#"data: {"type":"response.output_text.delta","delta":"Checking directory..."}"#,
            "event: response.output_item.added",
            r#"data: {"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"call_abc","name":"run_shell","arguments":""}}"#,
            "event: response.function_call_arguments.delta",
            r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"command\":"}"#,
            "event: response.function_call_arguments.delta",
            r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"\"pwd\"}"}"#,
            "event: response.function_call_arguments.done",
            r#"data: {"type":"response.function_call_arguments.done","output_index":1,"arguments":"{\"command\":\"pwd\"}"}"#,
            "event: response.completed",
            r#"data: {"type":"response.completed","response":{"status":"completed"}}"#,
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
        assert_eq!(content, "Checking directory...");
        assert_eq!(streamed, "Checking directory...");
        assert_eq!(calls.len(), 1);
        let tc = &calls[&1];
        assert_eq!(tc.call_id, "call_abc");
        assert_eq!(tc.name, "run_shell");
        assert_eq!(tc.arguments, r#"{"command":"pwd"}"#);
    }

    #[test]
    fn streams_refusal_deltas() {
        let mut content = String::new();
        let mut calls = BTreeMap::new();
        let mut streamed = String::new();

        let done = process_sse_line(
            r#"data: {"type":"response.refusal.delta","delta":"I cannot help with that."}"#,
            &mut content,
            &mut calls,
            &mut |d| streamed.push_str(d),
        )
        .unwrap();

        assert!(!done);
        assert_eq!(content, "I cannot help with that.");
        assert_eq!(streamed, "I cannot help with that.");
    }
}
