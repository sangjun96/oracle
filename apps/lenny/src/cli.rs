use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "lenny",
    version,
    about = "Minimal CLI coding & shell assistant"
)]
pub struct Cli {
    /// Optional one-shot prompt. If omitted, starts an interactive REPL.
    pub prompt: Option<String>,

    /// Model name (overrides LENNY_MODEL and config.toml)
    #[arg(short, long)]
    pub model: Option<String>,

    /// OpenAI-compatible API base URL (overrides LENNY_BASE_URL and config.toml)
    #[arg(long)]
    pub base_url: Option<String>,

    /// API protocol: "responses" (/v1/responses) or "chat" (/v1/chat/completions)
    #[arg(long)]
    pub api: Option<String>,

    /// API key (overrides LENNY_API_KEY / OPENAI_API_KEY and config.toml)
    #[arg(long)]
    pub api_key: Option<String>,

    /// Custom system prompt
    #[arg(long)]
    pub system: Option<String>,

    /// Path to config.toml (defaults to ~/.lenny/config.toml)
    #[arg(long)]
    pub config: Option<PathBuf>,

    /// Resume a previous session (pass a session ID/prefix, or omit for latest)
    #[arg(long, num_args = 0..=1, default_missing_value = "latest")]
    pub resume: Option<String>,

    /// Auto-approve all shell commands without prompting
    #[arg(short = 'y', long)]
    pub yes: bool,

    /// Maximum tool-call turns per user message
    #[arg(long)]
    pub max_turns: Option<usize>,

    /// Default timeout in seconds for shell commands
    #[arg(long)]
    pub timeout: Option<u64>,
}
