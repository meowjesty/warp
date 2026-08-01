use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::v1::{
    AvailableCommand, AvailableCommandInput, UnstructuredCommandInput,
};

use super::{
    ActiveTurn, MAX_AVAILABLE_COMMANDS, PendingPermission, SharedState,
    normalize_available_commands, select_final_actor_error, send_terminal,
};
use crate::{
    AcpError, AcpErrorKind, AcpFinishReason, AcpPermissionDecision, AcpPermissionRequestId,
    AcpTurnEvent,
};

#[test]
fn process_cleanup_failure_overrides_recorded_protocol_failure() {
    let protocol_error = AcpError::new(AcpErrorKind::Protocol, "protocol failed");
    let process_error = AcpError::process();

    assert_eq!(
        select_final_actor_error(Some(protocol_error), Some(process_error.clone())),
        process_error
    );
}

#[test]
fn available_commands_are_bounded_and_invalid_entries_are_omitted() {
    let mut commands = (0..MAX_AVAILABLE_COMMANDS + 4)
        .map(|index| AvailableCommand::new(format!("command-{index}"), "description"))
        .collect::<Vec<_>>();
    commands[0] = AvailableCommand::new("invalid\nname", "description");
    commands[1] = AvailableCommand::new("invalid-hint", "description").input(
        AvailableCommandInput::Unstructured(UnstructuredCommandInput::new("hint\u{7}")),
    );
    commands[2] = AvailableCommand::new("x".repeat(129), "description");
    commands[3] = AvailableCommand::new("valid", "description").input(
        AvailableCommandInput::Unstructured(UnstructuredCommandInput::new("input")),
    );

    let normalized = normalize_available_commands(commands);

    assert_eq!(normalized.len(), MAX_AVAILABLE_COMMANDS - 3);
    assert_eq!(normalized[0].name, "valid");
    assert_eq!(normalized[0].input_hint.as_deref(), Some("input"));
    assert_eq!(
        normalized.last().map(|command| command.name.as_str()),
        Some("command-127")
    );
}

#[tokio::test]
async fn terminal_delivery_closes_event_channels_and_cancels_pending_permissions() {
    let (permissions, permissions_rx) = async_channel::bounded(1);
    let (updates, updates_rx) = async_channel::bounded(1);
    let (terminal, terminal_rx) = async_channel::bounded(1);
    let (overflow, _) = async_channel::bounded(1);
    let (response, decision) = async_channel::bounded(1);
    let request_id = AcpPermissionRequestId(7);
    let shared = Arc::new(Mutex::new(SharedState {
        active: Some(ActiveTurn {
            session_id: "session".to_owned(),
            permissions,
            updates,
            terminal,
            overflow,
        }),
        pending_permissions: HashMap::from([(
            request_id,
            PendingPermission {
                option_ids: HashSet::new(),
                response,
            },
        )]),
        ..Default::default()
    }));

    send_terminal(&shared, AcpTurnEvent::Finished(AcpFinishReason::EndTurn)).await;

    assert!(
        shared
            .lock()
            .expect("ACP session state mutex poisoned")
            .event_stream_closed
    );
    assert!(permissions_rx.recv().await.is_err());
    assert!(updates_rx.recv().await.is_err());
    assert_eq!(decision.recv().await, Ok(AcpPermissionDecision::Cancelled));
    assert_eq!(
        terminal_rx.recv().await,
        Ok(AcpTurnEvent::Finished(AcpFinishReason::EndTurn))
    );
}
