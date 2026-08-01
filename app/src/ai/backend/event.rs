/// A complete text-like output snapshot for one backend message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AgentBackendContentSnapshot {
    pub message_id: String,
    pub markdown: String,
}

/// Usage reported by a backend without applying Warp credit semantics.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AgentBackendUsage {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub cost_in_cents: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentBackendFinishReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Unknown,
}

/// Backend-neutral events consumed by [`crate::ai::blocklist::BlocklistAIController`].
///
/// Text-like events contain complete snapshots rather than transport deltas so the
/// controller can upsert normal history messages without retaining protocol state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AgentBackendEvent {
    TextUpdated(AgentBackendContentSnapshot),
    ReasoningUpdated(AgentBackendContentSnapshot),
    PlanUpdated(AgentBackendContentSnapshot),
    ToolCallUpdated(AgentBackendContentSnapshot),
    #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
    PermissionRequested(Box<acp_client::AcpPermissionRequest>),
    #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
    ConfigOptionsUpdated(Vec<acp_client::AcpSessionConfigOption>),
    UsageUpdated(AgentBackendUsage),
    Finished(AgentBackendFinishReason),
    Failed {
        message: String,
    },
}
