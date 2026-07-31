use std::future;
use std::path::PathBuf;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, ContentBlock, ContentChunk, Implementation, InitializeResponse,
    LoadSessionResponse, NewSessionResponse, PermissionOption, PermissionOptionKind,
    PromptResponse, RequestPermissionRequest, SessionNotification, SessionUpdate, StopReason,
    TextContent, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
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
    HangOnPrompt,
}

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, value_enum, default_value_t)]
    behavior: Behavior,

    /// Optional test-only path that receives this fixture's process ID.
    #[arg(long)]
    pid_file: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(pid_file) = &args.pid_file {
        std::fs::write(pid_file, std::process::id().to_string())
            .with_context(|| format!("write fixture PID to {}", pid_file.display()))?;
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
                let result = InitializeResponse::new(ProtocolVersion::V1)
                    .agent_capabilities(AgentCapabilities::new().load_session(true))
                    .agent_info(Implementation::new("warp-acp-echo-fixture", "0.1.0"));
                write_response(&mut writer, required_id(id, method)?, result).await?;
            }
            "authentication/status" => {
                write_response(
                    &mut writer,
                    required_id(id, method)?,
                    json!({ "type": "chat-gpt", "email": "fixture@example.invalid" }),
                )
                .await?;
            }
            "session/new" => {
                write_response(
                    &mut writer,
                    required_id(id, method)?,
                    NewSessionResponse::new(SESSION_ID),
                )
                .await?;
            }
            "session/load" => {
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
                Behavior::Normal => {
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
        request_permission(lines, writer).await?;
        write_session_update(
            writer,
            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                TextContent::new("permission granted"),
            ))),
        )
        .await?;
        write_response(writer, request_id, PromptResponse::new(StopReason::EndTurn)).await?;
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

    write_session_update(
        writer,
        SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(
            format!("echo: {prompt}"),
        )))),
    )
    .await?;
    write_response(writer, request_id, PromptResponse::new(StopReason::EndTurn)).await
}

async fn request_permission(
    lines: &mut Lines<BufReader<Stdin>>,
    writer: &mut BufWriter<Stdout>,
) -> Result<()> {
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
            return Ok(());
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
