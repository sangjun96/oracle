use std::io::{self, Write};

use anyhow::Result;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::provider::{CompletionOutcome, LlmProvider};
use crate::session::Session;
use crate::tool::{Tool, ToolOutcome};
use crate::types::{Message, ToolDefinition};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    Deny,
    AllowAll,
}

pub struct Agent {
    provider: Box<dyn LlmProvider>,
    tools: Vec<Box<dyn Tool>>,
    pub model: String,
    system_prompt: String,
    max_turns: usize,
    pub auto_approve: bool,
}

impl Agent {
    pub fn new(
        provider: Box<dyn LlmProvider>,
        tools: Vec<Box<dyn Tool>>,
        model: String,
        system_prompt: String,
        max_turns: usize,
        auto_approve: bool,
    ) -> Self {
        Self {
            provider,
            tools,
            model,
            system_prompt,
            max_turns,
            auto_approve,
        }
    }

    pub fn set_provider(&mut self, provider: Box<dyn LlmProvider>) {
        self.provider = provider;
    }

    fn tool_definitions(&self) -> Vec<ToolDefinition> {
        self.tools.iter().map(|t| t.definition()).collect()
    }

    fn find_tool_index(&self, name: &str) -> Option<usize> {
        self.tools.iter().position(|t| t.definition().name == name)
    }

    pub async fn run_turn<F>(
        &mut self,
        session: &mut Session,
        user_input: &str,
        cancel: CancellationToken,
        mut confirm: F,
    ) -> Result<()>
    where
        F: FnMut(&str) -> ApprovalDecision,
    {
        session.append_message(Message::user(user_input))?;

        let tool_defs = self.tool_definitions();

        for _turn in 0..self.max_turns {
            let mut request_messages = Vec::with_capacity(session.messages.len() + 1);
            request_messages.push(Message::system(&self.system_prompt));
            request_messages.extend(session.messages.iter().cloned());

            let mut printed_any = false;
            let mut on_delta = |chunk: &str| {
                printed_any = true;
                print!("{chunk}");
                let _ = io::stdout().flush();
            };

            let outcome = self
                .provider
                .stream_completion(
                    &self.model,
                    &request_messages,
                    &tool_defs,
                    cancel.clone(),
                    &mut on_delta,
                )
                .await?;

            if printed_any {
                println!();
            }

            let assistant_msg = match outcome {
                CompletionOutcome::Completed(msg) => msg,
                CompletionOutcome::Cancelled => {
                    eprintln!("[cancelled]");
                    return Ok(());
                }
            };

            let tool_calls = assistant_msg.tool_calls.clone();
            session.append_message(assistant_msg)?;

            if tool_calls.is_empty() {
                return Ok(());
            }

            let mut cancelled = false;
            for tc in &tool_calls {
                if cancelled {
                    session.append_message(Message::tool_result(
                        &tc.id,
                        &tc.name,
                        "Command cancelled by user.",
                    ))?;
                    continue;
                }

                let Some(tool_idx) = self.find_tool_index(&tc.name) else {
                    let msg = format!("Unknown tool: {}", tc.name);
                    eprintln!("[tool error] {msg}");
                    session.append_message(Message::tool_result(&tc.id, &tc.name, msg))?;
                    continue;
                };

                let args: Value = match serde_json::from_str(&tc.arguments) {
                    Ok(v) => v,
                    Err(err) => {
                        let msg = format!("Invalid JSON arguments: {err}");
                        eprintln!("[tool error] {msg}");
                        session.append_message(Message::tool_result(&tc.id, &tc.name, msg))?;
                        continue;
                    }
                };

                let description = self.tools[tool_idx].describe_call(&args);
                if !self.auto_approve {
                    match confirm(&description) {
                        ApprovalDecision::Allow => {}
                        ApprovalDecision::AllowAll => {
                            self.auto_approve = true;
                        }
                        ApprovalDecision::Deny => {
                            session.append_message(Message::tool_result(
                                &tc.id,
                                &tc.name,
                                "Command denied by user.",
                            ))?;
                            continue;
                        }
                    }
                } else {
                    eprintln!("[tool] {description}");
                }

                match self.tools[tool_idx].execute(args, cancel.clone()).await {
                    Ok(ToolOutcome::Completed(output)) => {
                        print_tool_output_preview(&output);
                        session.append_message(Message::tool_result(&tc.id, &tc.name, output))?;
                    }
                    Ok(ToolOutcome::Cancelled) => {
                        eprintln!("[cancelled]");
                        cancelled = true;
                        session.append_message(Message::tool_result(
                            &tc.id,
                            &tc.name,
                            "Command cancelled by user.",
                        ))?;
                    }
                    Err(err) => {
                        let msg = format!("Tool execution error: {err:#}");
                        eprintln!("[tool error] {msg}");
                        session.append_message(Message::tool_result(&tc.id, &tc.name, msg))?;
                    }
                }
            }

            if cancelled {
                return Ok(());
            }
        }

        eprintln!("[reached max turns ({})]", self.max_turns);
        Ok(())
    }
}

fn print_tool_output_preview(output: &str) {
    const MAX_PREVIEW_LINES: usize = 12;
    let lines: Vec<&str> = output.lines().collect();
    for line in lines.iter().take(MAX_PREVIEW_LINES) {
        eprintln!("  | {line}");
    }
    if lines.len() > MAX_PREVIEW_LINES {
        eprintln!(
            "  | ... ({} more lines)",
            lines.len() - MAX_PREVIEW_LINES
        );
    }
}
