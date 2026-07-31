use super::*;

#[tokio::test]
async fn cancellation_before_turn_start_emits_completion_without_launching() {
    let (events_tx, events_rx) = async_channel::bounded(1);
    let cancelled = Arc::new(AtomicBool::new(true));
    let termination_started = Arc::new(AtomicBool::new(false));

    run_turn(RunTurnRequest {
        conversation_id: AIConversationId::new(),
        prompt: "ignored".to_string(),
        working_directory: PathBuf::from("/tmp"),
        agent_id: AcpAgentId::new("codex"),
        session_start: AcpSessionStart::New,
        sessions: AcpSessionRegistry::default(),
        cancelled,
        termination_started: termination_started.clone(),
        events_tx,
    })
    .await
    .expect("pre-start cancellation must not launch an adapter");

    assert!(termination_started.load(Ordering::Acquire));
    assert!(matches!(
        events_rx.recv().await,
        Ok(LocalAcpProducerEvent::CancellationCompleted)
    ));
}

#[test]
fn stale_session_generation_cannot_remove_a_replacement() {
    assert!(generation_is_current(Some(7), 7));
    assert!(!generation_is_current(Some(8), 7));
    assert!(!generation_is_current(None, 7));
}

#[test]
fn local_acp_execution_requires_explicit_development_opt_in() {
    assert!(require_local_acp_dev_opt_in(Some("1")).is_ok());
    assert!(require_local_acp_dev_opt_in(None).is_err());
    assert!(require_local_acp_dev_opt_in(Some("true")).is_err());
}

#[test]
fn launch_config_uses_installed_codex_acp_by_default() {
    let cwd = PathBuf::from("/tmp");
    let config = launch_config_from_overrides(cwd.clone(), None, None).unwrap();

    assert_eq!(config.executable, PathBuf::from("codex-acp"));
    assert!(config.args.is_empty());
    assert_eq!(config.cwd, cwd);
    assert!(config.query_authentication_status);
}

#[test]
fn launch_config_parses_command_and_json_argument_overrides() {
    let config = launch_config_from_overrides(
        PathBuf::from("/tmp"),
        Some("custom-acp"),
        Some(r#"["--mode","test"]"#),
    )
    .unwrap();

    assert_eq!(config.executable, PathBuf::from("custom-acp"));
    assert_eq!(config.args, vec!["--mode".to_string(), "test".to_string()]);
}

#[test]
fn launch_config_rejects_non_string_json_arguments() {
    let error = launch_config_from_overrides(PathBuf::from("/tmp"), None, Some(r#"["valid", 42]"#))
        .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("WARP_ACP_ARGS_JSON must be a JSON array of strings")
    );
}

#[test]
fn finish_reason_conversion_is_exhaustive() {
    let cases = [
        (AcpFinishReason::EndTurn, AgentBackendFinishReason::EndTurn),
        (
            AcpFinishReason::MaxTokens,
            AgentBackendFinishReason::MaxTokens,
        ),
        (
            AcpFinishReason::MaxTurnRequests,
            AgentBackendFinishReason::MaxTurnRequests,
        ),
        (AcpFinishReason::Refusal, AgentBackendFinishReason::Refusal),
        (
            AcpFinishReason::Cancelled,
            AgentBackendFinishReason::Cancelled,
        ),
        (AcpFinishReason::Unknown, AgentBackendFinishReason::Unknown),
    ];

    for (input, expected) in cases {
        assert_eq!(normalize_finish_reason(input), expected);
    }
}

#[test]
fn permission_option_mapping_is_exhaustive_and_unknown_fails_closed() {
    let cases = [
        (
            AcpPermissionOptionKind::AllowOnce,
            AcpBackendPermissionOptionKind::AllowOnce,
        ),
        (
            AcpPermissionOptionKind::AllowAlways,
            AcpBackendPermissionOptionKind::AllowAlways,
        ),
        (
            AcpPermissionOptionKind::RejectOnce,
            AcpBackendPermissionOptionKind::RejectOnce,
        ),
        (
            AcpPermissionOptionKind::RejectAlways,
            AcpBackendPermissionOptionKind::RejectAlways,
        ),
        (
            AcpPermissionOptionKind::Unknown,
            AcpBackendPermissionOptionKind::Unknown,
        ),
    ];

    for (input, expected) in cases {
        assert_eq!(normalize_permission_option_kind(input), expected);
    }
    let unknown = AcpBackendPermissionOption {
        id: AcpBackendPermissionOptionId(0),
        name: "Future option".to_owned(),
        kind: AcpBackendPermissionOptionKind::Unknown,
    };
    assert_eq!(permission_state_for_option(&unknown), None);
}

#[test]
fn permission_option_state_preserves_adapter_label() {
    let allowed = AcpBackendPermissionOption {
        id: AcpBackendPermissionOptionId(0),
        name: "Allow for this session".to_owned(),
        kind: AcpBackendPermissionOptionKind::AllowAlways,
    };
    let denied = AcpBackendPermissionOption {
        id: AcpBackendPermissionOptionId(1),
        name: "Reject once".to_owned(),
        kind: AcpBackendPermissionOptionKind::RejectOnce,
    };

    assert_eq!(
        permission_state_for_option(&allowed),
        Some(AcpBackendPermissionState::Allowed {
            option_name: "Allow for this session".to_owned(),
        })
    );
    assert_eq!(
        permission_state_for_option(&denied),
        Some(AcpBackendPermissionState::Denied {
            option_name: "Reject once".to_owned(),
        })
    );
}

#[test]
fn plan_markdown_is_deterministic() {
    let plan = AcpPlan {
        entries: vec![
            acp_client::AcpPlanEntry {
                content: "Inspect code".to_string(),
                priority: AcpPlanPriority::High,
                status: AcpPlanStatus::Completed,
            },
            acp_client::AcpPlanEntry {
                content: "Implement change".to_string(),
                priority: AcpPlanPriority::Medium,
                status: AcpPlanStatus::InProgress,
            },
        ],
    };

    assert_eq!(
        format_plan(&plan),
        "### Plan\n- [x] Inspect code (completed, high priority)\n- [ ] Implement change (in progress, medium priority)"
    );
}

#[test]
fn interleaved_tool_activity_starts_a_new_text_snapshot() {
    let mut stream = LocalAcpResponseStream {
        id: ResponseStreamId::new_for_test(),
        conversation_id: AIConversationId::new(),
        sessions: AcpSessionRegistry::default(),
        cancelled: Arc::new(AtomicBool::new(false)),
        termination_started: Arc::new(AtomicBool::new(false)),
        cancellation: None,
        cancellation_waiting_for_session: false,
        terminal_event_emitted: false,
        next_content_ordinal: 0,
        active_content: None,
        content_by_message_id: HashMap::new(),
        tool_calls: HashMap::new(),
    };

    let before = stream.append_content(ContentChannel::Text, None, "before".to_string());
    stream.break_content_sequence();
    let after = stream.append_content(ContentChannel::Text, None, "after".to_string());

    assert_ne!(before.message_id, after.message_id);
    assert_eq!(before.markdown, "before");
    assert_eq!(after.markdown, "after");
}

#[test]
fn partial_tool_updates_preserve_previous_snapshot_fields() {
    let mut snapshot = ToolCallSnapshot::default();
    apply_tool_call_update(
        &mut snapshot,
        AcpToolCallUpdate {
            tool_call_id: "tool-1".to_string(),
            title: Some("Run checks".to_string()),
            kind: Some(AcpToolKind::Execute),
            status: Some(AcpToolStatus::InProgress),
            content: None,
            locations: None,
        },
    );
    apply_tool_call_update(
        &mut snapshot,
        AcpToolCallUpdate {
            tool_call_id: "tool-1".to_string(),
            title: None,
            kind: None,
            status: Some(AcpToolStatus::Completed),
            content: Some(vec![AcpToolContent::Text("All checks passed".to_string())]),
            locations: None,
        },
    );

    assert_eq!(
        format_tool_call(&snapshot),
        "### Run checks\n\n**Tool:** execute  \n**Status:** completed\n\nAll checks passed"
    );
}
