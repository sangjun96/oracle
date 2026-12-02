mod agent;
mod cli;
mod config;
mod provider;
mod repl;
mod session;
mod tool;
mod types;

use anyhow::Result;
use clap::Parser;

use crate::agent::Agent;
use crate::cli::Cli;
use crate::config::Config;
use crate::provider::build_provider;
use crate::session::Session;
use crate::tool::Tool;
use crate::tool::shell::RunShellTool;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut config = Config::load(&cli)?;
    config.ensure_dirs()?;

    let mut session = match &cli.resume {
        Some(target) => Session::load(&config.sessions_dir, target)?,
        None => Session::create(&config.sessions_dir, &config.model)?,
    };

    let provider = build_provider(&config)?;
    let tools: Vec<Box<dyn Tool>> = vec![Box::new(RunShellTool::new(
        config.shell_timeout_secs,
        config.max_output_bytes,
    ))];

    let mut agent = Agent::new(
        provider,
        tools,
        config.model.clone(),
        config.system_prompt.clone(),
        config.max_turns,
        config.auto_approve,
    );

    if let Some(prompt) = &cli.prompt {
        repl::run_turn_with_ctrl_c(&mut agent, &mut session, prompt).await?;
    } else {
        repl::run_repl(&mut agent, &mut session, &mut config).await?;
    }

    Ok(())
}
