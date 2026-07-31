use std::future;
use std::path::PathBuf;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, ContentBlock, ContentChunk, Cost, Implementation, InitializeResponse,
    LoadSessionResponse, NewSessionResponse, PermissionOption, PermissionOptionKind, Plan,
    PlanEntry, PlanEntryPriority, PlanEntryStatus, PromptResponse, RequestPermissionRequest,
    SessionNotification, SessionUpdate, StopReason, TextContent, ToolCall, ToolCallStatus,
    ToolCallUpdate, ToolCallUpdateFields, ToolKind, UsageUpdate,
};
use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, ValueEnum};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter, Lines, Stdin, Stdout};

const SESSION_ID: &str = "fixture-session";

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
            "unrelatedSecretPresent": std::env::var_os("ACP_UNRELATED_SECRET").is_some(),
        });
        std::fs::write(env_report_file, serde_json::to_vec(&report)?).with_context(|| {
            format!(
                "write fixture environment report to {}",
                env_report_file.display()
            )
        })?;
    }

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    let mut writer = BufWriter::new(stdout);

    while let Some(line) = lines.next_line().await.context("read ACP request")? {
        let message: Value = serde_json::from_str(&line).context("parse ACP request")?;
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
                let result = InitializeResponse::new(ProtocolVersion::V1)
                    .agent_capabilities(
                        AgentCapabilities::new()
                            .load_session(!matches!(args.behavior, Behavior::NoLoadCapability)),
                    )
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
                write_response(
                    &mut writer,
                    required_id(id, method)?,
                    NewSessionResponse::new(SESSION_ID),
                )
                .await?;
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
                write_response(
                    &mut writer,
                    required_id(id, method)?,
                    LoadSessionResponse::new(),
                )
                .await?;
            }
            "session/set_mode" => {
                write_response(&mut writer, required_id(id, method)?, json!({})).await?;
            }
            "session/prompt" => match args.behavior {
                Behavior::Normal | Behavior::NoLoadCapability => {
                    handle_prompt(&message, required_id(id, method)?, &mut lines, &mut writer)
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

async fn handle_prompt(
    message: &Value,
    request_id: Value,
    lines: &mut Lines<BufReader<Stdin>>,
    writer: &mut BufWriter<Stdout>,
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

    write_session_update(
        writer,
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            format!("echo: {prompt}"),
        )))),
    )
    .await?;
    write_response(writer, request_id, PromptResponse::new(StopReason::EndTurn)).await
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
                .status(ToolCallStatus::InProgress),
        ),
    )
    .await?;
    write_session_update(
        writer,
        SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            "fixture-normalize-tool",
            ToolCallUpdateFields::new()
                .status(ToolCallStatus::Completed)
                .content(vec!["fixture tool output".into()]),
        )),
    )
    .await?;
    write_session_update(
        writer,
        SessionUpdate::UsageUpdate(UsageUpdate::new(128, 4096).cost(Cost::new(0.0, "USD"))),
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
