use std::path::PathBuf;
use std::time::Duration;

use acp_client::{
    LoadProbeReport, ProbeAuthStatus, ProbeOptions, ProbeReport, run_load_probe, run_probe,
};
use agent_client_protocol::AcpAgentConfig;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, AuthMethod, Implementation, PermissionOptionKind, RequestPermissionRequest,
    SessionConfigOption, SessionModeState, SessionUpdate, StopReason,
};
use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(about = "Probe an ACP agent over stdio with the official Rust SDK")]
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

    /// Set the session mode after creating or loading the session.
    #[arg(long)]
    session_mode: Option<String>,

    /// Query codex-acp's sanitized authentication/status extension.
    #[arg(long)]
    query_authentication_status: bool,

    /// After the first process exits, load its session in a new process and send this prompt.
    #[arg(long)]
    restart_load_prompt: Option<String>,

    /// Send session/cancel after this many milliseconds.
    #[arg(long)]
    cancel_after_ms: Option<u64>,

    /// Bound each complete probe, including process shutdown.
    #[arg(long, default_value_t = 30)]
    timeout_seconds: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    reject_api_key_environment()?;

    let cwd = match args.cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir().context("determine probe working directory")?,
    };
    if !cwd.is_absolute() {
        bail!("--cwd must be absolute: {}", cwd.display());
    }

    let mut options = ProbeOptions::new(cwd, args.prompt);
    options.session_mode = args.session_mode;
    options.query_authentication_status = args.query_authentication_status;
    options.cancel_after = args.cancel_after_ms.map(Duration::from_millis);
    options.timeout = Duration::from_secs(args.timeout_seconds);

    let config = AcpAgentConfig::new(args.command).args(args.args);
    let report = run_probe(config.clone(), options.clone()).await?;
    let restart_load = if let Some(prompt) = args.restart_load_prompt {
        let mut load_options = options;
        load_options.prompt = prompt;
        load_options.cancel_after = None;
        Some(
            run_load_probe(config, report.session.session_id.clone(), load_options)
                .await
                .context("load session in a fresh ACP process")?,
        )
    } else {
        None
    };
    let summary = ProbeSummary::new(&report, restart_load.as_ref());
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

#[derive(Serialize)]
struct ProbeSummary<'a> {
    protocol_version: u16,
    agent_info: Option<&'a Implementation>,
    agent_capabilities: &'a AgentCapabilities,
    auth_methods: &'a [AuthMethod],
    active_auth_status: Option<&'a ProbeAuthStatus>,
    session_modes: Option<&'a SessionModeState>,
    session_config_options: Option<&'a [SessionConfigOption]>,
    update_kinds: Vec<&'static str>,
    permission_options: Vec<PermissionOptionSummary<'a>>,
    stop_reason: &'a StopReason,
    restart_load: Option<LoadProbeSummary<'a>>,
}

impl<'a> ProbeSummary<'a> {
    fn new(report: &'a ProbeReport, restart_load: Option<&'a LoadProbeReport>) -> Self {
        Self {
            protocol_version: report.initialize.protocol_version.as_u16(),
            agent_info: report.initialize.agent_info.as_ref(),
            agent_capabilities: &report.initialize.agent_capabilities,
            auth_methods: &report.initialize.auth_methods,
            active_auth_status: report.auth_status.as_ref(),
            session_modes: report.session.modes.as_ref(),
            session_config_options: report.session.config_options.as_deref(),
            update_kinds: report.updates.iter().map(update_kind).collect(),
            permission_options: permission_options(&report.permission_requests),
            stop_reason: &report.prompt.stop_reason,
            restart_load: restart_load.map(LoadProbeSummary::new),
        }
    }
}

#[derive(Serialize)]
struct LoadProbeSummary<'a> {
    protocol_version: u16,
    active_auth_status: Option<&'a ProbeAuthStatus>,
    session_modes: Option<&'a SessionModeState>,
    session_config_options: Option<&'a [SessionConfigOption]>,
    update_kinds: Vec<&'static str>,
    permission_options: Vec<PermissionOptionSummary<'a>>,
    stop_reason: &'a StopReason,
}

impl<'a> LoadProbeSummary<'a> {
    fn new(report: &'a LoadProbeReport) -> Self {
        Self {
            protocol_version: report.initialize.protocol_version.as_u16(),
            active_auth_status: report.auth_status.as_ref(),
            session_modes: report.load.modes.as_ref(),
            session_config_options: report.load.config_options.as_deref(),
            update_kinds: report.updates.iter().map(update_kind).collect(),
            permission_options: permission_options(&report.permission_requests),
            stop_reason: &report.prompt.stop_reason,
        }
    }
}

#[derive(Serialize)]
struct PermissionOptionSummary<'a> {
    option_id: String,
    name: &'a str,
    kind: &'a PermissionOptionKind,
}

fn permission_options(requests: &[RequestPermissionRequest]) -> Vec<PermissionOptionSummary<'_>> {
    requests
        .iter()
        .flat_map(|request| &request.options)
        .map(|option| PermissionOptionSummary {
            option_id: option.option_id.to_string(),
            name: &option.name,
            kind: &option.kind,
        })
        .collect()
}

fn update_kind(update: &SessionUpdate) -> &'static str {
    match update {
        SessionUpdate::UserMessageChunk(_) => "user_message_chunk",
        SessionUpdate::AgentMessageChunk(_) => "agent_message_chunk",
        SessionUpdate::AgentThoughtChunk(_) => "agent_thought_chunk",
        SessionUpdate::ToolCall(_) => "tool_call",
        SessionUpdate::ToolCallUpdate(_) => "tool_call_update",
        SessionUpdate::Plan(_) => "plan",
        SessionUpdate::AvailableCommandsUpdate(_) => "available_commands_update",
        SessionUpdate::CurrentModeUpdate(_) => "current_mode_update",
        SessionUpdate::ConfigOptionUpdate(_) => "config_option_update",
        SessionUpdate::SessionInfoUpdate(_) => "session_info_update",
        SessionUpdate::UsageUpdate(_) => "usage_update",
        _ => "unknown",
    }
}

fn reject_api_key_environment() -> Result<()> {
    let openai_key_present = std::env::var_os("OPENAI_API_KEY").is_some();
    let codex_key_present = std::env::var_os("CODEX_API_KEY").is_some();
    if openai_key_present || codex_key_present {
        bail!(
            "refusing to launch the ACP probe while OPENAI_API_KEY or CODEX_API_KEY is present; remove those variables so Codex uses browser-authenticated ChatGPT credentials"
        );
    }
    Ok(())
}
