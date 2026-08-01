use std::future;
use std::path::PathBuf;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate,
    ConfigOptionUpdate, ContentBlock, ContentChunk, Cost, Implementation, InitializeResponse,
    LoadSessionResponse, McpCapabilities, NewSessionResponse, PermissionOption,
    PermissionOptionKind, Plan, PlanEntry, PlanEntryPriority, PlanEntryStatus, PromptCapabilities,
    PromptResponse, RequestPermissionRequest, SessionAdditionalDirectoriesCapabilities,
    SessionCapabilities, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOption, SessionNotification, SessionUpdate, SetSessionConfigOptionResponse,
    StopReason, TextContent, ToolCall, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
    ToolKind, UnstructuredCommandInput, UsageUpdate,
};
use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, ValueEnum};
#[cfg(target_os = "linux")]
use command::blocking::Command;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter, Lines, Stdin, Stdout};

const SESSION_ID: &str = "fixture-session";

struct FixtureConfig {
    model: &'static str,
    thinking: bool,
}

impl Default for FixtureConfig {
    fn default() -> Self {
        Self {
            model: "fixture-fast",
            thinking: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum Behavior {
    #[default]
    Normal,
    MalformedOnPrompt,
    EofOnPrompt,
    HangOnInitialize,
    HangOnAuthentication,
    HangOnNewSession,
    NoLoadCapability,
    FailOnLoad,
    HangOnPrompt,
}

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, value_enum, default_value_t)]
    behavior: Behavior,

    /// Optional test-only path that receives this fixture's process ID.
    #[arg(long)]
    pid_file: Option<PathBuf>,

    /// Optional test-only path that records whether forbidden keys reached the fixture.
    #[arg(long)]
    env_report_file: Option<PathBuf>,

    /// Optional Linux-only path that receives a deliberately orphaned descendant PID.
    #[cfg(target_os = "linux")]
    #[arg(long)]
    descendant_pid_file: Option<PathBuf>,

    /// Emit adapter-controlled sensitive text on stderr for redaction tests.
    #[arg(long)]
    emit_sensitive_stderr: bool,

    /// Optional test-only path that captures received JSON-RPC requests.
    #[arg(long)]
    request_report_file: Option<PathBuf>,

    #[arg(long)]
    image_capability: bool,

    #[arg(long)]
    embedded_context_capability: bool,

    #[arg(long)]
    additional_directories_capability: bool,

    #[arg(long)]
    mcp_http_capability: bool,

    #[arg(long)]
    mcp_sse_capability: bool,

    #[arg(long)]
    commands_before_session: bool,

    #[arg(long)]
    commands_during_load: bool,

    #[arg(long)]
    commands_during_prompt: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(pid_file) = &args.pid_file {
        std::fs::write(pid_file, std::process::id().to_string())
            .with_context(|| format!("write fixture PID to {}", pid_file.display()))?;
    }
    if let Some(env_report_file) = &args.env_report_file {
        let report = json!({
            "openaiApiKeyPresent": std::env::var_os("OPENAI_API_KEY").is_some(),
            "codexApiKeyPresent": std::env::var_os("CODEX_API_KEY").is_some(),
            "warpApiKeyPresent": std::env::var_os("WARP_API_KEY").is_some(),
            "warpAccessTokenPresent": std::env::var_os("WARP_ACCESS_TOKEN").is_some(),
            "unrelatedSecretPresent": std::env::var_os("ACP_UNRELATED_SECRET").is_some(),
        });
        std::fs::write(env_report_file, serde_json::to_vec(&report)?).with_context(|| {
            format!(
                "write fixture environment report to {}",
                env_report_file.display()
            )
        })?;
    }
    #[cfg(target_os = "linux")]
    if let Some(descendant_pid_file) = &args.descendant_pid_file {
        spawn_linux_descendant(descendant_pid_file)?;
    }
    if args.emit_sensitive_stderr {
        eprintln!("fixture-secret prompt-secret /home/alice/private session-secret");
    }

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    let mut writer = BufWriter::new(stdout);
    let mut fixture_config = FixtureConfig::default();
    let mut request_report = Vec::new();

    while let Some(line) = lines.next_line().await.context("read ACP request")? {
        let message: Value = serde_json::from_str(&line).context("parse ACP request")?;
        request_report.push(message.clone());
        if let Some(path) = &args.request_report_file {
            std::fs::write(path, serde_json::to_vec(&request_report)?)
                .with_context(|| format!("write fixture request report to {}", path.display()))?;
        }
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fixture expected a JSON-RPC method"))?;
        let id = message.get("id").cloned();

        match method {
            "initialize" => {
                if matches!(args.behavior, Behavior::HangOnInitialize) {
                    future::pending::<()>().await;
                }
                let capabilities = AgentCapabilities::new()
                    .load_session(!matches!(args.behavior, Behavior::NoLoadCapability))
                    .prompt_capabilities(
                        PromptCapabilities::new()
                            .image(args.image_capability)
                            .embedded_context(args.embedded_context_capability),
                    )
                    .session_capabilities(
                        SessionCapabilities::new().additional_directories(
                            args.additional_directories_capability
                                .then(SessionAdditionalDirectoriesCapabilities::new),
                        ),
                    )
                    .mcp_capabilities(
                        McpCapabilities::new()
                            .http(args.mcp_http_capability)
                            .sse(args.mcp_sse_capability),
                    );
                let result = InitializeResponse::new(ProtocolVersion::V1)
                    .agent_capabilities(capabilities)
                    .agent_info(Implementation::new("warp-acp-echo-fixture", "0.1.0"));
                write_response(&mut writer, required_id(id, method)?, result).await?;
            }
            "authentication/status" => {
                if matches!(args.behavior, Behavior::HangOnAuthentication) {
                    future::pending::<()>().await;
                }
                write_response(
                    &mut writer,
                    required_id(id, method)?,
                    json!({ "type": "chat-gpt", "email": "fixture@example.invalid" }),
                )
                .await?;
            }
            "session/new" => {
                if matches!(args.behavior, Behavior::HangOnNewSession) {
                    future::pending::<()>().await;
                }
                if args.commands_before_session {
                    write_available_commands(&mut writer, "before-session").await?;
                }
                let response = response_with_config_options(
                    NewSessionResponse::new(SESSION_ID),
                    &fixture_config,
                )?;
                write_response(&mut writer, required_id(id, method)?, response).await?;
            }
            "session/load" => {
                if message.pointer("/params/sessionId").and_then(Value::as_str) != Some(SESSION_ID)
                {
                    bail!("fixture received an unexpected session ID");
                }
                if matches!(args.behavior, Behavior::FailOnLoad) {
                    write_error(
                        &mut writer,
                        required_id(id, method)?,
                        -32000,
                        "fixture load failure",
                    )
                    .await?;
                    continue;
                }
                write_session_update(
                    &mut writer,
                    SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("fixture loaded history"),
                    ))),
                )
                .await?;
                if args.commands_during_load {
                    write_available_commands(&mut writer, "during-load").await?;
                }
                let response =
                    response_with_config_options(LoadSessionResponse::new(), &fixture_config)?;
                write_response(&mut writer, required_id(id, method)?, response).await?;
            }
            "session/set_mode" => {
                write_response(&mut writer, required_id(id, method)?, json!({})).await?;
            }
            "session/set_config_option" => {
                set_config_option(&message, &mut fixture_config)?;
                let response = response_with_config_options(
                    SetSessionConfigOptionResponse::new(fixture_config_options(&fixture_config)),
                    &fixture_config,
                )?;
                write_response(&mut writer, required_id(id, method)?, response).await?;
            }
            "session/prompt" => match args.behavior {
                Behavior::Normal | Behavior::NoLoadCapability => {
                    handle_prompt(
                        &message,
                        required_id(id, method)?,
                        &mut lines,
                        &mut writer,
                        &mut fixture_config,
                        args.commands_during_prompt,
                    )
                    .await?;
                }
                Behavior::MalformedOnPrompt => {
                    writer.write_all(b"{malformed-json\n").await?;
                    writer.flush().await?;
                    return Ok(());
                }
                Behavior::EofOnPrompt => return Ok(()),
                Behavior::HangOnPrompt => future::pending::<()>().await,
                Behavior::HangOnInitialize
                | Behavior::HangOnAuthentication
                | Behavior::HangOnNewSession
                | Behavior::FailOnLoad => {
                    bail!("handshake-only fixture behavior reached session/prompt")
                }
            },
            other => bail!("fixture received unsupported method {other}"),
        }
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn spawn_linux_descendant(pid_file: &PathBuf) -> Result<()> {
    let descendant = Command::new("/bin/sh")
        .args(["-c", "while :; do sleep 60; done"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("spawn fixture descendant")?;
    std::fs::write(pid_file, descendant.id().to_string())
        .with_context(|| format!("write fixture descendant PID to {}", pid_file.display()))?;
    // The transport owns the entire process group. Forgetting this handle lets the
    // test verify that group cleanup, rather than Rust `Child` ownership, reaps it.
    std::mem::forget(descendant);
    Ok(())
}

async fn handle_prompt(
    message: &Value,
    request_id: Value,
    lines: &mut Lines<BufReader<Stdin>>,
    writer: &mut BufWriter<Stdout>,
    fixture_config: &mut FixtureConfig,
    commands_during_prompt: bool,
) -> Result<()> {
    let prompt = message
        .pointer("/params/prompt/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default();

    write_session_update(
        writer,
        SessionUpdate::AgentThoughtChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            "fixture thought",
        )))),
    )
    .await?;

    if commands_during_prompt {
        write_available_commands(writer, "during-prompt").await?;
    }

    if prompt.contains("permission") {
        let permission_result = request_permission(lines, writer).await?;
        write_session_update(
            writer,
            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                TextContent::new(permission_result),
            ))),
        )
        .await?;
        write_response(writer, request_id, PromptResponse::new(StopReason::EndTurn)).await?;
        return Ok(());
    }

    if prompt.contains("overflow event queue") {
        // The thought update above plus these 64 text updates exceed the
        // production runtime's 64-entry update channel by exactly one.
        for index in 0..64 {
            write_session_update(
                writer,
                SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                    TextContent::new(format!("overflow update {index}")),
                ))),
            )
            .await?;
        }
        wait_for_cancel(lines).await?;
        write_response(
            writer,
            request_id,
            PromptResponse::new(StopReason::Cancelled),
        )
        .await?;
        return Ok(());
    }

    if prompt.contains("fill event queue") {
        // The production runtime's update channel holds 64 entries. The thought
        // update above plus these 63 text updates fill it exactly without
        // triggering overflow, allowing cancellation to prove that terminal
        // control and process reaping do not depend on update consumption.
        for index in 0..63 {
            write_session_update(
                writer,
                SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                    TextContent::new(format!("queued update {index}")),
                ))),
            )
            .await?;
        }
        wait_for_cancel(lines).await?;
        write_response(
            writer,
            request_id,
            PromptResponse::new(StopReason::Cancelled),
        )
        .await?;
        return Ok(());
    }

    if prompt.contains("cancel") {
        wait_for_cancel(lines).await?;
        write_response(
            writer,
            request_id,
            PromptResponse::new(StopReason::Cancelled),
        )
        .await?;
        return Ok(());
    }

    if prompt.contains("normalize") {
        write_normalization_updates(writer).await?;
    }

    if prompt.contains("config update") {
        fixture_config.model = "fixture-smart";
        fixture_config.thinking = true;
        write_session_update(
            writer,
            SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(fixture_config_options(
                fixture_config,
            ))),
        )
        .await?;
    }

    write_session_update(
        writer,
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            format!("echo: {prompt}"),
        )))),
    )
    .await?;
    write_response(writer, request_id, PromptResponse::new(StopReason::EndTurn)).await
}

fn fixture_config_options(config: &FixtureConfig) -> Vec<SessionConfigOption> {
    vec![
        SessionConfigOption::select(
            "fixture-model",
            "Fixture model",
            config.model,
            vec![
                SessionConfigSelectOption::new("fixture-fast", "Fixture Fast")
                    .description("Fast fixture model"),
                SessionConfigSelectOption::new("fixture-smart", "Fixture Smart")
                    .description("Smart fixture model"),
            ],
        )
        .description("Model used by the deterministic fixture")
        .category(SessionConfigOptionCategory::Model),
        SessionConfigOption::boolean("fixture-thinking", "Fixture thinking", config.thinking)
            .description("Enable deterministic fixture reasoning")
            .category(SessionConfigOptionCategory::Other("_fixture".to_owned())),
    ]
}

fn response_with_config_options(response: impl Serialize, config: &FixtureConfig) -> Result<Value> {
    let mut response = serde_json::to_value(response)?;
    let mut config_options = serde_json::to_value(fixture_config_options(config))?
        .as_array()
        .cloned()
        .expect("fixture configuration options serialize as an array");
    config_options.push(json!({
        "id": "fixture-future-option",
        "name": "Fixture future option",
        "description": "Unsupported fixture option kind",
        "category": "thought_level",
        "type": "slider",
        "currentValue": 2,
        "options": [],
    }));
    response["configOptions"] = Value::Array(config_options);
    Ok(response)
}

fn set_config_option(message: &Value, config: &mut FixtureConfig) -> Result<()> {
    if message.pointer("/params/sessionId").and_then(Value::as_str) != Some(SESSION_ID) {
        bail!("fixture received an unexpected session ID for configuration update");
    }
    let config_id = message.pointer("/params/configId").and_then(Value::as_str);
    let kind = message.pointer("/params/type").and_then(Value::as_str);
    let value = message.pointer("/params/value");
    match (config_id, kind, value) {
        (Some("fixture-model"), None, Some(Value::String(value)))
            if value == "fixture-fast" || value == "fixture-smart" =>
        {
            config.model = if value == "fixture-fast" {
                "fixture-fast"
            } else {
                "fixture-smart"
            };
        }
        (Some("fixture-thinking"), Some("boolean"), Some(Value::Bool(value))) => {
            config.thinking = *value;
        }
        _ => bail!("fixture received an invalid session configuration update"),
    }
    Ok(())
}

async fn write_normalization_updates(writer: &mut BufWriter<Stdout>) -> Result<()> {
    write_session_update(
        writer,
        SessionUpdate::Plan(Plan::new(vec![
            PlanEntry::new(
                "Inspect the fixture",
                PlanEntryPriority::High,
                PlanEntryStatus::Completed,
            ),
            PlanEntry::new(
                "Report normalized output",
                PlanEntryPriority::Medium,
                PlanEntryStatus::InProgress,
            ),
        ])),
    )
    .await?;
    write_session_update(
        writer,
        SessionUpdate::ToolCall(
            ToolCall::new("fixture-normalize-tool", "Normalize fixture output")
                .kind(ToolKind::Execute)
                .status(ToolCallStatus::InProgress)
                .raw_input(json!({"secretInput": "fixture raw input"}))
                .raw_output(json!({"secretOutput": "fixture initial output"}))
                .meta(serde_json::Map::from_iter([(
                    "fixtureMeta".to_owned(),
                    json!("fixture initial metadata"),
                )])),
        ),
    )
    .await?;
    write_session_update(
        writer,
        SessionUpdate::ToolCallUpdate(
            ToolCallUpdate::new(
                "fixture-normalize-tool",
                ToolCallUpdateFields::new()
                    .status(ToolCallStatus::Completed)
                    .content(vec!["fixture tool output".into()])
                    .raw_input(json!({"secretInput": "fixture replacement input"}))
                    .raw_output(json!({"secretOutput": "fixture replacement output"})),
            )
            .meta(serde_json::Map::from_iter([(
                "fixtureMeta".to_owned(),
                json!("fixture update metadata"),
            )])),
        ),
    )
    .await?;
    write_session_update(
        writer,
        SessionUpdate::UsageUpdate(UsageUpdate::new(128, 4096).cost(Cost::new(0.0, "USD"))),
    )
    .await
}

async fn write_available_commands(writer: &mut BufWriter<Stdout>, phase: &str) -> Result<()> {
    write_session_update(
        writer,
        SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![
            AvailableCommand::new(
                format!("fixture-{phase}"),
                format!("Fixture command published {phase}"),
            )
            .input(AvailableCommandInput::Unstructured(
                UnstructuredCommandInput::new("optional input"),
            )),
        ])),
    )
    .await
}

async fn request_permission(
    lines: &mut Lines<BufReader<Stdin>>,
    writer: &mut BufWriter<Stdout>,
) -> Result<String> {
    let tool_call = ToolCallUpdate::new(
        "fixture-tool",
        ToolCallUpdateFields::new()
            .title("Fixture tool")
            .status(ToolCallStatus::Pending),
    );
    let request = RequestPermissionRequest::new(
        SESSION_ID,
        tool_call,
        vec![
            PermissionOption::new("allow-once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject-once", "Reject", PermissionOptionKind::RejectOnce),
        ],
    );
    write_json(
        writer,
        json!({
            "jsonrpc": "2.0",
            "id": "fixture-permission-1",
            "method": "session/request_permission",
            "params": request,
        }),
    )
    .await?;

    while let Some(line) = lines
        .next_line()
        .await
        .context("read permission response")?
    {
        let response: Value = serde_json::from_str(&line).context("parse permission response")?;
        if response.get("id") == Some(&Value::String("fixture-permission-1".to_owned())) {
            if response.get("error").is_some() {
                bail!("client returned an error for the fixture permission request");
            }
            let outcome = response
                .pointer("/result/outcome/outcome")
                .and_then(Value::as_str);
            let option_id = response
                .pointer("/result/outcome/optionId")
                .and_then(Value::as_str);
            return match (outcome, option_id) {
                (Some("selected"), Some("allow-once")) => Ok("permission granted".to_owned()),
                (Some("selected"), Some("reject-once")) => Ok("permission denied".to_owned()),
                (Some("cancelled"), None) => Ok("permission cancelled".to_owned()),
                _ => bail!("client returned an invalid permission outcome"),
            };
        }
    }

    bail!("client closed before answering the fixture permission request")
}

async fn wait_for_cancel(lines: &mut Lines<BufReader<Stdin>>) -> Result<()> {
    while let Some(line) = lines.next_line().await.context("read cancellation")? {
        let notification: Value = serde_json::from_str(&line).context("parse cancellation")?;
        if notification.get("method").and_then(Value::as_str) == Some("session/cancel") {
            return Ok(());
        }
    }
    bail!("client closed before sending session/cancel")
}

async fn write_session_update(writer: &mut BufWriter<Stdout>, update: SessionUpdate) -> Result<()> {
    write_json(
        writer,
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": SessionNotification::new(SESSION_ID, update),
        }),
    )
    .await
}

async fn write_response(
    writer: &mut BufWriter<Stdout>,
    id: Value,
    result: impl Serialize,
) -> Result<()> {
    write_json(
        writer,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
    .await
}

async fn write_error(
    writer: &mut BufWriter<Stdout>,
    id: Value,
    code: i64,
    message: &str,
) -> Result<()> {
    write_json(
        writer,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            },
        }),
    )
    .await
}

async fn write_json(writer: &mut BufWriter<Stdout>, message: Value) -> Result<()> {
    let mut encoded = serde_json::to_vec(&message)?;
    encoded.push(b'\n');
    writer.write_all(&encoded).await?;
    writer.flush().await?;
    Ok(())
}

fn required_id(id: Option<Value>, method: &str) -> Result<Value> {
    id.ok_or_else(|| anyhow!("fixture expected request ID for {method}"))
}
