use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use acp_client::{
    AcpAvailableCommand, AcpConversationSession, AcpErrorKind, AcpExecutableReadiness,
    AcpFinishReason, AcpLaunchConfig, AcpMcpEnvironmentVariable, AcpMcpServer,
    AcpPermissionDecision, AcpPermissionOptionKind, AcpPermissionRequest, AcpPermissionRequestId,
    AcpPlan, AcpPlanPriority, AcpPlanStatus, AcpPrompt, AcpRedactedValue, AcpSessionConfigOption,
    AcpSessionConfigValue, AcpSessionHandle, AcpSessionStart, AcpToolCallUpdate, AcpToolContent,
    AcpToolKind, AcpToolLocation, AcpToolStatus, AcpTurnEvent, executable_readiness,
};
use anyhow::{Context as _, anyhow};
use futures::future::{BoxFuture, FutureExt, Shared};
use handlebars::get_arguments;
use parking_lot::Mutex;
use settings::Setting;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;
use warp_core::send_telemetry_from_ctx;
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

use super::{
    AcpAgentConfig, AcpAgentId, AgentBackendContentSnapshot, AgentBackendEvent,
    AgentBackendFinishReason, AgentBackendUsage, LocalAcpTelemetryEvent,
};
use crate::ai::agent::CancellationReason;
use crate::ai::agent::conversation::AIConversationId;
use crate::ai::blocklist::history_model::BlocklistAIHistoryEvent;
use crate::ai::blocklist::{BlocklistAIHistoryModel, ResponseStreamId};
use crate::ai::mcp::parsing::resolve_json;
use crate::ai::mcp::{MCPServer, MCPServerExt, TemplatableMCPServerManager, TransportType};
use crate::settings::{AISettings, AcpAgentLaunchSettings};

const LOCAL_EVENT_CHANNEL_CAPACITY: usize = 64;
const PLAN_MESSAGE_ID: &str = "local-acp:plan";

type SharedTermination = Shared<BoxFuture<'static, Result<(), acp_client::AcpError>>>;

#[derive(Clone)]
struct ManagedAcpSession {
    generation: u64,
    handle: AcpSessionHandle,
    termination: Arc<AsyncMutex<Option<SharedTermination>>>,
}

impl ManagedAcpSession {
    async fn terminate(&self) -> Result<(), acp_client::AcpError> {
        let termination = {
            let mut termination = self.termination.lock().await;
            termination
                .get_or_insert_with(|| {
                    let handle = self.handle.clone();
                    async move { handle.shutdown().await }.boxed().shared()
                })
                .clone()
        };
        termination.await
    }
}

#[derive(Default)]
struct AcpSessionRegistryState {
    next_generation: u64,
    sessions: HashMap<AIConversationId, ManagedAcpSession>,
}

#[derive(Clone, Default)]
pub(crate) struct AcpSessionRegistry {
    state: Arc<Mutex<AcpSessionRegistryState>>,
}

impl AcpSessionRegistry {
    fn current(&self, conversation_id: AIConversationId) -> Option<ManagedAcpSession> {
        self.state.lock().sessions.get(&conversation_id).cloned()
    }

    fn get_or_start(
        &self,
        conversation_id: AIConversationId,
        config: AcpLaunchConfig,
    ) -> Result<(ManagedAcpSession, Option<acp_client::AcpSessionLaunch>), acp_client::AcpError>
    {
        let mut state = self.state.lock();
        if let Some(session) = state.sessions.get(&conversation_id).cloned() {
            return Ok((session, None));
        }

        let launch = AcpConversationSession::start(config)?;
        let session = ManagedAcpSession {
            generation: state.next_generation,
            handle: launch.handle(),
            termination: Arc::new(AsyncMutex::new(None)),
        };
        state.next_generation = state.next_generation.wrapping_add(1);
        state.sessions.insert(conversation_id, session.clone());
        Ok((session, Some(launch)))
    }

    fn remove_if_current(&self, conversation_id: AIConversationId, generation: u64) {
        let mut state = self.state.lock();
        let current_generation = state
            .sessions
            .get(&conversation_id)
            .map(|session| session.generation);
        if generation_is_current(current_generation, generation) {
            state.sessions.remove(&conversation_id);
        }
    }
}

fn generation_is_current(current: Option<u64>, expected: u64) -> bool {
    current == Some(expected)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AcpBackendPermissionId(u64);

impl AcpBackendPermissionId {
    #[cfg(any(test, feature = "test-util"))]
    pub fn new_for_test(value: u64) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AcpBackendPermissionOptionId(usize);

impl AcpBackendPermissionOptionId {
    #[cfg(any(test, feature = "test-util"))]
    pub fn new_for_test(value: usize) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpBackendPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    Unknown,
}

impl AcpBackendPermissionOptionKind {
    pub fn is_allow(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }

    pub fn is_reject(self) -> bool {
        matches!(self, Self::RejectOnce | Self::RejectAlways)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpBackendPermissionOption {
    pub id: AcpBackendPermissionOptionId,
    pub name: String,
    pub kind: AcpBackendPermissionOptionKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcpBackendPermissionState {
    Pending,
    Allowed { option_name: String },
    Denied { option_name: String },
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcpBackendPermissionSnapshot {
    pub id: AcpBackendPermissionId,
    pub conversation_id: AIConversationId,
    pub tool_message_id: String,
    pub title: String,
    pub options: Vec<AcpBackendPermissionOption>,
    pub state: AcpBackendPermissionState,
}

struct AcpBackendPermissionControl {
    generation: u64,
    request_id: AcpPermissionRequestId,
    option_ids: Vec<String>,
}

struct AcpBackendPermissionEntry {
    snapshot: AcpBackendPermissionSnapshot,
    control: Option<AcpBackendPermissionControl>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpSessionManagerEvent {
    PermissionChanged(AcpBackendPermissionId),
    ConfigOptionsChanged(AIConversationId),
    AvailableCommandsChanged(AIConversationId),
}

pub struct AcpSessionManager {
    sessions: AcpSessionRegistry,
    next_permission_id: u64,
    permissions: HashMap<AcpBackendPermissionId, AcpBackendPermissionEntry>,
    config_options: HashMap<AIConversationId, Vec<AcpSessionConfigOption>>,
    available_commands: HashMap<AIConversationId, Vec<AcpAvailableCommand>>,
}

impl AcpSessionManager {
    pub(crate) fn new(ctx: &mut ModelContext<Self>) -> Self {
        let history = BlocklistAIHistoryModel::handle(ctx);
        ctx.subscribe_to_model(&history, |manager, _, event, ctx| {
            if let BlocklistAIHistoryEvent::RemoveConversation {
                conversation_id, ..
            }
            | BlocklistAIHistoryEvent::DeletedConversation {
                conversation_id, ..
            } = event
            {
                manager.shutdown_session(*conversation_id, ctx);
                return;
            }
            if let BlocklistAIHistoryEvent::ClearedConversationsForTerminalSurface {
                cleared_conversation_ids,
                ..
            } = event
            {
                for conversation_id in cleared_conversation_ids {
                    manager.shutdown_session(*conversation_id, ctx);
                }
            }
        });
        Self {
            sessions: AcpSessionRegistry::default(),
            next_permission_id: 0,
            permissions: HashMap::new(),
            config_options: HashMap::new(),
            available_commands: HashMap::new(),
        }
    }

    pub(crate) fn sessions(&self) -> AcpSessionRegistry {
        self.sessions.clone()
    }

    pub(crate) fn shutdown_session(
        &mut self,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) {
        self.cancel_permissions_for_conversation(conversation_id, ctx);
        self.permissions
            .retain(|_, entry| entry.snapshot.conversation_id != conversation_id);
        self.config_options.remove(&conversation_id);
        self.available_commands.remove(&conversation_id);
        let Some(session) = self.sessions.current(conversation_id) else {
            return;
        };
        let generation = session.generation;
        let _ = ctx.spawn(
            async move { session.terminate().await },
            move |manager, _, _| {
                manager
                    .sessions
                    .remove_if_current(conversation_id, generation);
            },
        );
    }

    pub(crate) fn register_permission(
        &mut self,
        conversation_id: AIConversationId,
        request: AcpPermissionRequest,
        ctx: &mut ModelContext<Self>,
    ) -> Option<AcpBackendPermissionId> {
        let session = self.sessions.current(conversation_id)?;
        let tool_message_id = acp_tool_message_id(&request.tool_call.tool_call_id);
        if self.permissions.values().any(|entry| {
            entry.snapshot.conversation_id == conversation_id
                && entry.snapshot.tool_message_id == tool_message_id
                && entry.control.is_some()
        }) {
            let handle = session.handle;
            let request_id = request.request_id;
            let _ = ctx.spawn(
                async move {
                    handle
                        .respond_to_permission(request_id, AcpPermissionDecision::Cancelled)
                        .await
                },
                |_, _, _| {},
            );
            return None;
        }

        let permission_id = AcpBackendPermissionId(self.next_permission_id);
        self.next_permission_id = self.next_permission_id.wrapping_add(1);
        let title = request
            .tool_call
            .title
            .clone()
            .unwrap_or_else(|| "Tool call".to_string());
        let mut option_ids = Vec::with_capacity(request.options.len());
        let options = request
            .options
            .into_iter()
            .enumerate()
            .map(|(index, option)| {
                option_ids.push(option.option_id);
                AcpBackendPermissionOption {
                    id: AcpBackendPermissionOptionId(index),
                    name: option.name,
                    kind: normalize_permission_option_kind(option.kind),
                }
            })
            .collect();
        self.permissions.insert(
            permission_id,
            AcpBackendPermissionEntry {
                snapshot: AcpBackendPermissionSnapshot {
                    id: permission_id,
                    conversation_id,
                    tool_message_id,
                    title,
                    options,
                    state: AcpBackendPermissionState::Pending,
                },
                control: Some(AcpBackendPermissionControl {
                    generation: session.generation,
                    request_id: request.request_id,
                    option_ids,
                }),
            },
        );
        ctx.emit(AcpSessionManagerEvent::PermissionChanged(permission_id));
        ctx.notify();
        Some(permission_id)
    }

    pub fn set_config_options(
        &mut self,
        conversation_id: AIConversationId,
        options: Vec<AcpSessionConfigOption>,
        ctx: &mut ModelContext<Self>,
    ) {
        self.config_options.insert(conversation_id, options);
        ctx.emit(AcpSessionManagerEvent::ConfigOptionsChanged(
            conversation_id,
        ));
        ctx.notify();
    }

    pub fn config_options(&self, conversation_id: AIConversationId) -> &[AcpSessionConfigOption] {
        self.config_options
            .get(&conversation_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn set_available_commands(
        &mut self,
        conversation_id: AIConversationId,
        commands: Vec<AcpAvailableCommand>,
        ctx: &mut ModelContext<Self>,
    ) {
        if self.available_commands.get(&conversation_id) == Some(&commands) {
            return;
        }
        self.available_commands.insert(conversation_id, commands);
        ctx.emit(AcpSessionManagerEvent::AvailableCommandsChanged(
            conversation_id,
        ));
        ctx.notify();
    }

    pub fn available_commands(&self, conversation_id: AIConversationId) -> &[AcpAvailableCommand] {
        self.available_commands
            .get(&conversation_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn is_available_command_input(
        &self,
        conversation_id: AIConversationId,
        input: &str,
    ) -> bool {
        let Some(command_name) = input
            .trim()
            .strip_prefix('/')
            .and_then(|input| input.split_whitespace().next())
        else {
            return false;
        };
        self.available_commands(conversation_id)
            .iter()
            .any(|command| command.name == command_name)
    }

    pub fn set_config_option(
        &mut self,
        conversation_id: AIConversationId,
        config_id: String,
        value: AcpSessionConfigValue,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let Some(session) = self.sessions.current(conversation_id) else {
            return false;
        };
        let handle = session.handle;
        let _ = ctx.spawn(
            async move { handle.set_config_option(config_id, value).await },
            move |manager, result, ctx| {
                if result.is_ok()
                    && let Some(session) = manager.sessions.current(conversation_id)
                {
                    manager.set_config_options(
                        conversation_id,
                        session.handle.config_options(),
                        ctx,
                    );
                }
            },
        );
        true
    }

    pub fn permission(
        &self,
        permission_id: AcpBackendPermissionId,
    ) -> Option<&AcpBackendPermissionSnapshot> {
        self.permissions
            .get(&permission_id)
            .map(|entry| &entry.snapshot)
    }

    fn has_pending_permission_for_tool_call(
        &self,
        conversation_id: AIConversationId,
        tool_call_id: &str,
    ) -> bool {
        let tool_message_id = acp_tool_message_id(tool_call_id);
        self.permissions.values().any(|entry| {
            entry.snapshot.conversation_id == conversation_id
                && entry.snapshot.tool_message_id == tool_message_id
                && entry.control.is_some()
        })
    }

    pub fn pending_permission_for_conversation(
        &self,
        conversation_id: AIConversationId,
    ) -> Option<&AcpBackendPermissionSnapshot> {
        self.permissions
            .values()
            .filter(|entry| {
                entry.snapshot.conversation_id == conversation_id
                    && matches!(entry.snapshot.state, AcpBackendPermissionState::Pending)
            })
            .min_by_key(|entry| entry.snapshot.id)
            .map(|entry| &entry.snapshot)
    }

    pub fn permission_for_message(
        &self,
        conversation_id: AIConversationId,
        tool_message_id: &str,
    ) -> Option<AcpBackendPermissionSnapshot> {
        self.permissions
            .values()
            .filter(|entry| {
                entry.snapshot.conversation_id == conversation_id
                    && entry.snapshot.tool_message_id == tool_message_id
            })
            .max_by_key(|entry| entry.snapshot.id.0)
            .map(|entry| entry.snapshot.clone())
    }

    pub fn respond_to_permission(
        &mut self,
        permission_id: AcpBackendPermissionId,
        option_id: AcpBackendPermissionOptionId,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let Some(entry) = self.permissions.get_mut(&permission_id) else {
            return false;
        };
        let Some(control) = entry.control.take() else {
            return false;
        };
        let Some(session) = self.sessions.current(entry.snapshot.conversation_id) else {
            entry.snapshot.state = AcpBackendPermissionState::Cancelled;
            self.emit_permission_changed(permission_id, ctx);
            return false;
        };
        if session.generation != control.generation {
            entry.snapshot.state = AcpBackendPermissionState::Cancelled;
            self.emit_permission_changed(permission_id, ctx);
            return false;
        }
        let Some(option) = entry.snapshot.options.get(option_id.0) else {
            entry.control = Some(control);
            return false;
        };
        let Some(raw_option_id) = control.option_ids.get(option_id.0).cloned() else {
            entry.control = Some(control);
            return false;
        };
        let Some(state) = permission_state_for_option(option) else {
            entry.control = Some(control);
            return false;
        };
        entry.snapshot.state = state;
        let request_id = control.request_id;
        let handle = session.handle;
        self.emit_permission_changed(permission_id, ctx);
        let _ = ctx.spawn(
            async move {
                handle
                    .respond_to_permission(
                        request_id,
                        AcpPermissionDecision::Selected {
                            option_id: raw_option_id,
                        },
                    )
                    .await
            },
            move |manager, result, ctx| {
                if result.is_err() {
                    manager.mark_permission_cancelled(permission_id, ctx);
                }
            },
        );
        true
    }

    pub fn cancel_permission(
        &mut self,
        permission_id: AcpBackendPermissionId,
        ctx: &mut ModelContext<Self>,
    ) -> bool {
        let Some(entry) = self.permissions.get_mut(&permission_id) else {
            return false;
        };
        let Some(control) = entry.control.take() else {
            return false;
        };
        entry.snapshot.state = AcpBackendPermissionState::Cancelled;
        let session = self.sessions.current(entry.snapshot.conversation_id);
        self.emit_permission_changed(permission_id, ctx);
        if let Some(session) = session
            && session.generation == control.generation
        {
            let handle = session.handle;
            let _ = ctx.spawn(
                async move {
                    handle
                        .respond_to_permission(control.request_id, AcpPermissionDecision::Cancelled)
                        .await
                },
                |_, _, _| {},
            );
        }
        true
    }

    pub(crate) fn cancel_permissions_for_conversation(
        &mut self,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) {
        let permission_ids = self
            .permissions
            .iter_mut()
            .filter_map(|(permission_id, entry)| {
                if entry.snapshot.conversation_id == conversation_id
                    && entry.control.take().is_some()
                {
                    entry.snapshot.state = AcpBackendPermissionState::Cancelled;
                    Some(*permission_id)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for permission_id in permission_ids {
            self.emit_permission_changed(permission_id, ctx);
        }
    }

    fn mark_permission_cancelled(
        &mut self,
        permission_id: AcpBackendPermissionId,
        ctx: &mut ModelContext<Self>,
    ) {
        let Some(entry) = self.permissions.get_mut(&permission_id) else {
            return;
        };
        entry.control = None;
        entry.snapshot.state = AcpBackendPermissionState::Cancelled;
        self.emit_permission_changed(permission_id, ctx);
    }

    fn emit_permission_changed(
        &self,
        permission_id: AcpBackendPermissionId,
        ctx: &mut ModelContext<Self>,
    ) {
        ctx.emit(AcpSessionManagerEvent::PermissionChanged(permission_id));
        ctx.notify();
    }
}

fn acp_tool_message_id(tool_call_id: &str) -> String {
    format!("local-acp:tool:{tool_call_id}")
}

fn normalize_permission_option_kind(
    kind: AcpPermissionOptionKind,
) -> AcpBackendPermissionOptionKind {
    match kind {
        AcpPermissionOptionKind::AllowOnce => AcpBackendPermissionOptionKind::AllowOnce,
        AcpPermissionOptionKind::AllowAlways => AcpBackendPermissionOptionKind::AllowAlways,
        AcpPermissionOptionKind::RejectOnce => AcpBackendPermissionOptionKind::RejectOnce,
        AcpPermissionOptionKind::RejectAlways => AcpBackendPermissionOptionKind::RejectAlways,
        AcpPermissionOptionKind::Unknown => AcpBackendPermissionOptionKind::Unknown,
    }
}

fn permission_state_for_option(
    option: &AcpBackendPermissionOption,
) -> Option<AcpBackendPermissionState> {
    if option.kind.is_allow() {
        Some(AcpBackendPermissionState::Allowed {
            option_name: option.name.clone(),
        })
    } else if option.kind.is_reject() {
        Some(AcpBackendPermissionState::Denied {
            option_name: option.name.clone(),
        })
    } else {
        None
    }
}

impl Entity for AcpSessionManager {
    type Event = AcpSessionManagerEvent;
}

impl SingletonEntity for AcpSessionManager {}

#[derive(Clone, Debug)]
pub(crate) enum LocalAcpResponseStreamEvent {
    Backend(AgentBackendEvent),
    SessionEstablished {
        conversation_id: AIConversationId,
        session_id: String,
    },
    Cancelled {
        reason: CancellationReason,
        conversation_id: AIConversationId,
    },
}

#[derive(Debug)]
enum LocalAcpProducerEvent {
    Turn(Box<AcpTurnEvent>),
    SessionEstablished(String),
    SessionState {
        available_commands: Vec<AcpAvailableCommand>,
        config_options: Vec<AcpSessionConfigOption>,
    },
    CancellationCompleted,
    CancellationFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentChannel {
    Text,
    Reasoning,
}

#[derive(Default)]
struct ToolCallSnapshot {
    title: Option<String>,
    kind: Option<AcpToolKind>,
    status: Option<AcpToolStatus>,
    content: Vec<AcpToolContent>,
    locations: Vec<AcpToolLocation>,
    raw_input: Option<AcpRedactedValue>,
    raw_output: Option<AcpRedactedValue>,
    meta: Option<AcpRedactedValue>,
}

#[derive(Clone, Debug)]
pub(crate) struct ApprovedAcpLaunchConfig(AcpLaunchConfig);

impl ApprovedAcpLaunchConfig {
    fn into_inner(self) -> AcpLaunchConfig {
        self.0
    }
}

pub(crate) struct LocalAcpRequest {
    pub id: ResponseStreamId,
    pub conversation_id: AIConversationId,
    pub prompt: AcpPrompt,
    pub launch_config: ApprovedAcpLaunchConfig,
}

struct RunTurnRequest {
    conversation_id: AIConversationId,
    prompt: AcpPrompt,
    launch_config: ApprovedAcpLaunchConfig,
    sessions: AcpSessionRegistry,
    cancelled: Arc<AtomicBool>,
    termination_started: Arc<AtomicBool>,
    events_tx: async_channel::Sender<LocalAcpProducerEvent>,
}

pub(crate) struct LocalAcpResponseStream {
    id: ResponseStreamId,
    conversation_id: AIConversationId,
    sessions: AcpSessionRegistry,
    cancelled: Arc<AtomicBool>,
    termination_started: Arc<AtomicBool>,
    cancellation: Option<(CancellationReason, AIConversationId)>,
    cancellation_waiting_for_session: bool,
    terminal_event_emitted: bool,
    next_content_ordinal: usize,
    active_content: Option<(ContentChannel, Option<String>, String)>,
    content_by_message_id: HashMap<String, String>,
    tool_calls: HashMap<String, ToolCallSnapshot>,
}

impl LocalAcpResponseStream {
    pub(crate) fn new(
        request: LocalAcpRequest,
        sessions: AcpSessionRegistry,
        ctx: &mut ModelContext<Self>,
    ) -> Self {
        let LocalAcpRequest {
            id,
            conversation_id,
            prompt,
            launch_config,
        } = request;
        let cancelled = Arc::new(AtomicBool::new(false));
        let producer_cancelled = cancelled.clone();
        let termination_started = Arc::new(AtomicBool::new(false));
        let producer_termination_started = termination_started.clone();
        let producer_sessions = sessions.clone();
        let (events_tx, events_rx) = async_channel::bounded(LOCAL_EVENT_CHANNEL_CAPACITY);
        let background = ctx.background_executor();

        background
            .spawn(async move {
                let result = run_turn(RunTurnRequest {
                    conversation_id,
                    prompt,
                    launch_config,
                    sessions: producer_sessions,
                    cancelled: producer_cancelled.clone(),
                    termination_started: producer_termination_started.clone(),
                    events_tx: events_tx.clone(),
                })
                .await;
                if let Err(error) = result {
                    if producer_cancelled.load(Ordering::Acquire) {
                        if producer_termination_started
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            let _ = events_tx
                                .send(LocalAcpProducerEvent::CancellationCompleted)
                                .await;
                        }
                    } else {
                        let _ = events_tx
                            .send(LocalAcpProducerEvent::Turn(Box::new(AcpTurnEvent::Failed(
                                acp_client::AcpTurnFailure {
                                    message: error.to_string(),
                                },
                            ))))
                            .await;
                    }
                }
            })
            .detach();

        ctx.spawn_stream_local(
            events_rx,
            move |stream, event, ctx| {
                stream.handle_producer_event(conversation_id, event, ctx);
            },
            |stream, ctx| {
                if stream.terminal_event_emitted {
                    return;
                }
                if stream.cancelled.load(Ordering::Acquire) {
                    if !stream.cancellation_waiting_for_session {
                        stream.emit_cancellation(ctx);
                    }
                } else {
                    stream.emit_terminal(
                        AgentBackendEvent::Failed {
                            message: "The local ACP event stream ended unexpectedly".to_string(),
                        },
                        ctx,
                    );
                }
            },
        );

        Self {
            id,
            conversation_id,
            sessions,
            cancelled,
            termination_started,
            cancellation: None,
            cancellation_waiting_for_session: false,
            terminal_event_emitted: false,
            next_content_ordinal: 0,
            active_content: None,
            content_by_message_id: HashMap::new(),
            tool_calls: HashMap::new(),
        }
    }

    pub(crate) fn id(&self) -> &ResponseStreamId {
        &self.id
    }

    pub(crate) fn cancel(
        &mut self,
        reason: CancellationReason,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<Self>,
    ) {
        if self.terminal_event_emitted {
            return;
        }

        self.cancelled.store(true, Ordering::Release);
        self.cancellation = Some((reason, conversation_id));
        self.cancellation_waiting_for_session = true;
        if let Some(session) = self.sessions.current(conversation_id)
            && self
                .termination_started
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let generation = session.generation;
            let _ = ctx.spawn(
                async move { session.terminate().await },
                move |stream, result, ctx| {
                    stream
                        .sessions
                        .remove_if_current(conversation_id, generation);
                    stream.cancellation_waiting_for_session = false;
                    match result {
                        Ok(()) => stream.emit_cancellation(ctx),
                        Err(_) => {
                            stream.cancellation.take();
                            stream.emit_terminal(
                                AgentBackendEvent::Failed {
                                    message: "Failed to stop the local ACP session cleanly"
                                        .to_string(),
                                },
                                ctx,
                            );
                        }
                    }
                },
            );
        }
    }

    fn handle_producer_event(
        &mut self,
        conversation_id: AIConversationId,
        event: LocalAcpProducerEvent,
        ctx: &mut ModelContext<Self>,
    ) {
        match event {
            LocalAcpProducerEvent::Turn(event) => self.handle_acp_event(*event, ctx),
            LocalAcpProducerEvent::SessionEstablished(session_id) => {
                if !self.cancelled.load(Ordering::Acquire) {
                    ctx.emit(LocalAcpResponseStreamEvent::SessionEstablished {
                        conversation_id,
                        session_id,
                    });
                }
            }
            LocalAcpProducerEvent::SessionState {
                available_commands,
                config_options,
            } => {
                AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| {
                    manager.set_available_commands(conversation_id, available_commands, ctx);
                    manager.set_config_options(conversation_id, config_options, ctx);
                });
            }
            LocalAcpProducerEvent::CancellationCompleted => {
                self.cancellation_waiting_for_session = false;
                self.emit_cancellation(ctx);
            }
            LocalAcpProducerEvent::CancellationFailed => {
                self.cancellation_waiting_for_session = false;
                self.cancellation.take();
                self.emit_terminal(
                    AgentBackendEvent::Failed {
                        message: "Failed to stop the local ACP session cleanly".to_string(),
                    },
                    ctx,
                );
            }
        }
    }

    fn handle_acp_event(&mut self, event: AcpTurnEvent, ctx: &mut ModelContext<Self>) {
        if self.terminal_event_emitted {
            return;
        }
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }

        match event {
            AcpTurnEvent::TextDelta(delta) => {
                let snapshot =
                    self.append_content(ContentChannel::Text, delta.message_id, delta.text);
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::TextUpdated(snapshot),
                ));
            }
            AcpTurnEvent::ReasoningDelta(delta) => {
                let snapshot =
                    self.append_content(ContentChannel::Reasoning, delta.message_id, delta.text);
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::ReasoningUpdated(snapshot),
                ));
            }
            AcpTurnEvent::PlanUpdated(plan) => {
                self.break_content_sequence();
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::PlanUpdated(AgentBackendContentSnapshot {
                        message_id: PLAN_MESSAGE_ID.to_string(),
                        markdown: format_plan(&plan),
                    }),
                ));
            }
            AcpTurnEvent::ToolCallUpdated(update) => self.handle_tool_call_update(update, ctx),
            AcpTurnEvent::PermissionRequested(request) => {
                let is_duplicate = AcpSessionManager::as_ref(ctx)
                    .has_pending_permission_for_tool_call(
                        self.conversation_id,
                        &request.tool_call.tool_call_id,
                    );
                if is_duplicate {
                    AcpSessionManager::handle(ctx).update(ctx, |manager, ctx| {
                        manager.register_permission(self.conversation_id, request, ctx);
                    });
                    return;
                }
                self.handle_tool_call_update(request.tool_call.clone(), ctx);
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::PermissionRequested(Box::new(request)),
                ));
            }
            AcpTurnEvent::ConfigOptionsUpdated(options) => {
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::ConfigOptionsUpdated(options),
                ));
            }
            AcpTurnEvent::UsageUpdated(usage) => {
                ctx.emit(LocalAcpResponseStreamEvent::Backend(
                    AgentBackendEvent::UsageUpdated(AgentBackendUsage {
                        used_tokens: usage.used_tokens,
                        context_window_tokens: usage.context_window_tokens,
                        cost_in_cents: usage.cost.and_then(|cost| {
                            let cents = cost.amount * 100.0;
                            (cost.currency.eq_ignore_ascii_case("usd")
                                && cents.is_finite()
                                && cents >= 0.0
                                && cents <= f64::from(f32::MAX))
                            .then_some(cents as f32)
                        }),
                    }),
                ));
            }
            AcpTurnEvent::Finished(reason) => {
                let reason = normalize_finish_reason(reason);
                self.emit_terminal(AgentBackendEvent::Finished(reason), ctx);
            }
            AcpTurnEvent::Failed(failure) => {
                self.emit_terminal(
                    AgentBackendEvent::Failed {
                        message: failure.message,
                    },
                    ctx,
                );
            }
        }
    }

    fn handle_tool_call_update(&mut self, update: AcpToolCallUpdate, ctx: &mut ModelContext<Self>) {
        self.break_content_sequence();
        let tool_call_id = update.tool_call_id.clone();
        let snapshot = self.tool_calls.entry(tool_call_id.clone()).or_default();
        apply_tool_call_update(snapshot, update);
        ctx.emit(LocalAcpResponseStreamEvent::Backend(
            AgentBackendEvent::ToolCallUpdated(AgentBackendContentSnapshot {
                message_id: format!("local-acp:tool:{tool_call_id}"),
                markdown: format_tool_call(snapshot),
            }),
        ));
    }

    fn break_content_sequence(&mut self) {
        self.active_content = None;
    }

    fn append_content(
        &mut self,
        channel: ContentChannel,
        source_message_id: Option<String>,
        delta: String,
    ) -> AgentBackendContentSnapshot {
        let message_id = match &self.active_content {
            Some((active_channel, active_source_id, message_id))
                if *active_channel == channel && active_source_id == &source_message_id =>
            {
                message_id.clone()
            }
            _ => {
                let channel_name = match channel {
                    ContentChannel::Text => "text",
                    ContentChannel::Reasoning => "reasoning",
                };
                let message_id = format!("local-acp:{channel_name}:{}", self.next_content_ordinal);
                self.next_content_ordinal += 1;
                self.active_content = Some((channel, source_message_id, message_id.clone()));
                message_id
            }
        };
        let markdown = self
            .content_by_message_id
            .entry(message_id.clone())
            .or_default();
        markdown.push_str(&delta);
        AgentBackendContentSnapshot {
            message_id,
            markdown: markdown.clone(),
        }
    }

    fn emit_cancellation(&mut self, ctx: &mut ModelContext<Self>) {
        if self.terminal_event_emitted {
            return;
        }
        let Some((reason, conversation_id)) = self.cancellation.take() else {
            return;
        };
        self.terminal_event_emitted = true;
        send_telemetry_from_ctx!(LocalAcpTelemetryEvent::cancelled(), ctx);
        ctx.emit(LocalAcpResponseStreamEvent::Cancelled {
            reason,
            conversation_id,
        });
    }

    fn emit_terminal(&mut self, event: AgentBackendEvent, ctx: &mut ModelContext<Self>) {
        if self.terminal_event_emitted {
            return;
        }
        self.terminal_event_emitted = true;
        if let Some(telemetry) = LocalAcpTelemetryEvent::completed(&event) {
            send_telemetry_from_ctx!(telemetry, ctx);
        }
        ctx.emit(LocalAcpResponseStreamEvent::Backend(event));
    }
}

impl Entity for LocalAcpResponseStream {
    type Event = LocalAcpResponseStreamEvent;
}

async fn run_turn(request: RunTurnRequest) -> anyhow::Result<()> {
    let RunTurnRequest {
        conversation_id,
        prompt,
        launch_config,
        sessions,
        cancelled,
        termination_started,
        events_tx,
    } = request;
    if cancelled.load(Ordering::Acquire) {
        if termination_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let _ = events_tx
                .send(LocalAcpProducerEvent::CancellationCompleted)
                .await;
        }
        return Ok(());
    }

    let (managed_session, launch) = sessions
        .get_or_start(conversation_id, launch_config.into_inner())
        .context("Failed to spawn the local ACP session")?;
    let generation = managed_session.generation;
    let session = managed_session.handle.clone();
    let started_session = launch.is_some();

    if cancelled.load(Ordering::Acquire) {
        sessions.remove_if_current(conversation_id, generation);
        if termination_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let result = managed_session.terminate().await;
            if let Some(launch) = launch {
                let _ = launch.wait().await;
            }
            let completion = if result.is_ok() {
                LocalAcpProducerEvent::CancellationCompleted
            } else {
                LocalAcpProducerEvent::CancellationFailed
            };
            let _ = events_tx.send(completion).await;
        }
        return Ok(());
    }

    if let Some(launch) = launch {
        match launch.wait().await {
            Ok(_) => {}
            Err(error)
                if cancelled.load(Ordering::Acquire) && error.kind == AcpErrorKind::Closed =>
            {
                sessions.remove_if_current(conversation_id, generation);
                return Ok(());
            }
            Err(error) => {
                sessions.remove_if_current(conversation_id, generation);
                return match error.kind {
                    AcpErrorKind::LoadSession => {
                        Err(error).context("Failed to resume the saved Codex session")
                    }
                    AcpErrorKind::LoadSessionUnsupported => Err(anyhow!(
                        "The configured local Agent cannot resume saved Codex sessions; start a new conversation"
                    )),
                    AcpErrorKind::InvalidConfiguration
                    | AcpErrorKind::Launch
                    | AcpErrorKind::Initialize
                    | AcpErrorKind::Authentication
                    | AcpErrorKind::NewSession
                    | AcpErrorKind::Prompt
                    | AcpErrorKind::Protocol
                    | AcpErrorKind::Timeout
                    | AcpErrorKind::Connection
                    | AcpErrorKind::Process
                    | AcpErrorKind::Busy
                    | AcpErrorKind::Closed => {
                        Err(error).context("Failed to start the local ACP session")
                    }
                };
            }
        }
    }

    if cancelled.load(Ordering::Acquire) {
        sessions.remove_if_current(conversation_id, generation);
        if termination_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let completion = if managed_session.terminate().await.is_ok() {
                LocalAcpProducerEvent::CancellationCompleted
            } else {
                LocalAcpProducerEvent::CancellationFailed
            };
            let _ = events_tx.send(completion).await;
        }
        return Ok(());
    }

    send_session_state(&session, &events_tx).await?;

    if started_session {
        let session_id = session
            .session_id()
            .ok_or_else(|| anyhow!("The local ACP session did not provide an ID"))?;
        if events_tx
            .send(LocalAcpProducerEvent::SessionEstablished(session_id))
            .await
            .is_err()
        {
            sessions.remove_if_current(conversation_id, generation);
            let _ = managed_session.terminate().await;
            return Ok(());
        }
    }

    let events = match session.prompt(prompt).await {
        Ok(events) => events,
        Err(error) => {
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            sessions.remove_if_current(conversation_id, generation);
            let _ = managed_session.terminate().await;
            return Err(error.into());
        }
    };
    loop {
        let event = events
            .recv()
            .await
            .map_err(|_| anyhow!("The local ACP event stream ended unexpectedly"))?;
        let is_terminal = matches!(&event, AcpTurnEvent::Finished(_) | AcpTurnEvent::Failed(_));
        let closes_session = matches!(
            &event,
            AcpTurnEvent::Finished(AcpFinishReason::Cancelled) | AcpTurnEvent::Failed(_)
        );
        if closes_session {
            sessions.remove_if_current(conversation_id, generation);
            let _ = managed_session.terminate().await;
        }
        send_session_state(&session, &events_tx).await?;
        if events_tx
            .send(LocalAcpProducerEvent::Turn(Box::new(event)))
            .await
            .is_err()
        {
            sessions.remove_if_current(conversation_id, generation);
            let _ = managed_session.terminate().await;
            return Ok(());
        }
        if is_terminal {
            return Ok(());
        }
    }
}

async fn send_session_state(
    session: &AcpSessionHandle,
    events_tx: &async_channel::Sender<LocalAcpProducerEvent>,
) -> anyhow::Result<()> {
    events_tx
        .send(LocalAcpProducerEvent::SessionState {
            available_commands: session.available_commands(),
            config_options: session.config_options(),
        })
        .await
        .map_err(|_| anyhow!("The local ACP event stream ended unexpectedly"))
}

pub(crate) fn approved_local_acp_launch_config(
    working_directory: PathBuf,
    agent_id: &AcpAgentId,
    session_start: AcpSessionStart,
    ctx: &AppContext,
) -> anyhow::Result<ApprovedAcpLaunchConfig> {
    let settings = AISettings::as_ref(ctx);
    let launch_settings = settings.codex_acp_launch_config.value();
    let mut config = approved_launch_config(
        working_directory,
        agent_id,
        session_start,
        launch_settings,
        settings
            .confirmed_codex_acp_launch_config_hash
            .value()
            .as_deref(),
    )?;
    config.0.mcp_servers =
        resolve_allowed_mcp_servers(&launch_settings.allowed_mcp_server_ids, ctx)?;
    Ok(config)
}

fn resolve_allowed_mcp_servers(
    allowed_server_ids: &[String],
    ctx: &AppContext,
) -> anyhow::Result<Vec<AcpMcpServer>> {
    if allowed_server_ids.is_empty() {
        return Ok(Vec::new());
    }
    if !ctx.has_singleton_model::<TemplatableMCPServerManager>() {
        return Err(anyhow!("The local MCP server manager is unavailable"));
    }

    let manager = TemplatableMCPServerManager::as_ref(ctx);
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(allowed_server_ids.len());
    for server_id in allowed_server_ids {
        let installation_id = Uuid::parse_str(server_id)
            .map_err(|_| anyhow!("A configured ACP MCP server ID is invalid"))?;
        if !seen.insert(installation_id) {
            return Err(anyhow!(
                "The ACP MCP server allowlist contains a duplicate ID"
            ));
        }
        let installation = manager
            .get_installed_server(&installation_id)
            .ok_or_else(|| anyhow!("A configured ACP MCP server is not installed"))?;
        let resolved = resolve_json(installation);
        if !get_arguments(&resolved).is_empty() {
            return Err(anyhow!(
                "A configured ACP MCP server has unresolved secret variables"
            ));
        }
        let mut servers = MCPServer::from_user_json(&resolved)
            .map_err(|_| anyhow!("A configured ACP MCP server definition is invalid"))?;
        if servers.len() != 1 {
            return Err(anyhow!(
                "A configured ACP MCP installation must define exactly one server"
            ));
        }
        let server = servers.pop().expect("exactly one MCP server was checked");
        let MCPServer {
            name,
            transport_type,
            ..
        } = server;
        match transport_type {
            TransportType::CLIServer(server) => {
                if server.cwd_parameter.is_some() {
                    return Err(anyhow!(
                        "ACP cannot forward an MCP server with a custom working directory"
                    ));
                }
                let command = match executable_readiness(&server.command) {
                    AcpExecutableReadiness::Ready { resolved_path } => resolved_path,
                    AcpExecutableReadiness::NotFound => {
                        return Err(anyhow!(
                            "A configured ACP MCP server executable is unavailable"
                        ));
                    }
                };
                result.push(AcpMcpServer::Stdio {
                    name,
                    command,
                    args: server.args,
                    env: server
                        .static_env_vars
                        .into_iter()
                        .map(|variable| {
                            AcpMcpEnvironmentVariable::new(variable.name, variable.value)
                        })
                        .collect(),
                });
            }
            TransportType::ServerSentEvents(_) => {
                return Err(anyhow!(
                    "Remote MCP forwarding is unavailable until Warp can distinguish HTTP from SSE transports"
                ));
            }
        }
    }
    Ok(result)
}

fn approved_launch_config(
    working_directory: PathBuf,
    agent_id: &AcpAgentId,
    session_start: AcpSessionStart,
    launch_settings: &AcpAgentLaunchSettings,
    confirmed_fingerprint: Option<&str>,
) -> anyhow::Result<ApprovedAcpLaunchConfig> {
    let configured_agent =
        AcpAgentConfig::configured_with_launch_settings(agent_id, launch_settings)
            .ok_or_else(|| anyhow!("The configured local ACP agent is unavailable"))?;
    if configured_agent.executable.as_os_str().is_empty() {
        return Err(anyhow!(
            "The configured local ACP executable must not be empty"
        ));
    }

    let fingerprint = configured_agent.launch_fingerprint();
    if confirmed_fingerprint != Some(fingerprint.as_str()) {
        return Err(anyhow!(
            "Confirm the configured Codex ACP executable and arguments before launching it"
        ));
    }

    let mut config = AcpLaunchConfig::new(configured_agent.executable, working_directory)
        .args(configured_agent.args);
    config.session_start = session_start;
    Ok(ApprovedAcpLaunchConfig(config))
}

fn normalize_finish_reason(reason: AcpFinishReason) -> AgentBackendFinishReason {
    match reason {
        AcpFinishReason::EndTurn => AgentBackendFinishReason::EndTurn,
        AcpFinishReason::MaxTokens => AgentBackendFinishReason::MaxTokens,
        AcpFinishReason::MaxTurnRequests => AgentBackendFinishReason::MaxTurnRequests,
        AcpFinishReason::Refusal => AgentBackendFinishReason::Refusal,
        AcpFinishReason::Cancelled => AgentBackendFinishReason::Cancelled,
        AcpFinishReason::Unknown => AgentBackendFinishReason::Unknown,
    }
}

fn format_plan(plan: &AcpPlan) -> String {
    let mut markdown = String::from("### Plan\n");
    if plan.entries.is_empty() {
        markdown.push_str("No plan steps were provided.");
        return markdown;
    }

    for entry in &plan.entries {
        let checkbox = match entry.status {
            AcpPlanStatus::Completed => "[x]",
            AcpPlanStatus::Pending | AcpPlanStatus::InProgress | AcpPlanStatus::Unknown => "[ ]",
        };
        let status = match entry.status {
            AcpPlanStatus::Pending => "pending",
            AcpPlanStatus::InProgress => "in progress",
            AcpPlanStatus::Completed => "completed",
            AcpPlanStatus::Unknown => "unknown status",
        };
        let priority = match entry.priority {
            AcpPlanPriority::High => "high",
            AcpPlanPriority::Medium => "medium",
            AcpPlanPriority::Low => "low",
            AcpPlanPriority::Unknown => "unknown",
        };
        markdown.push_str(&format!(
            "- {checkbox} {} ({status}, {priority} priority)\n",
            entry.content
        ));
    }
    markdown.pop();
    markdown
}

fn apply_tool_call_update(snapshot: &mut ToolCallSnapshot, update: AcpToolCallUpdate) {
    if let Some(title) = update.title {
        snapshot.title = Some(title);
    }
    if let Some(kind) = update.kind {
        snapshot.kind = Some(kind);
    }
    if let Some(status) = update.status {
        snapshot.status = Some(status);
    }
    if let Some(content) = update.content {
        snapshot.content = content;
    }
    if let Some(locations) = update.locations {
        snapshot.locations = locations;
    }
    if let Some(raw_input) = update.raw_input {
        snapshot.raw_input = Some(raw_input);
    }
    if let Some(raw_output) = update.raw_output {
        snapshot.raw_output = Some(raw_output);
    }
    if let Some(meta) = update.meta {
        snapshot.meta = Some(meta);
    }
}

fn format_tool_call(snapshot: &ToolCallSnapshot) -> String {
    let title = snapshot.title.as_deref().unwrap_or("Tool call");
    let kind = match snapshot.kind {
        Some(AcpToolKind::Read) => "read",
        Some(AcpToolKind::Edit) => "edit",
        Some(AcpToolKind::Delete) => "delete",
        Some(AcpToolKind::Move) => "move",
        Some(AcpToolKind::Search) => "search",
        Some(AcpToolKind::Execute) => "execute",
        Some(AcpToolKind::Think) => "think",
        Some(AcpToolKind::Fetch) => "fetch",
        Some(AcpToolKind::SwitchMode) => "switch mode",
        Some(AcpToolKind::Other) => "other",
        Some(AcpToolKind::Unknown) | None => "unknown",
    };
    let status = match snapshot.status {
        Some(AcpToolStatus::Pending) => "pending",
        Some(AcpToolStatus::InProgress) => "in progress",
        Some(AcpToolStatus::Completed) => "completed",
        Some(AcpToolStatus::Failed) => "failed",
        Some(AcpToolStatus::Unknown) | None => "unknown",
    };

    let mut markdown = format!("### {title}\n\n**Tool:** {kind}  \n**Status:** {status}");
    append_structured_tool_detail(&mut markdown, snapshot);
    if !snapshot.locations.is_empty() {
        markdown.push_str("\n\n**Locations:**");
        for location in &snapshot.locations {
            match location.line {
                Some(line) => markdown.push_str(&format!("\n- `{}`:{line}", location.path)),
                None => markdown.push_str(&format!("\n- `{}`", location.path)),
            }
        }
    }
    for content in &snapshot.content {
        match content {
            AcpToolContent::Text(text) => {
                markdown.push_str("\n\n");
                markdown.push_str(text);
            }
            AcpToolContent::Diff {
                path,
                old_text,
                new_text,
            } => {
                markdown.push_str(&format!("\n\n**Diff for `{path}`:**\n```diff\n"));
                if let Some(old_text) = old_text {
                    for line in old_text.lines() {
                        markdown.push_str(&format!("-{line}\n"));
                    }
                }
                for line in new_text.lines() {
                    markdown.push_str(&format!("+{line}\n"));
                }
                markdown.push_str("```");
            }
            AcpToolContent::Terminal { terminal_id } => {
                markdown.push_str(&format!("\n\nTerminal output: `{terminal_id}`"));
            }
        }
    }
    markdown
}

fn append_structured_tool_detail(markdown: &mut String, snapshot: &ToolCallSnapshot) {
    if let Some(raw_input) = &snapshot.raw_input
        && raw_input
            .as_value()
            .get("type")
            .and_then(serde_json::Value::as_str)
            == Some("webSearch")
        && let Some(query) = raw_input
            .as_value()
            .get("query")
            .and_then(serde_json::Value::as_str)
    {
        markdown.push_str("\n\n**Search query:** `");
        markdown.push_str(&query.replace('`', "\\`"));
        markdown.push('`');
    }

    let subagent_activity = snapshot
        .meta
        .as_ref()
        .and_then(|meta| meta.as_value().pointer("/codex/subagent/activity"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            snapshot
                .raw_input
                .as_ref()
                .and_then(|input| input.as_value().get("activityKind"))
                .and_then(serde_json::Value::as_str)
        });
    if let Some(activity) = subagent_activity.and_then(normalize_subagent_activity) {
        markdown.push_str("\n\n**Codex subagent:** ");
        markdown.push_str(activity);
    }
}

fn normalize_subagent_activity(activity: &str) -> Option<&'static str> {
    match activity {
        "started" => Some("started"),
        "completed" => Some("completed"),
        "failed" => Some("failed"),
        "stopped" => Some("stopped"),
        _ => None,
    }
}

#[cfg(test)]
#[path = "local_acp_tests.rs"]
mod tests;
