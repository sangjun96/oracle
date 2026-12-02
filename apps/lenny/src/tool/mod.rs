pub mod shell;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::types::ToolDefinition;

#[derive(Debug)]
pub enum ToolOutcome {
    Completed(String),
    Cancelled,
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn definition(&self) -> ToolDefinition;
    fn describe_call(&self, arguments: &Value) -> String;
    async fn execute(&self, arguments: Value, cancel: CancellationToken) -> Result<ToolOutcome>;
}
