use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::schema::v1::{
    AgentCapabilities, AvailableCommand, AvailableCommandInput, CancelNotification,
    ClientCapabilities, ClientRequest, ContentBlock, EmbeddedResource, EmbeddedResourceResource,
    EnvVariable, ErrorCode, ExtRequest, HttpHeader, ImageContent, Implementation,
    InitializeRequest, LoadSessionRequest, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
    NewSessionRequest, PermissionOptionKind, PlanEntryPriority, PlanEntryStatus, PromptRequest,
    PromptResponse, RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    ResourceLink, SelectedPermissionOutcome, SessionConfigKind, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigOptionValue, SessionConfigSelectOptions, SessionId,
    SessionNotification, SessionUpdate, SetSessionConfigOptionRequest, StopReason, TextContent,
    TextResourceContents, ToolCall, ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind,
};
use agent_client_protocol::{Agent, ConnectionTo};
use futures::FutureExt;
use futures::lock::Mutex as AsyncMutex;
use serde_json::json;

use crate::AcpError;
use crate::error::AcpErrorKind;
use crate::event::{
    AcpContentDelta, AcpCost, AcpFinishReason, AcpPermissionDecision, AcpPermissionOption,
    AcpPermissionOptionKind, AcpPermissionRequest, AcpPermissionRequestId, AcpPlan, AcpPlanEntry,
    AcpPlanPriority, AcpPlanStatus, AcpSessionConfigOption, AcpSessionConfigOptionCategory,
    AcpSessionConfigOptionKind, AcpSessionConfigSelectOption, AcpSessionConfigValue,
    AcpToolCallUpdate, AcpToolContent, AcpToolKind, AcpToolLocation, AcpToolStatus, AcpTurnEvent,
    AcpTurnFailure, AcpUsage,
};
use crate::process::{PROCESS_ERROR_CODE, ProcessTransport};
use crate::protocol::{
    AcpAgentCapabilities, AcpAvailableCommand, AcpMcpServer, AcpPrompt, AcpPromptBlock,
    AcpRedactedValue,
};

const COMMAND_CHANNEL_CAPACITY: usize = 8;
const EVENT_CHANNEL_CAPACITY: usize = 64;
const MAX_AVAILABLE_COMMANDS: usize = 128;
const MAX_COMMAND_NAME_BYTES: usize = 128;
const MAX_COMMAND_DESCRIPTION_BYTES: usize = 4 * 1024;
const MAX_COMMAND_INPUT_HINT_BYTES: usize = 1024;

/// Timeout controls for a production ACP conversation session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpTimeouts {
    pub initialize: Duration,
    pub authentication: Duration,
    /// Maximum time to create or load the conversation session.
    pub new_session: Duration,
    pub prompt: Duration,
    pub cancellation_grace: Duration,
    pub shutdown_grace: Duration,
}

impl Default for AcpTimeouts {
    fn default() -> Self {
        Self {
            initialize: Duration::from_secs(10),
            authentication: Duration::from_secs(5),
            new_session: Duration::from_secs(30),
            prompt: Duration::from_secs(10 * 60),
            cancellation_grace: Duration::from_secs(2),
            shutdown_grace: Duration::from_secs(2),
        }
    }
}

/// Immutable process and session settings for one ACP conversation actor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpLaunchConfig {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    pub mcp_servers: Vec<AcpMcpServer>,
    pub session_start: AcpSessionStart,
    pub query_authentication_status: bool,
    pub timeouts: AcpTimeouts,
}

/// Whether an ACP actor should create a new session or resume an existing one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AcpSessionStart {
    #[default]
    New,
    Load(String),
}

impl AcpLaunchConfig {
    pub fn new(executable: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            args: Vec::new(),
            cwd: cwd.into(),
            additional_directories: Vec::new(),
            mcp_servers: Vec::new(),
            session_start: AcpSessionStart::New,
            query_authentication_status: true,
            timeouts: AcpTimeouts::default(),
        }
    }

    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }
}

/// Entry point for launching a long-lived ACP conversation actor.
pub struct AcpConversationSession;

/// A spawned ACP actor that is still completing protocol initialization.
pub struct AcpSessionLaunch {
    handle: AcpSessionHandle,
    ready: async_channel::Receiver<Result<(), AcpError>>,
}

/// Cloneable control handle for one ACP process and session lifecycle.
#[derive(Clone)]
pub struct AcpSessionHandle {
    commands: async_channel::Sender<Command>,
    termination: async_channel::Sender<TerminationRequest>,
    shared: Arc<Mutex<SharedState>>,
}

/// Ordered receiver for one ACP turn. Normal updates and permission requests
/// use separate bounded channels so a full update queue cannot block a
/// permission callback, then are merged back into callback order here.
pub struct AcpTurnEvents {
    permissions: async_channel::Receiver<SequencedTurnEvent>,
    updates: async_channel::Receiver<SequencedTurnEvent>,
    terminal: async_channel::Receiver<AcpTurnEvent>,
    receive_state: AsyncMutex<TurnReceiveState>,
}

#[derive(Debug)]
struct SequencedTurnEvent {
    sequence: u64,
    event: AcpTurnEvent,
}

#[derive(Default)]
struct TurnReceiveState {
    next_sequence: u64,
    buffered: BTreeMap<u64, AcpTurnEvent>,
    permissions_closed: bool,
    updates_closed: bool,
}

impl TurnReceiveState {
    fn push(&mut self, event: SequencedTurnEvent) {
        self.buffered.insert(event.sequence, event.event);
    }

    fn pop_next(&mut self) -> Option<AcpTurnEvent> {
        let event = self.buffered.remove(&self.next_sequence)?;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        Some(event)
    }
}

impl AcpTurnEvents {
    pub async fn recv(&self) -> Result<AcpTurnEvent, async_channel::RecvError> {
        let mut state = self.receive_state.lock().await;
        loop {
            loop {
                match self.permissions.try_recv() {
                    Ok(event) => state.push(event),
                    Err(async_channel::TryRecvError::Empty) => break,
                    Err(async_channel::TryRecvError::Closed) => {
                        state.permissions_closed = true;
                        break;
                    }
                }
            }
            loop {
                match self.updates.try_recv() {
                    Ok(event) => state.push(event),
                    Err(async_channel::TryRecvError::Empty) => break,
                    Err(async_channel::TryRecvError::Closed) => {
                        state.updates_closed = true;
                        break;
                    }
                }
            }
            if let Some(event) = state.pop_next() {
                return Ok(event);
            }
            if state.permissions_closed && state.updates_closed {
                return self.terminal.recv().await;
            }

            let terminal = self.terminal.recv().fuse();
            futures::pin_mut!(terminal);
            if state.permissions_closed {
                let update = self.updates.recv().fuse();
                futures::pin_mut!(update);
                futures::select_biased! {
                    event = update => match event {
                        Ok(event) => state.push(event),
                        Err(_) => state.updates_closed = true,
                    },
                    event = terminal => return event,
                }
            } else if state.updates_closed {
                let permission = self.permissions.recv().fuse();
                futures::pin_mut!(permission);
                futures::select_biased! {
                    event = permission => match event {
                        Ok(event) => state.push(event),
                        Err(_) => state.permissions_closed = true,
                    },
                    event = terminal => return event,
                }
            } else {
                let permission = self.permissions.recv().fuse();
                let update = self.updates.recv().fuse();
                futures::pin_mut!(permission);
                futures::pin_mut!(update);
                futures::select_biased! {
                    event = permission => match event {
                        Ok(event) => state.push(event),
                        Err(_) => state.permissions_closed = true,
                    },
                    event = update => match event {
                        Ok(event) => state.push(event),
                        Err(_) => state.updates_closed = true,
                    },
                    event = terminal => return event,
                }
            }
        }
    }
}

impl AcpConversationSession {
    pub fn start(mut config: AcpLaunchConfig) -> Result<AcpSessionLaunch, AcpError> {
        let cwd = config
            .cwd
            .canonicalize()
            .map_err(|_| AcpError::invalid_configuration("the ACP working directory is invalid"))?;
        if !cwd.is_dir() {
            return Err(AcpError::invalid_configuration(
                "the ACP working directory is not a directory",
            ));
        }
        config.additional_directories =
            normalize_additional_directories(&config.additional_directories, &cwd)?;
        validate_mcp_servers(&config.mcp_servers)?;

        let transport = ProcessTransport::spawn(
            &config.executable,
            &config.args,
            &cwd,
            config.timeouts.shutdown_grace,
        )?;
        let (commands_tx, commands_rx) = async_channel::bounded(COMMAND_CHANNEL_CAPACITY);
        let (termination_tx, termination_rx) = async_channel::bounded(1);
        let (ready_tx, ready_rx) = async_channel::bounded(1);
        let shared = Arc::new(Mutex::new(SharedState::default()));
        let supervisor_shared = shared.clone();
        let supervisor_config = config.clone();

        tokio::spawn(async move {
            let result = run_actor(
                transport,
                supervisor_config,
                cwd,
                commands_rx,
                termination_rx,
                ready_tx,
                supervisor_shared.clone(),
            )
            .await;

            let (active, termination_ack, deferred_terminal, recorded_error) = {
                let mut shared = supervisor_shared
                    .lock()
                    .expect("ACP session state mutex poisoned");
                cancel_pending_permissions(&mut shared);
                (
                    shared.active.take(),
                    shared.termination_ack.take(),
                    shared.deferred_terminal.take(),
                    shared.failure.take(),
                )
            };

            let actor_error = select_final_actor_error(recorded_error, result.err());
            if let Some(active) = active {
                active.permissions.close();
                active.updates.close();
                let event = if actor_error.kind == AcpErrorKind::Closed {
                    deferred_terminal.unwrap_or_else(|| {
                        AcpTurnEvent::Failed(AcpTurnFailure {
                            message: actor_error.message.clone(),
                        })
                    })
                } else {
                    AcpTurnEvent::Failed(AcpTurnFailure {
                        message: actor_error.message.clone(),
                    })
                };
                let _ = active.terminal.send(event).await;
            }
            if let Some(termination_ack) = termination_ack {
                let _ = termination_ack
                    .send(if actor_error.kind == AcpErrorKind::Closed {
                        Ok(())
                    } else {
                        Err(actor_error)
                    })
                    .await;
            }
        });

        Ok(AcpSessionLaunch {
            handle: AcpSessionHandle {
                commands: commands_tx,
                termination: termination_tx,
                shared,
            },
            ready: ready_rx,
        })
    }

    pub async fn launch(config: AcpLaunchConfig) -> Result<AcpSessionHandle, AcpError> {
        Self::start(config)?.wait().await
    }
}

fn normalize_additional_directories(
    directories: &[PathBuf],
    cwd: &Path,
) -> Result<Vec<PathBuf>, AcpError> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for directory in directories {
        if !directory.is_absolute() {
            return Err(AcpError::invalid_configuration(
                "ACP additional directories must be absolute",
            ));
        }
        let directory = directory.canonicalize().map_err(|_| {
            AcpError::invalid_configuration("an ACP additional directory is invalid")
        })?;
        if !directory.is_dir() {
            return Err(AcpError::invalid_configuration(
                "an ACP additional directory is not a directory",
            ));
        }
        if directory != cwd && seen.insert(directory.clone()) {
            normalized.push(directory);
        }
    }
    Ok(normalized)
}

fn validate_mcp_servers(servers: &[AcpMcpServer]) -> Result<(), AcpError> {
    for server in servers {
        match server {
            AcpMcpServer::Stdio { command, .. } if !command.is_absolute() => {
                return Err(AcpError::invalid_configuration(
                    "ACP stdio MCP server commands must be absolute",
                ));
            }
            AcpMcpServer::Stdio { .. } | AcpMcpServer::Http { .. } | AcpMcpServer::Sse { .. } => {}
        }
    }
    Ok(())
}

fn select_final_actor_error(
    recorded_error: Option<AcpError>,
    result_error: Option<AcpError>,
) -> AcpError {
    match result_error {
        Some(error) if error.kind == AcpErrorKind::Process => error,
        result_error => recorded_error
            .or(result_error)
            .unwrap_or_else(AcpError::closed),
    }
}

impl AcpSessionLaunch {
    pub fn handle(&self) -> AcpSessionHandle {
        self.handle.clone()
    }

    pub async fn wait(self) -> Result<AcpSessionHandle, AcpError> {
        match self.ready.recv().await {
            Ok(Ok(())) => Ok(self.handle),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(AcpError::connection()),
        }
    }
}

impl AcpSessionHandle {
    /// Returns the opaque ACP session ID after startup has completed successfully.
    pub fn session_id(&self) -> Option<String> {
        self.shared
            .lock()
            .expect("ACP session state mutex poisoned")
            .session_id
            .clone()
    }

    /// Returns the normalized capabilities advertised by the agent.
    pub fn agent_capabilities(&self) -> AcpAgentCapabilities {
        self.shared
            .lock()
            .expect("ACP session state mutex poisoned")
            .agent_capabilities
    }

    /// Returns the latest complete available-command snapshot.
    pub fn available_commands(&self) -> Vec<AcpAvailableCommand> {
        self.shared
            .lock()
            .expect("ACP session state mutex poisoned")
            .available_commands
            .clone()
    }

    /// Returns the latest complete session configuration snapshot.
    pub fn config_options(&self) -> Vec<AcpSessionConfigOption> {
        self.shared
            .lock()
            .expect("ACP session state mutex poisoned")
            .config_options
            .clone()
    }

    /// Sets an exact value advertised by the current configuration snapshot.
    pub async fn set_config_option(
        &self,
        config_id: impl Into<String>,
        value: AcpSessionConfigValue,
    ) -> Result<(), AcpError> {
        let (response_tx, response_rx) = async_channel::bounded(1);
        self.commands
            .send(Command::SetConfigOption {
                config_id: config_id.into(),
                value,
                response: response_tx,
            })
            .await
            .map_err(|_| AcpError::closed())?;
        response_rx.recv().await.map_err(|_| AcpError::closed())?
    }

    pub async fn prompt(&self, prompt: impl Into<AcpPrompt>) -> Result<AcpTurnEvents, AcpError> {
        let (permissions_tx, permissions_rx) = async_channel::bounded(COMMAND_CHANNEL_CAPACITY);
        let (updates_tx, updates_rx) = async_channel::bounded(EVENT_CHANNEL_CAPACITY);
        let (terminal_tx, terminal_rx) = async_channel::bounded(1);
        let (overflow_tx, overflow_rx) = async_channel::bounded(1);
        let (accepted_tx, accepted_rx) = async_channel::bounded(1);
        self.commands
            .send(Command::Prompt {
                prompt: prompt.into(),
                permissions: permissions_tx,
                updates: updates_tx,
                terminal: terminal_tx,
                overflow: overflow_tx,
                overflow_rx,
                accepted: accepted_tx,
            })
            .await
            .map_err(|_| AcpError::closed())?;
        accepted_rx.recv().await.map_err(|_| AcpError::closed())??;
        Ok(AcpTurnEvents {
            permissions: permissions_rx,
            updates: updates_rx,
            terminal: terminal_rx,
            receive_state: AsyncMutex::new(TurnReceiveState::default()),
        })
    }

    /// Select an exact option advertised for a pending permission request.
    pub async fn respond_to_permission(
        &self,
        request_id: AcpPermissionRequestId,
        decision: AcpPermissionDecision,
    ) -> Result<(), AcpError> {
        let response = {
            let mut shared = self
                .shared
                .lock()
                .expect("ACP session state mutex poisoned");
            let Some(pending) = shared.pending_permissions.remove(&request_id) else {
                return Err(AcpError::closed());
            };
            if let AcpPermissionDecision::Selected { option_id } = &decision
                && !pending.option_ids.contains(option_id)
            {
                shared.pending_permissions.insert(request_id, pending);
                return Err(AcpError::invalid_configuration(
                    "the selected ACP permission option was not advertised",
                ));
            }
            pending.response
        };
        response
            .send(decision)
            .await
            .map_err(|_| AcpError::closed())
    }

    /// Cancel the active turn and terminate the actor. Calling this while idle
    /// also terminates the actor and is otherwise a no-op.
    pub async fn cancel(&self) -> Result<(), AcpError> {
        self.terminate().await
    }

    /// Gracefully stop the actor, cancelling an active turn if necessary.
    pub async fn shutdown(&self) -> Result<(), AcpError> {
        self.terminate().await
    }

    async fn terminate(&self) -> Result<(), AcpError> {
        let (ack_tx, ack_rx) = async_channel::bounded(1);
        self.termination
            .send(TerminationRequest { ack: ack_tx })
            .await
            .map_err(|_| AcpError::closed())?;
        ack_rx.recv().await.map_err(|_| AcpError::closed())?
    }
}

enum Command {
    SetConfigOption {
        config_id: String,
        value: AcpSessionConfigValue,
        response: async_channel::Sender<Result<(), AcpError>>,
    },
    Prompt {
        prompt: AcpPrompt,
        permissions: async_channel::Sender<SequencedTurnEvent>,
        updates: async_channel::Sender<SequencedTurnEvent>,
        terminal: async_channel::Sender<AcpTurnEvent>,
        overflow: async_channel::Sender<()>,
        overflow_rx: async_channel::Receiver<()>,
        accepted: async_channel::Sender<Result<(), AcpError>>,
    },
}

struct TerminationRequest {
    ack: async_channel::Sender<Result<(), AcpError>>,
}

#[derive(Clone)]
struct ActiveTurn {
    session_id: String,
    permissions: async_channel::Sender<SequencedTurnEvent>,
    updates: async_channel::Sender<SequencedTurnEvent>,
    terminal: async_channel::Sender<AcpTurnEvent>,
    overflow: async_channel::Sender<()>,
}

struct PendingPermission {
    option_ids: HashSet<String>,
    response: async_channel::Sender<AcpPermissionDecision>,
}

#[derive(Default)]
struct SharedState {
    session_id: Option<String>,
    agent_capabilities: AcpAgentCapabilities,
    available_commands: Vec<AcpAvailableCommand>,
    config_options: Vec<AcpSessionConfigOption>,
    active: Option<ActiveTurn>,
    next_permission_request_id: u64,
    next_turn_event_sequence: u64,
    event_stream_closed: bool,
    event_overflowed: bool,
    pending_permissions: HashMap<AcpPermissionRequestId, PendingPermission>,
    termination_ack: Option<async_channel::Sender<Result<(), AcpError>>>,
    deferred_terminal: Option<AcpTurnEvent>,
    failure: Option<AcpError>,
}

async fn run_actor(
    transport: ProcessTransport,
    config: AcpLaunchConfig,
    cwd: PathBuf,
    commands: async_channel::Receiver<Command>,
    termination: async_channel::Receiver<TerminationRequest>,
    ready: async_channel::Sender<Result<(), AcpError>>,
    shared: Arc<Mutex<SharedState>>,
) -> Result<(), AcpError> {
    let notification_shared = shared.clone();
    let permission_shared = shared.clone();
    let builder = agent_client_protocol::Client
        .builder()
        .name("warp-acp-client")
        .on_receive_notification(
            async move |notification: SessionNotification, _connection| {
                route_notification(notification, &notification_shared).await;
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _connection| {
                let outcome = receive_permission_request(request, &permission_shared).await;
                responder.respond(RequestPermissionResponse::new(outcome))
            },
            agent_client_protocol::on_receive_request!(),
        );

    let foreground_shared = shared.clone();
    let foreground_ready = ready.clone();
    let connection = builder.connect_with(
        transport,
        move |connection: ConnectionTo<Agent>| async move {
            let result = run_connection(
                &connection,
                &config,
                cwd,
                commands,
                termination,
                foreground_ready.clone(),
                foreground_shared.clone(),
            )
            .await;
            result.map_err(|error| {
                foreground_shared
                    .lock()
                    .expect("ACP session state mutex poisoned")
                    .failure = Some(error.clone());
                agent_client_protocol::Error::new(-32603, error.message.clone())
            })
        },
    );

    match connection.await {
        Ok(()) => Ok(()),
        Err(connection_error) => {
            let error = if matches!(
                connection_error.code,
                ErrorCode::Other(code) if code == PROCESS_ERROR_CODE
            ) {
                AcpError::process()
            } else {
                shared
                    .lock()
                    .expect("ACP session state mutex poisoned")
                    .failure
                    .clone()
                    .unwrap_or_else(AcpError::connection)
            };
            let _ = ready.send(Err(error.clone())).await;
            Err(error)
        }
    }
}

async fn run_connection(
    connection: &ConnectionTo<Agent>,
    config: &AcpLaunchConfig,
    cwd: PathBuf,
    commands: async_channel::Receiver<Command>,
    termination: async_channel::Receiver<TerminationRequest>,
    ready: async_channel::Sender<Result<(), AcpError>>,
    shared: Arc<Mutex<SharedState>>,
) -> Result<(), AcpError> {
    let initialize = with_timeout(
        connection
            .send_request(
                InitializeRequest::new(ProtocolVersion::V1)
                    .client_capabilities(ClientCapabilities::default())
                    .client_info(Implementation::new(
                        "warp-acp-client",
                        env!("CARGO_PKG_VERSION"),
                    )),
            )
            .block_task(),
        config.timeouts.initialize,
        AcpError::timeout("initialization"),
        AcpError::initialize(),
        &termination,
        &shared,
    )
    .await?;

    if initialize.protocol_version != ProtocolVersion::V1 {
        return Err(AcpError::new(
            AcpErrorKind::Initialize,
            "the ACP adapter selected an unsupported protocol version",
        ));
    }

    let agent_capabilities = normalize_agent_capabilities(&initialize.agent_capabilities);
    shared
        .lock()
        .expect("ACP session state mutex poisoned")
        .agent_capabilities = agent_capabilities;
    if !config.additional_directories.is_empty() && !agent_capabilities.additional_directories {
        return Err(AcpError::invalid_configuration(
            "the ACP adapter does not support additional directories",
        ));
    }
    let mcp_servers = protocol_mcp_servers(&config.mcp_servers, agent_capabilities)?;

    if config.query_authentication_status {
        check_authentication(
            connection,
            config.timeouts.authentication,
            &termination,
            &shared,
        )
        .await?;
    }

    let (session_id, config_options) = match &config.session_start {
        AcpSessionStart::New => {
            let response = with_timeout(
                connection
                    .send_request(
                        NewSessionRequest::new(cwd)
                            .additional_directories(config.additional_directories.clone())
                            .mcp_servers(mcp_servers.clone()),
                    )
                    .block_task(),
                config.timeouts.new_session,
                AcpError::timeout("session creation"),
                AcpError::new_session(),
                &termination,
                &shared,
            )
            .await?;
            (
                response.session_id,
                response.config_options.unwrap_or_default(),
            )
        }
        AcpSessionStart::Load(session_id) => {
            if !initialize.agent_capabilities.load_session {
                return Err(AcpError::load_session_unsupported());
            }
            let session_id: SessionId = session_id.clone().into();
            let response = with_timeout(
                connection
                    .send_request(
                        LoadSessionRequest::new(session_id.clone(), cwd)
                            .additional_directories(config.additional_directories.clone())
                            .mcp_servers(mcp_servers.clone()),
                    )
                    .block_task(),
                config.timeouts.new_session,
                AcpError::timeout("session loading"),
                AcpError::load_session(),
                &termination,
                &shared,
            )
            .await?;
            (session_id, response.config_options.unwrap_or_default())
        }
    };
    {
        let mut shared = shared.lock().expect("ACP session state mutex poisoned");
        shared.session_id = Some(session_id.to_string());
        shared.config_options = normalize_config_options(config_options);
    }
    let _ = ready.send(Ok(())).await;
    let controls = ControlReceivers {
        commands: &commands,
        termination: &termination,
    };

    loop {
        let command = commands.recv().fuse();
        let termination_request = termination.recv().fuse();
        futures::pin_mut!(command);
        futures::pin_mut!(termination_request);
        futures::select! {
            command = command => match command.map_err(|_| AcpError::closed())? {
                Command::SetConfigOption {
                    config_id,
                    value,
                    response,
                } => {
                    let result = set_config_option(
                        connection,
                        session_id.clone(),
                        config_id,
                        value,
                        config.timeouts.new_session,
                        &termination,
                        &shared,
                    )
                    .await;
                    let should_terminate = result.as_ref().is_err_and(|error| {
                        error.kind == AcpErrorKind::Closed
                            && shared
                                .lock()
                                .expect("ACP session state mutex poisoned")
                                .termination_ack
                                .is_some()
                    });
                    let _ = response.send(result).await;
                    if should_terminate {
                        return Ok(());
                    }
                }
                Command::Prompt {
                    prompt,
                    permissions,
                    updates,
                    terminal,
                    overflow,
                    overflow_rx,
                    accepted,
                } => {
                    if shared
                        .lock()
                        .expect("ACP session state mutex poisoned")
                        .active
                        .is_some()
                    {
                        let _ = accepted.send(Err(AcpError::busy())).await;
                        continue;
                    }

                    let prompt = {
                        let state = shared
                            .lock()
                            .expect("ACP session state mutex poisoned");
                        protocol_prompt(prompt, state.agent_capabilities)
                    };
                    let prompt = match prompt {
                        Ok(prompt) => prompt,
                        Err(error) => {
                            let _ = accepted.send(Err(error)).await;
                            continue;
                        }
                    };

                    {
                        let mut state = shared
                            .lock()
                            .expect("ACP session state mutex poisoned");
                        state.next_turn_event_sequence = 0;
                        state.event_stream_closed = false;
                        state.event_overflowed = false;
                        state.active = Some(ActiveTurn {
                            session_id: session_id.to_string(),
                            permissions,
                            updates,
                            terminal,
                            overflow,
                        });
                    }
                    let _ = accepted.send(Ok(())).await;

                    match run_prompt(
                        connection,
                        session_id.clone(),
                        prompt,
                        &controls,
                        &config.timeouts,
                        overflow_rx,
                        &shared,
                    )
                    .await?
                    {
                        PromptControl::Continue => {}
                        PromptControl::Terminate => return Ok(()),
                    }
                }
            },
            request = termination_request => {
                record_termination(request.map_err(|_| AcpError::closed())?, &shared);
                return Ok(());
            }
        }
    }
}

fn normalize_agent_capabilities(capabilities: &AgentCapabilities) -> AcpAgentCapabilities {
    AcpAgentCapabilities {
        load_session: capabilities.load_session,
        image: capabilities.prompt_capabilities.image,
        embedded_context: capabilities.prompt_capabilities.embedded_context,
        additional_directories: capabilities
            .session_capabilities
            .additional_directories
            .is_some(),
        mcp_http: capabilities.mcp_capabilities.http,
        mcp_sse: capabilities.mcp_capabilities.sse,
    }
}

fn protocol_mcp_servers(
    servers: &[AcpMcpServer],
    capabilities: AcpAgentCapabilities,
) -> Result<Vec<McpServer>, AcpError> {
    servers
        .iter()
        .map(|server| match server {
            AcpMcpServer::Stdio {
                name,
                command,
                args,
                env,
            } => Ok(McpServer::Stdio(
                McpServerStdio::new(name.clone(), command.clone())
                    .args(args.clone())
                    .env(
                        env.iter()
                            .map(|variable| {
                                EnvVariable::new(variable.name.clone(), variable.value.clone())
                            })
                            .collect(),
                    ),
            )),
            AcpMcpServer::Http { name, url, headers } => {
                if !capabilities.mcp_http {
                    return Err(AcpError::invalid_configuration(
                        "the ACP adapter does not support HTTP MCP servers",
                    ));
                }
                Ok(McpServer::Http(
                    McpServerHttp::new(name.clone(), url.clone()).headers(
                        headers
                            .iter()
                            .map(|header| {
                                HttpHeader::new(header.name.clone(), header.value.clone())
                            })
                            .collect(),
                    ),
                ))
            }
            AcpMcpServer::Sse { name, url, headers } => {
                if !capabilities.mcp_sse {
                    return Err(AcpError::invalid_configuration(
                        "the ACP adapter does not support SSE MCP servers",
                    ));
                }
                Ok(McpServer::Sse(
                    McpServerSse::new(name.clone(), url.clone()).headers(
                        headers
                            .iter()
                            .map(|header| {
                                HttpHeader::new(header.name.clone(), header.value.clone())
                            })
                            .collect(),
                    ),
                ))
            }
        })
        .collect()
}

fn protocol_prompt(
    prompt: AcpPrompt,
    capabilities: AcpAgentCapabilities,
) -> Result<Vec<ContentBlock>, AcpError> {
    prompt
        .blocks
        .into_iter()
        .map(|block| match block {
            AcpPromptBlock::Text(text) => Ok(ContentBlock::Text(TextContent::new(text))),
            AcpPromptBlock::Image { data, mime_type } => {
                if !capabilities.image {
                    return Err(AcpError::invalid_configuration(
                        "the ACP adapter does not support image prompts",
                    ));
                }
                Ok(ContentBlock::Image(ImageContent::new(data, mime_type)))
            }
            AcpPromptBlock::EmbeddedTextResource {
                text,
                uri,
                mime_type,
            } => {
                if !capabilities.embedded_context {
                    return Err(AcpError::invalid_configuration(
                        "the ACP adapter does not support embedded prompt context",
                    ));
                }
                Ok(ContentBlock::Resource(EmbeddedResource::new(
                    EmbeddedResourceResource::TextResourceContents(
                        TextResourceContents::new(text, uri).mime_type(mime_type),
                    ),
                )))
            }
            AcpPromptBlock::ResourceLink {
                name,
                uri,
                mime_type,
                size,
            } => Ok(ContentBlock::ResourceLink(
                ResourceLink::new(name, uri).mime_type(mime_type).size(size),
            )),
        })
        .collect()
}

async fn check_authentication(
    connection: &ConnectionTo<Agent>,
    timeout: Duration,
    termination: &async_channel::Receiver<TerminationRequest>,
    shared: &Arc<Mutex<SharedState>>,
) -> Result<(), AcpError> {
    let params = Arc::from(serde_json::value::to_raw_value(&json!({})).map_err(|_| {
        AcpError::authentication("failed to prepare the Codex authentication check")
    })?);
    let response = with_timeout(
        connection
            .send_request(ClientRequest::ExtMethodRequest(ExtRequest::new(
                "authentication/status",
                params,
            )))
            .block_task(),
        timeout,
        AcpError::timeout("authentication check"),
        AcpError::authentication("failed to query Codex authentication status"),
        termination,
        shared,
    )
    .await?;
    let status = response
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            AcpError::authentication("Codex returned an invalid authentication status")
        })?;

    match status {
        "chat-gpt" => Ok(()),
        "unauthenticated" => Err(AcpError::authentication(
            "Codex is not authenticated; run `codex login` and try again",
        )),
        "api-key" => Err(AcpError::authentication(
            "Codex is using API-key authentication, which this backend does not allow",
        )),
        "gateway" => Err(AcpError::authentication(
            "Codex is using gateway authentication, which this backend does not allow",
        )),
        _ => Err(AcpError::authentication(
            "Codex returned an unsupported authentication status",
        )),
    }
}

async fn set_config_option(
    connection: &ConnectionTo<Agent>,
    session_id: SessionId,
    config_id: String,
    value: AcpSessionConfigValue,
    timeout: Duration,
    termination: &async_channel::Receiver<TerminationRequest>,
    shared: &Arc<Mutex<SharedState>>,
) -> Result<(), AcpError> {
    let protocol_value = {
        let shared = shared.lock().expect("ACP session state mutex poisoned");
        validate_config_option_value(&shared.config_options, &config_id, value)?
    };
    let response = with_timeout(
        connection
            .send_request(SetSessionConfigOptionRequest::new(
                session_id,
                config_id,
                protocol_value,
            ))
            .block_task(),
        timeout,
        AcpError::timeout("session configuration update"),
        AcpError::new(
            AcpErrorKind::Protocol,
            "failed to set the ACP session configuration option",
        ),
        termination,
        shared,
    )
    .await?;
    shared
        .lock()
        .expect("ACP session state mutex poisoned")
        .config_options = normalize_config_options(response.config_options);
    Ok(())
}

fn validate_config_option_value(
    options: &[AcpSessionConfigOption],
    config_id: &str,
    value: AcpSessionConfigValue,
) -> Result<SessionConfigOptionValue, AcpError> {
    let option = options
        .iter()
        .find(|option| option.id == config_id)
        .ok_or_else(|| {
            AcpError::invalid_configuration(
                "the selected ACP session configuration option was not advertised",
            )
        })?;

    match (&option.kind, value) {
        (
            AcpSessionConfigOptionKind::Select { options, .. },
            AcpSessionConfigValue::Select(value),
        ) if options.iter().any(|option| option.value == value) => {
            Ok(SessionConfigOptionValue::value_id(value))
        }
        (AcpSessionConfigOptionKind::Boolean { .. }, AcpSessionConfigValue::Boolean(value)) => {
            Ok(SessionConfigOptionValue::boolean(value))
        }
        (AcpSessionConfigOptionKind::Select { .. }, AcpSessionConfigValue::Select(_)) => {
            Err(AcpError::invalid_configuration(
                "the selected ACP session configuration value was not advertised",
            ))
        }
        (AcpSessionConfigOptionKind::Select { .. }, AcpSessionConfigValue::Boolean(_))
        | (AcpSessionConfigOptionKind::Boolean { .. }, AcpSessionConfigValue::Select(_)) => {
            Err(AcpError::invalid_configuration(
                "the ACP session configuration value has the wrong kind",
            ))
        }
        (AcpSessionConfigOptionKind::Unknown, _) => Err(AcpError::invalid_configuration(
            "the ACP session configuration option kind is unsupported",
        )),
    }
}

enum PromptControl {
    Continue,
    Terminate,
}

struct ControlReceivers<'a> {
    commands: &'a async_channel::Receiver<Command>,
    termination: &'a async_channel::Receiver<TerminationRequest>,
}

async fn run_prompt(
    connection: &ConnectionTo<Agent>,
    session_id: agent_client_protocol::schema::v1::SessionId,
    prompt: Vec<ContentBlock>,
    controls: &ControlReceivers<'_>,
    timeouts: &AcpTimeouts,
    overflow: async_channel::Receiver<()>,
    shared: &Arc<Mutex<SharedState>>,
) -> Result<PromptControl, AcpError> {
    let prompt = connection
        .send_request(PromptRequest::new(session_id.clone(), prompt))
        .block_task()
        .fuse();
    let timer = async_io::Timer::after(timeouts.prompt).fuse();
    let overflow = overflow.recv().fuse();
    futures::pin_mut!(prompt);
    futures::pin_mut!(timer);
    futures::pin_mut!(overflow);

    loop {
        let command = controls.commands.recv().fuse();
        let termination_request = controls.termination.recv().fuse();
        futures::pin_mut!(command);
        futures::pin_mut!(termination_request);
        futures::select! {
            response = prompt => {
                let response = response.map_err(|_| AcpError::prompt())?;
                let finish = normalize_finish(&response);
                if finish == AcpFinishReason::Cancelled {
                    defer_terminal(shared, AcpTurnEvent::Finished(finish));
                    return Ok(PromptControl::Terminate);
                }
                send_terminal(shared, AcpTurnEvent::Finished(finish)).await;
                clear_active(shared);
                return Ok(PromptControl::Continue);
            }
            command = command => {
                match command {
                    Ok(Command::Prompt { accepted, .. }) => {
                        let _ = accepted.send(Err(AcpError::busy())).await;
                    }
                    Ok(Command::SetConfigOption { response, .. }) => {
                        let _ = response.send(Err(AcpError::busy())).await;
                    }
                    Err(_) => {
                        let _ = connection.send_notification(CancelNotification::new(session_id.clone()));
                        return Ok(PromptControl::Terminate);
                    }
                }
            }
            request = termination_request => {
                record_termination(request.map_err(|_| AcpError::closed())?, shared);
                connection
                    .send_notification(CancelNotification::new(session_id.clone()))
                    .map_err(|_| AcpError::connection())?;
                defer_terminal(
                    shared,
                    AcpTurnEvent::Finished(AcpFinishReason::Cancelled),
                );
                async_io::Timer::after(timeouts.cancellation_grace).await;
                return Ok(PromptControl::Terminate);
            }
            _ = overflow => {
                let error = AcpError::new(
                    AcpErrorKind::Protocol,
                    "the ACP adapter produced updates faster than Warp could process them",
                );
                let _ = connection.send_notification(CancelNotification::new(session_id));
                return Err(error);
            }
            _ = timer => {
                let error = AcpError::timeout("prompt processing");
                let _ = connection.send_notification(CancelNotification::new(session_id));
                return Err(error);
            }
        }
    }
}

async fn receive_permission_request(
    request: RequestPermissionRequest,
    shared: &Arc<Mutex<SharedState>>,
) -> RequestPermissionOutcome {
    let decision = {
        let mut shared = shared.lock().expect("ACP session state mutex poisoned");
        let Some(active) = shared.active.as_ref().cloned() else {
            return RequestPermissionOutcome::Cancelled;
        };
        if active.session_id != request.session_id.to_string()
            || shared.event_stream_closed
            || shared.event_overflowed
        {
            return RequestPermissionOutcome::Cancelled;
        }

        let request_id = AcpPermissionRequestId(shared.next_permission_request_id);
        shared.next_permission_request_id = shared.next_permission_request_id.wrapping_add(1);
        let option_ids = request
            .options
            .iter()
            .map(|option| option.option_id.to_string())
            .collect();
        let options = request
            .options
            .into_iter()
            .map(|option| AcpPermissionOption {
                option_id: option.option_id.to_string(),
                name: option.name,
                kind: match option.kind {
                    PermissionOptionKind::AllowOnce => AcpPermissionOptionKind::AllowOnce,
                    PermissionOptionKind::AllowAlways => AcpPermissionOptionKind::AllowAlways,
                    PermissionOptionKind::RejectOnce => AcpPermissionOptionKind::RejectOnce,
                    PermissionOptionKind::RejectAlways => AcpPermissionOptionKind::RejectAlways,
                    _ => AcpPermissionOptionKind::Unknown,
                },
            })
            .collect();
        let (response, decision) = async_channel::bounded(1);
        let event = SequencedTurnEvent {
            sequence: shared.next_turn_event_sequence,
            event: AcpTurnEvent::PermissionRequested(AcpPermissionRequest {
                request_id,
                tool_call: normalize_tool_call_update(request.tool_call),
                options,
            }),
        };
        if active.permissions.try_send(event).is_err() {
            shared.event_overflowed = true;
            let _ = active.overflow.try_send(());
            return RequestPermissionOutcome::Cancelled;
        }
        shared.next_turn_event_sequence = shared.next_turn_event_sequence.wrapping_add(1);
        shared.pending_permissions.insert(
            request_id,
            PendingPermission {
                option_ids,
                response,
            },
        );
        decision
    };

    match decision.recv().await.ok() {
        Some(AcpPermissionDecision::Selected { option_id }) => {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option_id))
        }
        Some(AcpPermissionDecision::Cancelled) | None => RequestPermissionOutcome::Cancelled,
    }
}

fn cancel_pending_permissions(shared: &mut SharedState) {
    for (_, pending) in shared.pending_permissions.drain() {
        let _ = pending.response.try_send(AcpPermissionDecision::Cancelled);
    }
}

async fn route_notification(notification: SessionNotification, shared: &Arc<Mutex<SharedState>>) {
    let mut shared = shared.lock().expect("ACP session state mutex poisoned");
    let notification_session_id = notification.session_id.to_string();
    let update = match notification.update {
        SessionUpdate::AvailableCommandsUpdate(update) => {
            if shared
                .session_id
                .as_deref()
                .is_none_or(|session_id| session_id == notification_session_id.as_str())
            {
                shared.available_commands = normalize_available_commands(update.available_commands);
            }
            return;
        }
        update => update,
    };
    if shared.session_id.as_deref() != Some(notification_session_id.as_str()) {
        return;
    }
    let Some(event) = normalize_update(update) else {
        return;
    };
    if let AcpTurnEvent::ConfigOptionsUpdated(options) = &event {
        shared.config_options.clone_from(options);
    }
    let Some(route) = shared.active.as_ref().cloned() else {
        return;
    };
    if route.session_id != notification_session_id
        || shared.event_stream_closed
        || shared.event_overflowed
    {
        return;
    }
    let event = SequencedTurnEvent {
        sequence: shared.next_turn_event_sequence,
        event,
    };
    if route.updates.try_send(event).is_err() {
        shared.event_overflowed = true;
        let _ = route.overflow.try_send(());
    } else {
        shared.next_turn_event_sequence = shared.next_turn_event_sequence.wrapping_add(1);
    }
}

fn normalize_available_commands(commands: Vec<AvailableCommand>) -> Vec<AcpAvailableCommand> {
    commands
        .into_iter()
        .take(MAX_AVAILABLE_COMMANDS)
        .filter_map(normalize_available_command)
        .collect()
}

fn normalize_available_command(command: AvailableCommand) -> Option<AcpAvailableCommand> {
    if !valid_command_text(&command.name, MAX_COMMAND_NAME_BYTES, false)
        || !valid_command_text(&command.description, MAX_COMMAND_DESCRIPTION_BYTES, true)
    {
        return None;
    }
    let input_hint = match command.input {
        Some(AvailableCommandInput::Unstructured(input)) => {
            if !valid_command_text(&input.hint, MAX_COMMAND_INPUT_HINT_BYTES, true) {
                return None;
            }
            Some(input.hint)
        }
        None => None,
        Some(_) => return None,
    };
    Some(AcpAvailableCommand {
        name: command.name,
        description: command.description,
        input_hint,
    })
}

fn valid_command_text(value: &str, max_bytes: usize, allow_empty: bool) -> bool {
    (allow_empty || !value.is_empty())
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
}

async fn send_terminal(shared: &Arc<Mutex<SharedState>>, event: AcpTurnEvent) {
    let route = {
        let mut shared = shared.lock().expect("ACP session state mutex poisoned");
        shared.event_stream_closed = true;
        cancel_pending_permissions(&mut shared);
        shared.active.as_ref().map(|active| {
            (
                active.permissions.clone(),
                active.updates.clone(),
                active.terminal.clone(),
            )
        })
    };
    if let Some((permissions, updates, terminal)) = route {
        permissions.close();
        updates.close();
        let _ = terminal.send(event).await;
    }
}

fn record_termination(request: TerminationRequest, shared: &Arc<Mutex<SharedState>>) {
    let mut shared = shared.lock().expect("ACP session state mutex poisoned");
    cancel_pending_permissions(&mut shared);
    shared.termination_ack = Some(request.ack);
}

fn defer_terminal(shared: &Arc<Mutex<SharedState>>, event: AcpTurnEvent) {
    shared
        .lock()
        .expect("ACP session state mutex poisoned")
        .deferred_terminal = Some(event);
}

fn clear_active(shared: &Arc<Mutex<SharedState>>) {
    let mut shared = shared.lock().expect("ACP session state mutex poisoned");
    cancel_pending_permissions(&mut shared);
    shared.active = None;
}

async fn with_timeout<T>(
    future: impl Future<Output = Result<T, agent_client_protocol::Error>> + Send,
    timeout: Duration,
    timeout_error: AcpError,
    operation_error: AcpError,
    termination: &async_channel::Receiver<TerminationRequest>,
    shared: &Arc<Mutex<SharedState>>,
) -> Result<T, AcpError> {
    let future = future.fuse();
    let timer = async_io::Timer::after(timeout).fuse();
    let termination_request = termination.recv().fuse();
    futures::pin_mut!(future);
    futures::pin_mut!(timer);
    futures::pin_mut!(termination_request);
    futures::select! {
        result = future => result.map_err(|_| operation_error),
        _ = timer => Err(timeout_error),
        request = termination_request => {
            record_termination(request.map_err(|_| AcpError::closed())?, shared);
            Err(AcpError::closed())
        }
    }
}

fn normalize_config_options(options: Vec<SessionConfigOption>) -> Vec<AcpSessionConfigOption> {
    options.into_iter().map(normalize_config_option).collect()
}

fn normalize_config_option(option: SessionConfigOption) -> AcpSessionConfigOption {
    AcpSessionConfigOption {
        id: option.id.to_string(),
        name: option.name,
        description: option.description,
        category: option.category.map(|category| match category {
            SessionConfigOptionCategory::Mode => AcpSessionConfigOptionCategory::Mode,
            SessionConfigOptionCategory::Model => AcpSessionConfigOptionCategory::Model,
            SessionConfigOptionCategory::ModelConfig => AcpSessionConfigOptionCategory::ModelConfig,
            SessionConfigOptionCategory::ThoughtLevel => {
                AcpSessionConfigOptionCategory::ThoughtLevel
            }
            SessionConfigOptionCategory::Other(category) => {
                AcpSessionConfigOptionCategory::Other(category)
            }
            _ => AcpSessionConfigOptionCategory::Unknown,
        }),
        kind: match option.kind {
            SessionConfigKind::Select(select) => AcpSessionConfigOptionKind::Select {
                current_value: select.current_value.to_string(),
                options: normalize_select_options(select.options),
            },
            SessionConfigKind::Boolean(boolean) => AcpSessionConfigOptionKind::Boolean {
                current_value: boolean.current_value,
            },
            _ => AcpSessionConfigOptionKind::Unknown,
        },
    }
}

fn normalize_select_options(
    options: SessionConfigSelectOptions,
) -> Vec<AcpSessionConfigSelectOption> {
    let options = match options {
        SessionConfigSelectOptions::Ungrouped(options) => options,
        SessionConfigSelectOptions::Grouped(groups) => {
            groups.into_iter().flat_map(|group| group.options).collect()
        }
        _ => Vec::new(),
    };
    options
        .into_iter()
        .map(|option| AcpSessionConfigSelectOption {
            value: option.value.to_string(),
            name: option.name,
            description: option.description,
        })
        .collect()
}

fn normalize_update(update: SessionUpdate) -> Option<AcpTurnEvent> {
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => {
            normalize_content_delta(chunk).map(AcpTurnEvent::TextDelta)
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            normalize_content_delta(chunk).map(AcpTurnEvent::ReasoningDelta)
        }
        SessionUpdate::Plan(plan) => Some(AcpTurnEvent::PlanUpdated(AcpPlan {
            entries: plan
                .entries
                .into_iter()
                .map(|entry| AcpPlanEntry {
                    content: entry.content,
                    priority: match entry.priority {
                        PlanEntryPriority::High => AcpPlanPriority::High,
                        PlanEntryPriority::Medium => AcpPlanPriority::Medium,
                        PlanEntryPriority::Low => AcpPlanPriority::Low,
                        _ => AcpPlanPriority::Unknown,
                    },
                    status: match entry.status {
                        PlanEntryStatus::Pending => AcpPlanStatus::Pending,
                        PlanEntryStatus::InProgress => AcpPlanStatus::InProgress,
                        PlanEntryStatus::Completed => AcpPlanStatus::Completed,
                        _ => AcpPlanStatus::Unknown,
                    },
                })
                .collect(),
        })),
        SessionUpdate::ToolCall(tool_call) => Some(AcpTurnEvent::ToolCallUpdated(
            normalize_tool_call(tool_call),
        )),
        SessionUpdate::ToolCallUpdate(update) => Some(AcpTurnEvent::ToolCallUpdated(
            normalize_tool_call_update(update),
        )),
        SessionUpdate::ConfigOptionUpdate(update) => Some(AcpTurnEvent::ConfigOptionsUpdated(
            normalize_config_options(update.config_options),
        )),
        SessionUpdate::UsageUpdate(usage) => Some(AcpTurnEvent::UsageUpdated(AcpUsage {
            used_tokens: usage.used,
            context_window_tokens: usage.size,
            cost: usage.cost.map(|cost| AcpCost {
                amount: cost.amount,
                currency: cost.currency,
            }),
        })),
        SessionUpdate::UserMessageChunk(_)
        | SessionUpdate::AvailableCommandsUpdate(_)
        | SessionUpdate::CurrentModeUpdate(_)
        | SessionUpdate::SessionInfoUpdate(_) => None,
        _ => None,
    }
}

fn normalize_content_delta(
    chunk: agent_client_protocol::schema::v1::ContentChunk,
) -> Option<AcpContentDelta> {
    let ContentBlock::Text(text) = chunk.content else {
        return None;
    };
    Some(AcpContentDelta {
        text: text.text,
        message_id: chunk.message_id.map(|id| id.to_string()),
    })
}

fn normalize_tool_call(tool_call: ToolCall) -> AcpToolCallUpdate {
    AcpToolCallUpdate {
        tool_call_id: tool_call.tool_call_id.to_string(),
        title: Some(tool_call.title),
        kind: Some(normalize_tool_kind(tool_call.kind)),
        status: Some(normalize_tool_status(tool_call.status)),
        content: Some(normalize_tool_content(tool_call.content)),
        locations: Some(
            tool_call
                .locations
                .into_iter()
                .map(|location| AcpToolLocation {
                    path: location.path.to_string_lossy().into_owned(),
                    line: location.line,
                })
                .collect(),
        ),
        raw_input: tool_call.raw_input.map(AcpRedactedValue::new),
        raw_output: tool_call.raw_output.map(AcpRedactedValue::new),
        meta: tool_call
            .meta
            .map(serde_json::Value::Object)
            .map(AcpRedactedValue::new),
    }
}

fn normalize_tool_call_update(update: ToolCallUpdate) -> AcpToolCallUpdate {
    AcpToolCallUpdate {
        tool_call_id: update.tool_call_id.to_string(),
        title: update.fields.title,
        kind: update.fields.kind.map(normalize_tool_kind),
        status: update.fields.status.map(normalize_tool_status),
        content: update.fields.content.map(normalize_tool_content),
        locations: update.fields.locations.map(|locations| {
            locations
                .into_iter()
                .map(|location| AcpToolLocation {
                    path: location.path.to_string_lossy().into_owned(),
                    line: location.line,
                })
                .collect()
        }),
        raw_input: update.fields.raw_input.map(AcpRedactedValue::new),
        raw_output: update.fields.raw_output.map(AcpRedactedValue::new),
        meta: update
            .meta
            .map(serde_json::Value::Object)
            .map(AcpRedactedValue::new),
    }
}

fn normalize_tool_kind(kind: ToolKind) -> AcpToolKind {
    match kind {
        ToolKind::Read => AcpToolKind::Read,
        ToolKind::Edit => AcpToolKind::Edit,
        ToolKind::Delete => AcpToolKind::Delete,
        ToolKind::Move => AcpToolKind::Move,
        ToolKind::Search => AcpToolKind::Search,
        ToolKind::Execute => AcpToolKind::Execute,
        ToolKind::Think => AcpToolKind::Think,
        ToolKind::Fetch => AcpToolKind::Fetch,
        ToolKind::SwitchMode => AcpToolKind::SwitchMode,
        ToolKind::Other => AcpToolKind::Other,
        _ => AcpToolKind::Unknown,
    }
}

fn normalize_tool_status(status: ToolCallStatus) -> AcpToolStatus {
    match status {
        ToolCallStatus::Pending => AcpToolStatus::Pending,
        ToolCallStatus::InProgress => AcpToolStatus::InProgress,
        ToolCallStatus::Completed => AcpToolStatus::Completed,
        ToolCallStatus::Failed => AcpToolStatus::Failed,
        _ => AcpToolStatus::Unknown,
    }
}

fn normalize_tool_content(content: Vec<ToolCallContent>) -> Vec<AcpToolContent> {
    content
        .into_iter()
        .filter_map(|content| match content {
            ToolCallContent::Content(content) => match content.content {
                ContentBlock::Text(text) => Some(AcpToolContent::Text(text.text)),
                _ => None,
            },
            ToolCallContent::Diff(diff) => Some(AcpToolContent::Diff {
                path: diff.path.to_string_lossy().into_owned(),
                old_text: diff.old_text,
                new_text: diff.new_text,
            }),
            ToolCallContent::Terminal(terminal) => Some(AcpToolContent::Terminal {
                terminal_id: terminal.terminal_id.to_string(),
            }),
            _ => None,
        })
        .collect()
}

fn normalize_finish(response: &PromptResponse) -> AcpFinishReason {
    match response.stop_reason {
        StopReason::EndTurn => AcpFinishReason::EndTurn,
        StopReason::MaxTokens => AcpFinishReason::MaxTokens,
        StopReason::MaxTurnRequests => AcpFinishReason::MaxTurnRequests,
        StopReason::Refusal => AcpFinishReason::Refusal,
        StopReason::Cancelled => AcpFinishReason::Cancelled,
        _ => AcpFinishReason::Unknown,
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
