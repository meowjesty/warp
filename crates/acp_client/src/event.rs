use crate::protocol::AcpRedactedValue;

/// A normalized event emitted while an ACP prompt turn is active.
#[derive(Debug, Clone, PartialEq)]
pub enum AcpTurnEvent {
    TextDelta(AcpContentDelta),
    ReasoningDelta(AcpContentDelta),
    PlanUpdated(AcpPlan),
    ToolCallUpdated(AcpToolCallUpdate),
    PermissionRequested(AcpPermissionRequest),
    ConfigOptionsUpdated(Vec<AcpSessionConfigOption>),
    UsageUpdated(AcpUsage),
    Finished(AcpFinishReason),
    Failed(AcpTurnFailure),
}

/// Process-local correlation token for an ACP permission request.
///
/// This value has no protocol meaning and must not be persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AcpPermissionRequestId(pub(crate) u64);

/// A normalized permission request emitted while an ACP turn is active.
#[derive(Debug, Clone, PartialEq)]
pub struct AcpPermissionRequest {
    pub request_id: AcpPermissionRequestId,
    pub tool_call: AcpToolCallUpdate,
    pub options: Vec<AcpPermissionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpPermissionOption {
    /// Opaque adapter-provided ID returned when this option is selected.
    pub option_id: String,
    pub name: String,
    pub kind: AcpPermissionOptionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpPermissionDecision {
    Selected { option_id: String },
    Cancelled,
}

/// A normalized session configuration option advertised by an ACP agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSessionConfigOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<AcpSessionConfigOptionCategory>,
    pub kind: AcpSessionConfigOptionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpSessionConfigOptionCategory {
    Mode,
    Model,
    ModelConfig,
    ThoughtLevel,
    Other(String),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpSessionConfigOptionKind {
    Select {
        current_value: String,
        options: Vec<AcpSessionConfigSelectOption>,
    },
    Boolean {
        current_value: bool,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSessionConfigSelectOption {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

/// An exact value to apply to an advertised session configuration option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpSessionConfigValue {
    Select(String),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpContentDelta {
    pub text: String,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpPlan {
    pub entries: Vec<AcpPlanEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpPlanEntry {
    pub content: String,
    pub priority: AcpPlanPriority,
    pub status: AcpPlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpPlanPriority {
    High,
    Medium,
    Low,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpPlanStatus {
    Pending,
    InProgress,
    Completed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpToolCallUpdate {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<AcpToolKind>,
    pub status: Option<AcpToolStatus>,
    /// `Some` replaces the complete content collection; `None` means unchanged.
    pub content: Option<Vec<AcpToolContent>>,
    /// `Some` replaces the complete location collection; `None` means unchanged.
    pub locations: Option<Vec<AcpToolLocation>>,
    /// `Some` replaces the raw input; `None` means unchanged.
    pub raw_input: Option<AcpRedactedValue>,
    /// `Some` replaces the raw output; `None` means unchanged.
    pub raw_output: Option<AcpRedactedValue>,
    /// Metadata attached to this tool call or update.
    pub meta: Option<AcpRedactedValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpToolKind {
    Read,
    Edit,
    Delete,
    Move,
    Search,
    Execute,
    Think,
    Fetch,
    SwitchMode,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AcpToolContent {
    Text(String),
    Diff {
        path: String,
        old_text: Option<String>,
        new_text: String,
    },
    Terminal {
        terminal_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpToolLocation {
    pub path: String,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpUsage {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub cost: Option<AcpCost>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcpCost {
    pub amount: f64,
    pub currency: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpFinishReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpTurnFailure {
    pub message: String,
}
