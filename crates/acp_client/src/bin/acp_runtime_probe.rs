use std::path::PathBuf;

use acp_client::{
    AcpConversationSession, AcpFinishReason, AcpLaunchConfig, AcpPermissionDecision,
    AcpSessionHandle, AcpTurnEvent,
};
use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(about = "Probe an ACP agent through Warp's production subprocess runtime")]
struct Args {
    /// ACP agent executable. It is launched directly, without a shell.
    #[arg(long)]
    command: PathBuf,

    /// One argument passed to the ACP agent executable. May be repeated.
    #[arg(long = "arg", allow_hyphen_values = true)]
    args: Vec<String>,

    /// Absolute working directory supplied to session/new.
    #[arg(long)]
    cwd: Option<PathBuf>,

    /// Prompt sent after initialization and session creation.
    #[arg(long)]
    prompt: String,

    /// Optional second prompt sent through the same live process and session.
    #[arg(long)]
    follow_up_prompt: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let cwd = match args.cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir().context("determine probe working directory")?,
    };
    if !cwd.is_absolute() {
        bail!("--cwd must be absolute: {}", cwd.display());
    }

    let config = AcpLaunchConfig::new(args.command, cwd).args(args.args);
    let session = AcpConversationSession::launch(config)
        .await
        .context("launch production ACP session")?;
    let first_turn = run_turn(&session, args.prompt).await?;
    let follow_up_turn = match args.follow_up_prompt {
        Some(prompt) => Some(run_turn(&session, prompt).await?),
        None => None,
    };
    session.shutdown().await.context("shut down ACP session")?;

    println!(
        "{}",
        serde_json::to_string_pretty(&RuntimeProbeSummary {
            first_turn,
            follow_up_turn,
        })?
    );
    Ok(())
}

async fn run_turn(session: &AcpSessionHandle, prompt: String) -> Result<TurnSummary> {
    let events = session.prompt(prompt).await.context("start ACP prompt")?;
    let mut summary = TurnSummary::default();
    while let Ok(event) = events.recv().await {
        match event {
            AcpTurnEvent::TextDelta(_) => summary.text_updates += 1,
            AcpTurnEvent::ReasoningDelta(_) => summary.reasoning_updates += 1,
            AcpTurnEvent::PlanUpdated(_) => summary.plan_updates += 1,
            AcpTurnEvent::ToolCallUpdated(_) => summary.tool_updates += 1,
            AcpTurnEvent::PermissionRequested(request) => {
                summary.permission_requests += 1;
                session
                    .respond_to_permission(request.request_id, AcpPermissionDecision::Cancelled)
                    .await
                    .context("cancel ACP permission request")?;
            }
            AcpTurnEvent::ConfigOptionsUpdated(_) => summary.config_option_updates += 1,
            AcpTurnEvent::UsageUpdated(_) => summary.usage_updates += 1,
            AcpTurnEvent::Finished(reason) => {
                summary.finish_reason = Some(finish_reason_name(reason));
                return Ok(summary);
            }
            AcpTurnEvent::Failed(failure) => {
                let message = failure.message;
                bail!("{message}")
            }
        }
    }
    bail!("ACP turn event stream ended without a terminal event")
}

fn finish_reason_name(reason: AcpFinishReason) -> &'static str {
    match reason {
        AcpFinishReason::EndTurn => "end_turn",
        AcpFinishReason::MaxTokens => "max_tokens",
        AcpFinishReason::MaxTurnRequests => "max_turn_requests",
        AcpFinishReason::Refusal => "refusal",
        AcpFinishReason::Cancelled => "cancelled",
        AcpFinishReason::Unknown => "unknown",
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct TurnSummary {
    text_updates: usize,
    reasoning_updates: usize,
    plan_updates: usize,
    tool_updates: usize,
    permission_requests: usize,
    config_option_updates: usize,
    usage_updates: usize,
    finish_reason: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeProbeSummary {
    first_turn: TurnSummary,
    follow_up_turn: Option<TurnSummary>,
}
