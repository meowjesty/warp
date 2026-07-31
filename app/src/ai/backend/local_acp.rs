use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use acp_client::{
    AcpConversationSession, AcpErrorKind, AcpFinishReason, AcpLaunchConfig, AcpPlan,
    AcpPlanPriority, AcpPlanStatus, AcpSessionHandle, AcpSessionStart, AcpToolCallUpdate,
    AcpToolContent, AcpToolKind, AcpToolLocation, AcpToolStatus, AcpTurnEvent,
};
use anyhow::{Context as _, anyhow};
use futures::future::{BoxFuture, FutureExt, Shared};
use parking_lot::Mutex;
use tokio::sync::Mutex as AsyncMutex;
use warpui::{Entity, ModelContext, SingletonEntity};

use super::{
    AcpAgentConfig, AcpAgentId, AgentBackendContentSnapshot, AgentBackendEvent,
    AgentBackendFinishReason, AgentBackendUsage,
};
use crate::ai::agent::CancellationReason;
use crate::ai::agent::conversation::AIConversationId;
use crate::ai::blocklist::history_model::BlocklistAIHistoryEvent;
use crate::ai::blocklist::{BlocklistAIHistoryModel, ResponseStreamId};

const LOCAL_ACP_DEV_OPT_IN: &str = "WARP_ENABLE_LOCAL_ACP";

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

pub(crate) struct AcpSessionManager {
    sessions: AcpSessionRegistry,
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
}

impl Entity for AcpSessionManager {
    type Event = ();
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
    Turn(AcpTurnEvent),
    SessionEstablished(String),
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
}

pub(crate) struct LocalAcpRequest {
    pub id: ResponseStreamId,
    pub conversation_id: AIConversationId,
    pub prompt: String,
    pub working_directory: PathBuf,
    pub agent_id: AcpAgentId,
    pub session_start: AcpSessionStart,
}

struct RunTurnRequest {
    conversation_id: AIConversationId,
    prompt: String,
    working_directory: PathBuf,
    agent_id: AcpAgentId,
    session_start: AcpSessionStart,
    sessions: AcpSessionRegistry,
    cancelled: Arc<AtomicBool>,
    termination_started: Arc<AtomicBool>,
    events_tx: async_channel::Sender<LocalAcpProducerEvent>,
}

pub(crate) struct LocalAcpResponseStream {
    id: ResponseStreamId,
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
            working_directory,
            agent_id,
            session_start,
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
                    working_directory,
                    agent_id,
                    session_start,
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
                            .send(LocalAcpProducerEvent::Turn(AcpTurnEvent::Failed(
                                acp_client::AcpTurnFailure {
                                    message: error.to_string(),
                                },
                            )))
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
            LocalAcpProducerEvent::Turn(event) => self.handle_acp_event(event, ctx),
            LocalAcpProducerEvent::SessionEstablished(session_id) => {
                if !self.cancelled.load(Ordering::Acquire) {
                    ctx.emit(LocalAcpResponseStreamEvent::SessionEstablished {
                        conversation_id,
                        session_id,
                    });
                }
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
            AcpTurnEvent::ToolCallUpdated(update) => {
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
        working_directory,
        agent_id,
        session_start,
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

    ensure_local_acp_execution_approved()?;
    let config = local_acp_launch_config(working_directory, &agent_id, session_start)?;
    let (managed_session, launch) = sessions
        .get_or_start(conversation_id, config)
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
        if events_tx
            .send(LocalAcpProducerEvent::Turn(event))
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

pub(crate) fn ensure_local_acp_execution_approved() -> anyhow::Result<()> {
    require_local_acp_dev_opt_in(environment_override(LOCAL_ACP_DEV_OPT_IN)?.as_deref())
}

fn require_local_acp_dev_opt_in(value: Option<&str>) -> anyhow::Result<()> {
    if value == Some("1") {
        return Ok(());
    }
    Err(anyhow!(
        "Local ACP execution is experimental; set {LOCAL_ACP_DEV_OPT_IN}=1 to approve launching the configured adapter"
    ))
}

fn local_acp_launch_config(
    working_directory: PathBuf,
    agent_id: &AcpAgentId,
    session_start: AcpSessionStart,
) -> anyhow::Result<AcpLaunchConfig> {
    AcpAgentConfig::configured(agent_id)
        .ok_or_else(|| anyhow!("The configured local ACP agent is unavailable"))?;
    let command = environment_override("WARP_ACP_COMMAND")?;
    let args_json = environment_override("WARP_ACP_ARGS_JSON")?;
    let mut config =
        launch_config_from_overrides(working_directory, command.as_deref(), args_json.as_deref())?;
    config.session_start = session_start;
    Ok(config)
}

fn environment_override(name: &str) -> anyhow::Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(anyhow!("{name} must contain valid Unicode")),
    }
}

fn launch_config_from_overrides(
    working_directory: PathBuf,
    command: Option<&str>,
    args_json: Option<&str>,
) -> anyhow::Result<AcpLaunchConfig> {
    let configured_agent = AcpAgentConfig::codex();
    let default_command = configured_agent
        .executable
        .to_str()
        .ok_or_else(|| anyhow!("The configured local ACP executable must be valid Unicode"))?;
    let command = command.unwrap_or(default_command).trim();
    if command.is_empty() {
        return Err(anyhow!("WARP_ACP_COMMAND must not be empty"));
    }

    let args = match args_json {
        Some(args_json) => serde_json::from_str::<Vec<String>>(args_json)
            .context("WARP_ACP_ARGS_JSON must be a JSON array of strings")?,
        None => configured_agent.args,
    };

    Ok(AcpLaunchConfig::new(command, working_directory).args(args))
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

#[cfg(test)]
#[path = "local_acp_tests.rs"]
mod tests;
