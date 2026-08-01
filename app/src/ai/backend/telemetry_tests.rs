use warp_core::telemetry::TelemetryEvent;

use super::{LocalAcpTelemetryEvent, LocalAcpTurnOutcome};
use crate::ai::backend::{AgentBackendEvent, AgentBackendFinishReason};

#[test]
fn local_acp_telemetry_has_only_fixed_privacy_safe_fields() {
    let started = LocalAcpTelemetryEvent::TurnStarted { resumed: true };
    let completed = LocalAcpTelemetryEvent::TurnCompleted {
        outcome: LocalAcpTurnOutcome::Error,
    };

    assert_eq!(started.name(), "AgentMode.LocalAcp.TurnStarted");
    assert_eq!(
        started.payload(),
        Some(serde_json::json!({ "resumed": true }))
    );
    assert!(!started.contains_ugc());
    assert_eq!(completed.name(), "AgentMode.LocalAcp.TurnCompleted");
    assert_eq!(
        completed.payload(),
        Some(serde_json::json!({ "outcome": "error" }))
    );
    assert!(!completed.contains_ugc());

    let serialized = format!("{:?}{:?}", started.payload(), completed.payload());
    for forbidden in [
        "prompt-secret",
        "tool-argument-secret",
        "/home/alice/private",
        "session-secret",
        "provider-secret",
        "warp-user-id",
    ] {
        assert!(!serialized.contains(forbidden));
    }
}

#[test]
fn terminal_events_map_to_bounded_outcomes_without_failure_text() {
    let cases = [
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::EndTurn),
            LocalAcpTurnOutcome::EndTurn,
        ),
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::MaxTokens),
            LocalAcpTurnOutcome::MaxTokens,
        ),
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::MaxTurnRequests),
            LocalAcpTurnOutcome::MaxTurnRequests,
        ),
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::Refusal),
            LocalAcpTurnOutcome::Refusal,
        ),
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::Cancelled),
            LocalAcpTurnOutcome::Cancelled,
        ),
        (
            AgentBackendEvent::Finished(AgentBackendFinishReason::Unknown),
            LocalAcpTurnOutcome::Unknown,
        ),
        (
            AgentBackendEvent::Failed {
                message: "prompt-secret /home/alice/private session-secret".to_owned(),
            },
            LocalAcpTurnOutcome::Error,
        ),
    ];

    for (event, expected) in cases {
        let telemetry = LocalAcpTelemetryEvent::completed(&event)
            .expect("terminal backend event should produce telemetry");
        assert_eq!(
            telemetry.payload(),
            Some(serde_json::json!({ "outcome": expected }))
        );
    }
}
