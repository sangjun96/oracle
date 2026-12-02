use std::io::{self, IsTerminal, Write};
use std::process::Command;

use anyhow::Result;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;
use tokio_util::sync::CancellationToken;

use crate::agent::{Agent, ApprovalDecision};
use crate::config::{ApiMode, Config};
use crate::provider::build_provider;
use crate::session::Session;

pub fn prompt_approval(description: &str) -> ApprovalDecision {
    eprintln!("\n[approve?] {description}");
    eprint!("Execute? [y/N/a(lways)]: ");
    let _ = io::stderr().flush();

    let mut input = String::new();
    if io::stdin().read_line(&mut input).is_err() {
        return ApprovalDecision::Deny;
    }

    match input.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => ApprovalDecision::Allow,
        "a" | "always" => ApprovalDecision::AllowAll,
        _ => ApprovalDecision::Deny,
    }
}

pub async fn run_turn_with_ctrl_c(
    agent: &mut Agent,
    session: &mut Session,
    prompt: &str,
) -> Result<()> {
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    let ctrl_c_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            cancel_clone.cancel();
        }
    });

    let result = agent
        .run_turn(session, prompt, cancel, prompt_approval)
        .await;

    ctrl_c_task.abort();
    result
}

pub async fn run_repl(
    agent: &mut Agent,
    session: &mut Session,
    config: &mut Config,
) -> Result<()> {
    let mut rl = DefaultEditor::new()?;
    if config.history_path.exists() {
        let _ = rl.load_history(&config.history_path);
    }

    eprintln!(
        "lenny ready | api: {} | model: {} | session: {}",
        config.api_mode.as_str(),
        agent.model,
        session.id
    );
    if config.api_key.is_none() {
        eprintln!("No API key configured. Run /login to set your API credentials.");
    }
    eprintln!("Type /help for commands, Ctrl+C to cancel a response, /exit or Ctrl+D to quit.\n");

    loop {
        match rl.readline("lenny> ") {
            Ok(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                // Never persist inline API keys passed to `/login <key>` in history.txt.
                if trimmed.starts_with("/login ") {
                    let _ = rl.add_history_entry("/login");
                } else {
                    let _ = rl.add_history_entry(trimmed);
                }

                if trimmed.starts_with('/') {
                    match handle_slash_command(trimmed, agent, session, config) {
                        Ok(CommandAction::Continue) => continue,
                        Ok(CommandAction::Exit) => break,
                        Err(err) => {
                            eprintln!("[error] {err:#}");
                            continue;
                        }
                    }
                }

                if let Err(err) = run_turn_with_ctrl_c(agent, session, trimmed).await {
                    eprintln!("[error] {err:#}");
                }
            }
            Err(ReadlineError::Interrupted) => {
                // Ctrl+C at idle prompt: start a fresh line
                continue;
            }
            Err(ReadlineError::Eof) => {
                break;
            }
            Err(err) => {
                eprintln!("[readline error] {err}");
                break;
            }
        }
    }

    let _ = rl.save_history(&config.history_path);
    Ok(())
}

enum CommandAction {
    Continue,
    Exit,
}

fn handle_slash_command(
    input: &str,
    agent: &mut Agent,
    session: &mut Session,
    config: &mut Config,
) -> Result<CommandAction> {
    let mut parts = input.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

    match cmd {
        "/exit" | "/quit" => Ok(CommandAction::Exit),
        "/help" => {
            eprintln!("Commands:");
            eprintln!("  /login [api_key]       Configure API base URL, API key, and model");
            eprintln!("  /help                  Show this help message");
            eprintln!("  /clear                 Start a new empty session");
            eprintln!("  /sessions              List saved sessions");
            eprintln!("  /resume [id|latest]    Switch to a saved session");
            eprintln!("  /model [name]          Show or change the active model");
            eprintln!("  /exit                  Quit lenny");
            eprintln!(
                "\nCurrent: base_url={}, api={}, model={}, api_key={}, session={}, auto_approve={}",
                config.base_url,
                config.api_mode.as_str(),
                agent.model,
                mask_key(config.api_key.as_deref()),
                session.id,
                agent.auto_approve
            );
            Ok(CommandAction::Continue)
        }
        "/login" => {
            handle_login(arg, agent, config)?;
            Ok(CommandAction::Continue)
        }
        "/clear" => {
            *session = Session::create(&config.sessions_dir, &agent.model)?;
            eprintln!("Started new session: {}", session.id);
            Ok(CommandAction::Continue)
        }
        "/sessions" => {
            let list = Session::list(&config.sessions_dir)?;
            if list.is_empty() {
                eprintln!("No saved sessions.");
            } else {
                for s in list.iter().take(20) {
                    let marker = if s.id == session.id { "*" } else { " " };
                    eprintln!(
                        "{marker} {}  ({} msgs)  {}",
                        s.id, s.message_count, s.preview
                    );
                }
            }
            Ok(CommandAction::Continue)
        }
        "/resume" => {
            let target = arg.unwrap_or("latest");
            let loaded = Session::load(&config.sessions_dir, target)?;
            eprintln!(
                "Resumed session: {} ({} messages)",
                loaded.id,
                loaded.messages.len()
            );
            *session = loaded;
            Ok(CommandAction::Continue)
        }
        "/model" => {
            if let Some(new_model) = arg {
                agent.model = new_model.to_string();
                config.model = new_model.to_string();
                eprintln!("Switched model to: {}", agent.model);
            } else {
                eprintln!("Current model: {}", agent.model);
            }
            Ok(CommandAction::Continue)
        }
        _ => {
            eprintln!("Unknown command: {cmd}. Type /help for available commands.");
            Ok(CommandAction::Continue)
        }
    }
}

fn handle_login(inline_key: Option<&str>, agent: &mut Agent, config: &mut Config) -> Result<()> {
    let (new_base_url, new_api_mode, new_api_key, new_model) = if let Some(key) = inline_key {
        (None, None, Some(key.to_string()), None)
    } else {
        eprintln!("Configure API credentials (press Enter to keep current value):");

        let base_url_input = prompt_line(&format!("  API Base URL [{}]: ", config.base_url))?;
        let new_base_url = non_empty(base_url_input);

        let api_mode_input = prompt_line(&format!(
            "  API Mode (responses/chat) [{}]: ",
            config.api_mode.as_str()
        ))?;
        let new_api_mode = match non_empty(api_mode_input) {
            Some(raw) => Some(ApiMode::parse(&raw)?),
            None => None,
        };

        let key_label = mask_key(config.api_key.as_deref());
        let api_key_input = prompt_secret(&format!("  API Key [{key_label}]: "))?;
        let new_api_key = non_empty(api_key_input);

        let model_input = prompt_line(&format!("  Model [{}]: ", agent.model))?;
        let new_model = non_empty(model_input);

        (new_base_url, new_api_mode, new_api_key, new_model)
    };

    if new_base_url.is_none()
        && new_api_mode.is_none()
        && new_api_key.is_none()
        && new_model.is_none()
    {
        eprintln!("No changes made.");
        return Ok(());
    }

    config.save_credentials(new_base_url, new_api_mode, new_api_key, new_model)?;

    let provider = build_provider(config)?;
    agent.set_provider(provider);
    agent.model = config.model.clone();

    eprintln!(
        "Saved to {} | base_url: {} | api: {} | model: {} | api_key: {}",
        config.config_path.display(),
        config.base_url,
        config.api_mode.as_str(),
        agent.model,
        mask_key(config.api_key.as_deref())
    );
    Ok(())
}

fn prompt_line(label: &str) -> Result<String> {
    eprint!("{label}");
    io::stderr().flush()?;
    let mut buf = String::new();
    io::stdin().read_line(&mut buf)?;
    Ok(buf.trim().to_string())
}

fn prompt_secret(label: &str) -> Result<String> {
    eprint!("{label}");
    io::stderr().flush()?;

    let _guard = EchoOffGuard::enable();
    let mut buf = String::new();
    let read_res = io::stdin().read_line(&mut buf);
    drop(_guard);

    if io::stdin().is_terminal() {
        eprintln!();
    }
    read_res?;
    Ok(buf.trim().to_string())
}

struct EchoOffGuard {
    active: bool,
}

impl EchoOffGuard {
    fn enable() -> Self {
        #[cfg(unix)]
        if io::stdin().is_terminal() {
            let ok = Command::new("stty")
                .arg("-echo")
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            return Self { active: ok };
        }
        Self { active: false }
    }
}

impl Drop for EchoOffGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.active {
            let _ = Command::new("stty").arg("echo").status();
        }
    }
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

fn mask_key(key: Option<&str>) -> String {
    let Some(k) = key else {
        return "not set".to_string();
    };
    let chars: Vec<char> = k.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}...{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_api_keys_safely() {
        assert_eq!(mask_key(None), "not set");
        assert_eq!(mask_key(Some("short")), "****");
        assert_eq!(mask_key(Some("sk-1234567890abcd")), "sk-1...abcd");
    }
}
