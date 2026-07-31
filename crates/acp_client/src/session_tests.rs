use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::{ActiveTurn, PendingPermission, SharedState, select_final_actor_error, send_terminal};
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
