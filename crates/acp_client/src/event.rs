/// A normalized event emitted while an ACP prompt turn is active.
#[derive(Debug, Clone, PartialEq)]
pub enum AcpTurnEvent {
    TextDelta(AcpContentDelta),
    ReasoningDelta(AcpContentDelta),
    PlanUpdated(AcpPlan),
    ToolCallUpdated(AcpToolCallUpdate),
    UsageUpdated(AcpUsage),
    Finished(AcpFinishReason),
    Failed(AcpTurnFailure),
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
