use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::tool::{Tool, ToolOutcome};
use crate::types::ToolDefinition;

pub struct RunShellTool {
    default_timeout_secs: u64,
    max_output_bytes: usize,
}

impl RunShellTool {
    pub fn new(default_timeout_secs: u64, max_output_bytes: usize) -> Self {
        Self {
            default_timeout_secs,
            max_output_bytes,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RunShellArgs {
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[async_trait]
impl Tool for RunShellTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "run_shell".to_string(),
            description: "Execute a shell command using `sh -c` and return exit code, stdout, and stderr."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "The shell command to execute."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Optional working directory for the command."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional timeout in seconds."
                    }
                },
                "required": ["command"]
            }),
        }
    }

    fn describe_call(&self, arguments: &Value) -> String {
        match serde_json::from_value::<RunShellArgs>(arguments.clone()) {
            Ok(args) => match args.cwd {
                Some(cwd) => format!("run_shell (cwd: {cwd}): {}", args.command),
                None => format!("run_shell: {}", args.command),
            },
            Err(_) => format!("run_shell: {arguments}"),
        }
    }

    async fn execute(&self, arguments: Value, cancel: CancellationToken) -> Result<ToolOutcome> {
        let args: RunShellArgs =
            serde_json::from_value(arguments).context("invalid arguments for run_shell")?;

        let timeout_secs = args.timeout_secs.unwrap_or(self.default_timeout_secs).max(1);
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(&args.command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(cwd) = &args.cwd {
            cmd.current_dir(cwd);
        }

        let child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn shell command: {}", args.command))?;

        let output_fut = child.wait_with_output();
        let outcome = tokio::select! {
            _ = cancel.cancelled() => return Ok(ToolOutcome::Cancelled),
            res = tokio::time::timeout(Duration::from_secs(timeout_secs), output_fut) => res,
        };

        let output = match outcome {
            Ok(Ok(out)) => out,
            Ok(Err(err)) => return Err(err).context("shell command failed"),
            Err(_) => {
                return Ok(ToolOutcome::Completed(format!(
                    "Command timed out after {timeout_secs}s."
                )));
            }
        };

        let code = output
            .status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "terminated by signal".to_string());
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        let mut formatted = format!("exit_code: {code}\n");
        if !stdout.is_empty() {
            formatted.push_str("stdout:\n");
            formatted.push_str(&stdout);
            if !stdout.ends_with('\n') {
                formatted.push('\n');
            }
        }
        if !stderr.is_empty() {
            formatted.push_str("stderr:\n");
            formatted.push_str(&stderr);
            if !stderr.ends_with('\n') {
                formatted.push('\n');
            }
        }
        if stdout.is_empty() && stderr.is_empty() {
            formatted.push_str("(no output)\n");
        }

        Ok(ToolOutcome::Completed(truncate_bytes(
            &formatted,
            self.max_output_bytes,
        )))
    }
}

fn truncate_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    let dropped = input.len() - end;
    format!(
        "{}\n... [truncated {} bytes]",
        &input[..end],
        dropped
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_simple_shell_command() {
        let tool = RunShellTool::new(10, 1024);
        let outcome = tool
            .execute(json!({ "command": "echo hello" }), CancellationToken::new())
            .await
            .unwrap();

        match outcome {
            ToolOutcome::Completed(text) => {
                assert!(text.contains("exit_code: 0"));
                assert!(text.contains("hello"));
            }
            ToolOutcome::Cancelled => panic!("unexpected cancellation"),
        }
    }

    #[test]
    fn truncates_on_utf8_boundary() {
        let s = "hello 🚀 world";
        let truncated = truncate_bytes(s, 8);
        assert!(truncated.contains("truncated"));
        assert!(truncated.starts_with("hello "));
    }
}
