use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cli::Cli;
use crate::provider::sanitize_api_key;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiMode {
    Responses,
    #[serde(rename = "chat")]
    ChatCompletions,
}

impl ApiMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::ChatCompletions => "chat",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "responses" | "response" => Ok(Self::Responses),
            "chat" | "chat_completions" | "chat-completions" => Ok(Self::ChatCompletions),
            other => bail!("invalid api mode '{other}': expected 'responses' or 'chat'"),
        }
    }

    pub fn default_for_base_url(base_url: &str) -> Self {
        let normalized = base_url.trim().trim_end_matches('/').to_ascii_lowercase();
        if normalized.ends_with("/chat/completions") {
            Self::ChatCompletions
        } else if normalized.ends_with("/responses") || normalized.contains("api.openai.com") {
            Self::Responses
        } else {
            Self::ChatCompletions
        }
    }
}

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_MAX_TURNS: usize = 15;
pub const DEFAULT_SHELL_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 16 * 1024;
pub const DEFAULT_SYSTEM_PROMPT: &str = "\
You are lenny, a concise and capable CLI development assistant.\n\
You have access to the `run_shell` tool to inspect files, run commands, and make changes on the system.\n\
Prefer small, safe, read-only commands to inspect state before making modifications.\n\
Keep your answers clear, direct, and grounded in actual command outputs.";

#[derive(Debug, Default, Serialize, Deserialize)]
struct FileConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api: Option<ApiMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_turns: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shell_timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_bytes: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub home_dir: PathBuf,
    pub config_path: PathBuf,
    pub sessions_dir: PathBuf,
    pub history_path: PathBuf,
    pub base_url: String,
    pub api_mode: ApiMode,
    pub api_key: Option<String>,
    pub model: String,
    pub system_prompt: String,
    pub max_turns: usize,
    pub shell_timeout_secs: u64,
    pub max_output_bytes: usize,
    pub auto_approve: bool,
}

impl Config {
    pub fn load(cli: &Cli) -> Result<Self> {
        let home_dir = resolve_lenny_home()?;
        let config_path = cli
            .config
            .clone()
            .unwrap_or_else(|| home_dir.join("config.toml"));

        let file_cfg = load_file_config(&config_path)?;

        let base_url = cli
            .base_url
            .clone()
            .or_else(|| non_empty_env("LENNY_BASE_URL"))
            .or(file_cfg.base_url)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
            .trim()
            .trim_end_matches('/')
            .to_string();

        let api_mode = if let Some(raw) = cli.api.as_deref() {
            ApiMode::parse(raw)?
        } else if let Some(raw) = non_empty_env("LENNY_API") {
            ApiMode::parse(&raw)?
        } else if let Some(mode) = file_cfg.api {
            mode
        } else {
            ApiMode::default_for_base_url(&base_url)
        };

        let api_key = sanitize_api_key(
            cli.api_key
                .clone()
                .or_else(|| non_empty_env("LENNY_API_KEY"))
                .or_else(|| non_empty_env("OPENAI_API_KEY"))
                .or(file_cfg.api_key),
        );

        let model = cli
            .model
            .clone()
            .or_else(|| non_empty_env("LENNY_MODEL"))
            .or(file_cfg.model)
            .unwrap_or_else(|| DEFAULT_MODEL.to_string());

        let system_prompt = cli
            .system
            .clone()
            .or_else(|| non_empty_env("LENNY_SYSTEM_PROMPT"))
            .or(file_cfg.system_prompt)
            .unwrap_or_else(|| DEFAULT_SYSTEM_PROMPT.to_string());

        let max_turns = cli
            .max_turns
            .or(file_cfg.max_turns)
            .unwrap_or(DEFAULT_MAX_TURNS);

        let shell_timeout_secs = cli
            .timeout
            .or(file_cfg.shell_timeout_secs)
            .unwrap_or(DEFAULT_SHELL_TIMEOUT_SECS);

        let max_output_bytes = file_cfg
            .max_output_bytes
            .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);

        let sessions_dir = home_dir.join("sessions");
        let history_path = home_dir.join("history.txt");

        Ok(Self {
            home_dir,
            config_path,
            sessions_dir,
            history_path,
            base_url,
            api_mode,
            api_key,
            model,
            system_prompt,
            max_turns,
            shell_timeout_secs,
            max_output_bytes,
            auto_approve: cli.yes,
        })
    }

    pub fn save_credentials(
        &mut self,
        base_url: Option<String>,
        api_mode: Option<ApiMode>,
        api_key: Option<String>,
        model: Option<String>,
    ) -> Result<()> {
        let mut file_cfg = load_file_config(&self.config_path)?;

        if let Some(url) = base_url {
            let normalized = url.trim().trim_end_matches('/').to_string();
            file_cfg.base_url = Some(normalized.clone());
            self.base_url = normalized;
        }
        if let Some(mode) = api_mode {
            file_cfg.api = Some(mode);
            self.api_mode = mode;
        }
        if let Some(key) = sanitize_api_key(api_key) {
            file_cfg.api_key = Some(key.clone());
            self.api_key = Some(key);
        }
        if let Some(m) = model {
            file_cfg.model = Some(m.clone());
            self.model = m;
        }

        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }

        let toml_str =
            toml::to_string_pretty(&file_cfg).context("failed to serialize config to TOML")?;
        fs::write(&self.config_path, toml_str)
            .with_context(|| format!("failed to write {}", self.config_path.display()))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::Permissions::from_mode(0o600);
            let _ = fs::set_permissions(&self.config_path, perms);
        }

        Ok(())
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.home_dir)
            .with_context(|| format!("failed to create {}", self.home_dir.display()))?;
        fs::create_dir_all(&self.sessions_dir)
            .with_context(|| format!("failed to create {}", self.sessions_dir.display()))?;
        Ok(())
    }
}

fn resolve_lenny_home() -> Result<PathBuf> {
    if let Some(custom) = non_empty_env("LENNY_HOME") {
        return Ok(PathBuf::from(custom));
    }
    let home = dirs::home_dir().context("could not determine user home directory")?;
    Ok(home.join(".lenny"))
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn load_file_config(path: &Path) -> Result<FileConfig> {
    if !path.exists() {
        return Ok(FileConfig::default());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read config file {}", path.display()))?;
    let parsed: FileConfig = toml::from_str(&raw)
        .with_context(|| format!("failed to parse TOML config {}", path.display()))?;
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn loads_toml_config_and_applies_cli_overrides() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("config.toml");
        fs::write(
            &cfg_path,
            r#"
base_url = "http://localhost:11434/v1"
model = "qwen2.5-coder"
max_turns = 20
shell_timeout_secs = 45
max_output_bytes = 32768
"#,
        )
        .unwrap();

        let cli = Cli {
            prompt: None,
            model: Some("override-model".to_string()),
            base_url: None,
            api: None,
            api_key: Some("test-key".to_string()),
            system: None,
            config: Some(cfg_path),
            resume: None,
            yes: true,
            max_turns: None,
            timeout: Some(10),
        };

        let cfg = Config::load(&cli).unwrap();
        assert_eq!(cfg.model, "override-model");
        assert_eq!(cfg.api_mode, ApiMode::ChatCompletions);
        assert_eq!(cfg.api_key.as_deref(), Some("test-key"));
        assert_eq!(cfg.max_turns, 20);
        assert_eq!(cfg.shell_timeout_secs, 10);
        assert_eq!(cfg.max_output_bytes, 32768);
        assert!(cfg.auto_approve);
    }

    #[test]
    fn saves_credentials_and_preserves_existing_settings() {
        let dir = TempDir::new().unwrap();
        let cfg_path = dir.path().join("config.toml");
        fs::write(&cfg_path, "max_turns = 25\n").unwrap();

        let cli = Cli {
            prompt: None,
            model: None,
            base_url: None,
            api: None,
            api_key: None,
            system: None,
            config: Some(cfg_path.clone()),
            resume: None,
            yes: false,
            max_turns: None,
            timeout: None,
        };

        let mut cfg = Config::load(&cli).unwrap();
        assert_eq!(cfg.api_mode, ApiMode::Responses);
        cfg.save_credentials(
            Some("https://openrouter.ai/api/v1".to_string()),
            Some(ApiMode::ChatCompletions),
            Some("sk-or-test-123456".to_string()),
            Some("anthropic/claude-sonnet-4".to_string()),
        )
        .unwrap();

        let reloaded = load_file_config(&cfg_path).unwrap();
        assert_eq!(
            reloaded.base_url.as_deref(),
            Some("https://openrouter.ai/api/v1")
        );
        assert_eq!(reloaded.api, Some(ApiMode::ChatCompletions));
        assert_eq!(reloaded.api_key.as_deref(), Some("sk-or-test-123456"));
        assert_eq!(
            reloaded.model.as_deref(),
            Some("anthropic/claude-sonnet-4")
        );
        assert_eq!(reloaded.max_turns, Some(25));
    }

    #[test]
    fn infers_api_mode_from_endpoint_suffix_and_host() {
        assert_eq!(
            ApiMode::default_for_base_url("https://api.openai.com/v1"),
            ApiMode::Responses
        );
        assert_eq!(
            ApiMode::default_for_base_url("https://proxy.example.com/v1/responses"),
            ApiMode::Responses
        );
        assert_eq!(
            ApiMode::default_for_base_url("https://api.openai.com/v1/chat/completions"),
            ApiMode::ChatCompletions
        );
        assert_eq!(
            ApiMode::default_for_base_url("http://localhost:11434/v1"),
            ApiMode::ChatCompletions
        );
    }
}
