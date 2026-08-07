use serde::Serialize;
use serde_json::json;
use strum_macros::{EnumDiscriminants, EnumIter};
use warp_core::telemetry::{EnablementState, TelemetryEvent, TelemetryEventDesc};

use super::{AgentBackendEvent, AgentBackendFinishReason};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LocalAcpTurnOutcome {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
    Unknown,
    Error,
}

#[derive(Clone, Copy, Debug, EnumDiscriminants)]
#[strum_discriminants(derive(EnumIter))]
pub(crate) enum LocalAcpTelemetryEvent {
    TurnStarted { resumed: bool },
    TurnCompleted { outcome: LocalAcpTurnOutcome },
}

impl LocalAcpTelemetryEvent {
    pub(crate) fn cancelled() -> Self {
        Self::TurnCompleted {
            outcome: LocalAcpTurnOutcome::Cancelled,
        }
    }

    pub(crate) fn completed(event: &AgentBackendEvent) -> Option<Self> {
        let outcome = match event {
            AgentBackendEvent::Finished(reason) => match reason {
                AgentBackendFinishReason::EndTurn => LocalAcpTurnOutcome::EndTurn,
                AgentBackendFinishReason::MaxTokens => LocalAcpTurnOutcome::MaxTokens,
                AgentBackendFinishReason::MaxTurnRequests => LocalAcpTurnOutcome::MaxTurnRequests,
                AgentBackendFinishReason::Refusal => LocalAcpTurnOutcome::Refusal,
                AgentBackendFinishReason::Cancelled => LocalAcpTurnOutcome::Cancelled,
                AgentBackendFinishReason::Unknown => LocalAcpTurnOutcome::Unknown,
            },
            AgentBackendEvent::Failed { .. } => LocalAcpTurnOutcome::Error,
            AgentBackendEvent::TextUpdated(_)
            | AgentBackendEvent::ReasoningUpdated(_)
            | AgentBackendEvent::PlanUpdated(_)
            | AgentBackendEvent::ToolCallUpdated(_)
            | AgentBackendEvent::PermissionRequested(_)
            | AgentBackendEvent::ConfigOptionsUpdated(_)
            | AgentBackendEvent::UsageUpdated(_) => return None,
        };
        Some(Self::TurnCompleted { outcome })
    }
}

impl TelemetryEvent for LocalAcpTelemetryEvent {
    fn name(&self) -> &'static str {
        LocalAcpTelemetryEventDiscriminants::from(self).name()
    }

    fn payload(&self) -> Option<serde_json::Value> {
        match self {
            Self::TurnStarted { resumed } => Some(json!({ "resumed": resumed })),
            Self::TurnCompleted { outcome } => Some(json!({ "outcome": outcome })),
        }
    }

    fn description(&self) -> &'static str {
        LocalAcpTelemetryEventDiscriminants::from(self).description()
    }

    fn enablement_state(&self) -> EnablementState {
        LocalAcpTelemetryEventDiscriminants::from(self).enablement_state()
    }

    fn contains_ugc(&self) -> bool {
        false
    }

    fn event_descs() -> impl Iterator<Item = Box<dyn TelemetryEventDesc>> {
        warp_core::telemetry::enum_events::<Self>()
    }
}

impl TelemetryEventDesc for LocalAcpTelemetryEventDiscriminants {
    fn name(&self) -> &'static str {
        match self {
            Self::TurnStarted => "AgentMode.LocalAcp.TurnStarted",
            Self::TurnCompleted => "AgentMode.LocalAcp.TurnCompleted",
        }
    }

    fn description(&self) -> &'static str {
        match self {
            Self::TurnStarted => "A local ACP turn started",
            Self::TurnCompleted => "A local ACP turn completed",
        }
    }

    fn enablement_state(&self) -> EnablementState {
        EnablementState::Always
    }
}

warp_core::register_telemetry_event!(LocalAcpTelemetryEvent);

#[cfg(test)]
#[path = "telemetry_tests.rs"]
mod tests;
