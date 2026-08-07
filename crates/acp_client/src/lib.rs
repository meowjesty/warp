//! UI-independent runtime and compatibility probe for local Agent Client
//! Protocol agents.
//!
//! The production runtime owns a long-lived subprocess and ACP session while
//! the probe APIs remain available for compatibility diagnostics.

mod error;
mod event;
mod process;
mod protocol;
mod session;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    CancelNotification, ClientCapabilities, ClientRequest, ContentBlock, ExtRequest,
    InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse,
    NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse, RequestPermissionOutcome,
    RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome, SessionId,
    SessionNotification, SessionUpdate, SetSessionModeRequest, TextContent,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, ConnectionTo};
use anyhow::{Context, Result, anyhow};
pub use error::{AcpError, AcpErrorKind};
pub use event::{
    AcpContentDelta, AcpCost, AcpFinishReason, AcpPermissionDecision, AcpPermissionOption,
    AcpPermissionOptionKind, AcpPermissionRequest, AcpPermissionRequestId, AcpPlan, AcpPlanEntry,
    AcpPlanPriority, AcpPlanStatus, AcpSessionConfigOption, AcpSessionConfigOptionCategory,
    AcpSessionConfigOptionKind, AcpSessionConfigSelectOption, AcpSessionConfigValue,
    AcpToolCallUpdate, AcpToolContent, AcpToolKind, AcpToolLocation, AcpToolStatus, AcpTurnEvent,
    AcpTurnFailure, AcpUsage,
};
pub use process::{AcpExecutableReadiness, executable_readiness};
pub use protocol::{
    AcpAgentCapabilities, AcpAvailableCommand, AcpMcpEnvironmentVariable, AcpMcpHttpHeader,
    AcpMcpServer, AcpPrompt, AcpPromptBlock, AcpRedactedValue,
};
use serde::Serialize;
use serde_json::json;
pub use session::{
    AcpConversationSession, AcpLaunchConfig, AcpSessionHandle, AcpSessionLaunch, AcpSessionStart,
    AcpTimeouts, AcpTurnEvents,
};

/// How the compatibility probe answers an ACP permission request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProbePermissionPolicy {
    /// Select the first option advertised by the agent.
    #[default]
    SelectFirst,
    /// Cancel the permission request.
    Cancel,
}

/// Parameters for one compatibility-probe turn.
#[derive(Debug, Clone)]
pub struct ProbeOptions {
    pub cwd: PathBuf,
    pub prompt: String,
    pub permission_policy: ProbePermissionPolicy,
    pub session_mode: Option<String>,
    pub query_authentication_status: bool,
    pub cancel_after: Option<Duration>,
    pub timeout: Duration,
}

impl ProbeOptions {
    pub fn new(cwd: PathBuf, prompt: impl Into<String>) -> Self {
        Self {
            cwd,
            prompt: prompt.into(),
            permission_policy: ProbePermissionPolicy::SelectFirst,
            session_mode: None,
            query_authentication_status: false,
            cancel_after: None,
            timeout: Duration::from_secs(30),
        }
    }
}

/// Sanitized active-auth state returned by the Codex adapter's non-standard
/// `authentication/status` extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProbeAuthStatus {
    ApiKey,
    ChatGpt,
    Gateway,
    Unauthenticated,
    Other(String),
}

/// Protocol data observed during one initialize/new-session/prompt sequence.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub initialize: InitializeResponse,
    pub auth_status: Option<ProbeAuthStatus>,
    pub session: NewSessionResponse,
    pub updates: Vec<SessionUpdate>,
    pub permission_requests: Vec<RequestPermissionRequest>,
    pub prompt: PromptResponse,
}

/// Protocol data observed while loading an existing session in a new process
/// and sending it another prompt.
#[derive(Debug, Clone, Serialize)]
pub struct LoadProbeReport {
    pub initialize: InitializeResponse,
    pub auth_status: Option<ProbeAuthStatus>,
    pub load: LoadSessionResponse,
    pub updates: Vec<SessionUpdate>,
    pub permission_requests: Vec<RequestPermissionRequest>,
    pub prompt: PromptResponse,
}

#[derive(Default)]
struct Observations {
    updates: Vec<SessionUpdate>,
    permission_requests: Vec<RequestPermissionRequest>,
}

/// Runs one ACP prompt against a subprocess launched by the official SDK.
///
/// The SDK owns the child-process guard. Timing out or completing this future
/// drops the connection, which exercises the SDK's subprocess cleanup path.
pub async fn run_probe(config: AcpAgentConfig, options: ProbeOptions) -> Result<ProbeReport> {
    let observations = Arc::new(Mutex::new(Observations::default()));
    let report = Arc::new(Mutex::new(None));

    let notification_observations = observations.clone();
    let permission_observations = observations.clone();
    let permission_policy = options.permission_policy;
    let report_slot = report.clone();
    let cwd = options.cwd;
    let prompt = options.prompt;
    let session_mode = options.session_mode;
    let query_authentication_status = options.query_authentication_status;
    let cancel_after = options.cancel_after;

    let connection = agent_client_protocol::Client
        .builder()
        .name("warp-acp-compatibility-probe")
        .on_receive_notification(
            async move |notification: SessionNotification, _connection| {
                notification_observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned")
                    .updates
                    .push(notification.update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                let response = match permission_policy {
                    ProbePermissionPolicy::SelectFirst => request
                        .options
                        .first()
                        .map(|option| {
                            RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                                SelectedPermissionOutcome::new(option.option_id.clone()),
                            ))
                        })
                        .unwrap_or_else(|| {
                            RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)
                        }),
                    ProbePermissionPolicy::Cancel => {
                        RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)
                    }
                };

                permission_observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned")
                    .permission_requests
                    .push(request);
                responder.respond(response)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(
            AcpAgent::new(config),
            move |connection: ConnectionTo<Agent>| async move {
                let initialize = connection
                    .send_request(
                        InitializeRequest::new(ProtocolVersion::V1)
                            .client_capabilities(ClientCapabilities::default()),
                    )
                    .block_task()
                    .await?;
                let auth_status = if query_authentication_status {
                    Some(query_authentication_status_extension(&connection).await?)
                } else {
                    None
                };
                let session = connection
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?;

                if let Some(session_mode) = session_mode {
                    connection
                        .send_request(SetSessionModeRequest::new(
                            session.session_id.clone(),
                            session_mode,
                        ))
                        .block_task()
                        .await?;
                }

                if let Some(cancel_after) = cancel_after {
                    let cancel_connection = connection.clone();
                    let session_id = session.session_id.clone();
                    connection.spawn(async move {
                        tokio::time::sleep(cancel_after).await;
                        cancel_connection.send_notification(CancelNotification::new(session_id))
                    })?;
                }

                let prompt = connection
                    .send_request(PromptRequest::new(
                        session.session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await?;

                let mut observations = observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned");
                *report_slot.lock().expect("ACP probe report mutex poisoned") = Some(ProbeReport {
                    initialize,
                    auth_status,
                    session,
                    updates: std::mem::take(&mut observations.updates),
                    permission_requests: std::mem::take(&mut observations.permission_requests),
                    prompt,
                });
                Ok(())
            },
        );

    tokio::time::timeout(options.timeout, connection)
        .await
        .context("ACP compatibility probe timed out")?
        .context("ACP compatibility probe connection failed")?;

    report
        .lock()
        .expect("ACP probe report mutex poisoned")
        .take()
        .ok_or_else(|| anyhow!("ACP compatibility probe completed without a report"))
}

/// Loads an existing ACP session in a fresh subprocess and sends another prompt.
pub async fn run_load_probe(
    config: AcpAgentConfig,
    session_id: impl Into<SessionId>,
    options: ProbeOptions,
) -> Result<LoadProbeReport> {
    let observations = Arc::new(Mutex::new(Observations::default()));
    let report = Arc::new(Mutex::new(None));

    let notification_observations = observations.clone();
    let permission_observations = observations.clone();
    let permission_policy = options.permission_policy;
    let report_slot = report.clone();
    let cwd = options.cwd;
    let prompt = options.prompt;
    let session_mode = options.session_mode;
    let query_authentication_status = options.query_authentication_status;
    let cancel_after = options.cancel_after;
    let session_id = session_id.into();

    let connection = agent_client_protocol::Client
        .builder()
        .name("warp-acp-compatibility-probe")
        .on_receive_notification(
            async move |notification: SessionNotification, _connection| {
                notification_observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned")
                    .updates
                    .push(notification.update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                let response = permission_response(&request, permission_policy);
                permission_observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned")
                    .permission_requests
                    .push(request);
                responder.respond(response)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(
            AcpAgent::new(config),
            move |connection: ConnectionTo<Agent>| async move {
                let initialize = connection
                    .send_request(
                        InitializeRequest::new(ProtocolVersion::V1)
                            .client_capabilities(ClientCapabilities::default()),
                    )
                    .block_task()
                    .await?;
                let auth_status = if query_authentication_status {
                    Some(query_authentication_status_extension(&connection).await?)
                } else {
                    None
                };
                let load = connection
                    .send_request(LoadSessionRequest::new(session_id.clone(), cwd))
                    .block_task()
                    .await?;

                if let Some(session_mode) = session_mode {
                    connection
                        .send_request(SetSessionModeRequest::new(session_id.clone(), session_mode))
                        .block_task()
                        .await?;
                }

                if let Some(cancel_after) = cancel_after {
                    let cancel_connection = connection.clone();
                    let cancel_session_id = session_id.clone();
                    connection.spawn(async move {
                        tokio::time::sleep(cancel_after).await;
                        cancel_connection
                            .send_notification(CancelNotification::new(cancel_session_id))
                    })?;
                }

                let prompt = connection
                    .send_request(PromptRequest::new(
                        session_id,
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task()
                    .await?;

                let mut observations = observations
                    .lock()
                    .expect("ACP probe observations mutex poisoned");
                *report_slot.lock().expect("ACP probe report mutex poisoned") =
                    Some(LoadProbeReport {
                        initialize,
                        auth_status,
                        load,
                        updates: std::mem::take(&mut observations.updates),
                        permission_requests: std::mem::take(&mut observations.permission_requests),
                        prompt,
                    });
                Ok(())
            },
        );

    tokio::time::timeout(options.timeout, connection)
        .await
        .context("ACP session-load probe timed out")?
        .context("ACP session-load probe connection failed")?;

    report
        .lock()
        .expect("ACP probe report mutex poisoned")
        .take()
        .ok_or_else(|| anyhow!("ACP session-load probe completed without a report"))
}

fn permission_response(
    request: &RequestPermissionRequest,
    permission_policy: ProbePermissionPolicy,
) -> RequestPermissionResponse {
    match permission_policy {
        ProbePermissionPolicy::SelectFirst => request
            .options
            .first()
            .map(|option| {
                RequestPermissionResponse::new(RequestPermissionOutcome::Selected(
                    SelectedPermissionOutcome::new(option.option_id.clone()),
                ))
            })
            .unwrap_or_else(|| RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)),
        ProbePermissionPolicy::Cancel => {
            RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)
        }
    }
}

async fn query_authentication_status_extension(
    connection: &ConnectionTo<Agent>,
) -> Result<ProbeAuthStatus> {
    // codex-acp 1.1.7 predates ACP's underscore-prefixed extension naming
    // convention, but the SDK's generic request wrapper can still send it.
    let params = Arc::from(serde_json::value::to_raw_value(&json!({}))?);
    let response = connection
        .send_request(ClientRequest::ExtMethodRequest(ExtRequest::new(
            "authentication/status",
            params,
        )))
        .block_task()
        .await?;
    let status = response
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow!("authentication/status response omitted its type"))?;
    Ok(match status {
        "api-key" => ProbeAuthStatus::ApiKey,
        "chat-gpt" => ProbeAuthStatus::ChatGpt,
        "gateway" => ProbeAuthStatus::Gateway,
        "unauthenticated" => ProbeAuthStatus::Unauthenticated,
        other => ProbeAuthStatus::Other(other.to_owned()),
    })
}
