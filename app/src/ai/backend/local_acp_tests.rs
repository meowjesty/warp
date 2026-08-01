use super::*;

#[tokio::test]
async fn cancellation_before_turn_start_emits_completion_without_launching() {
    let (events_tx, events_rx) = async_channel::bounded(1);
    let cancelled = Arc::new(AtomicBool::new(true));
    let termination_started = Arc::new(AtomicBool::new(false));

    run_turn(RunTurnRequest {
        conversation_id: AIConversationId::new(),
        prompt: AcpPrompt::text("ignored"),
        launch_config: ApprovedAcpLaunchConfig(AcpLaunchConfig::new("ignored", "/tmp")),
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
fn launch_config_requires_the_exact_confirmed_fingerprint() {
    let cwd = PathBuf::from("/tmp");
    let launch_settings = AcpAgentLaunchSettings {
        executable: PathBuf::from("custom-acp"),
        args: vec!["--mode".to_string(), "test".to_string()],
        allowed_mcp_server_ids: Vec::new(),
    };
    let agent = AcpAgentConfig::codex_with_launch_settings(&launch_settings);

    let unconfirmed = approved_launch_config(
        cwd.clone(),
        &agent.id,
        AcpSessionStart::New,
        &launch_settings,
        None,
    );
    assert!(unconfirmed.is_err());

    let ApprovedAcpLaunchConfig(config) = approved_launch_config(
        cwd.clone(),
        &agent.id,
        AcpSessionStart::New,
        &launch_settings,
        Some(&agent.launch_fingerprint()),
    )
    .unwrap();
    assert_eq!(config.executable, PathBuf::from("custom-acp"));
    assert_eq!(config.args, vec!["--mode".to_string(), "test".to_string()]);
    assert_eq!(config.cwd, cwd);
    assert!(config.query_authentication_status);
}

#[test]
fn launch_config_rejects_changed_or_empty_executables() {
    let agent_id = AcpAgentId::new("codex");
    let changed = AcpAgentLaunchSettings {
        executable: PathBuf::from("changed-acp"),
        args: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
    };
    assert!(
        approved_launch_config(
            PathBuf::from("/tmp"),
            &agent_id,
            AcpSessionStart::New,
            &changed,
            Some(&AcpAgentConfig::codex().launch_fingerprint()),
        )
        .is_err()
    );

    let empty = AcpAgentLaunchSettings {
        executable: PathBuf::new(),
        args: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
    };
    assert!(
        approved_launch_config(
            PathBuf::from("/tmp"),
            &agent_id,
            AcpSessionStart::New,
            &empty,
            None,
        )
        .unwrap_err()
        .to_string()
        .contains("must not be empty")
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
            raw_input: None,
            raw_output: None,
            meta: None,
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
            raw_input: None,
            raw_output: None,
            meta: None,
        },
    );

    assert_eq!(
        format_tool_call(&snapshot),
        "### Run checks\n\n**Tool:** execute  \n**Status:** completed\n\nAll checks passed"
    );
}

#[test]
fn structured_tool_details_render_without_codex_identifiers() {
    let mut snapshot = ToolCallSnapshot {
        title: Some("Web search".to_owned()),
        kind: Some(AcpToolKind::Search),
        status: Some(AcpToolStatus::Completed),
        raw_input: Some(AcpRedactedValue::new(serde_json::json!({
            "type": "webSearch",
            "query": "agent `client` protocol",
            "agentThreadId": "must-not-render"
        }))),
        meta: Some(AcpRedactedValue::new(serde_json::json!({
            "codex": {
                "subagent": {
                    "threadId": "thread-secret",
                    "path": "/private/agent",
                    "activity": "completed"
                }
            }
        }))),
        ..Default::default()
    };

    let markdown = format_tool_call(&snapshot);

    assert!(markdown.contains("**Search query:** `agent \\`client\\` protocol`"));
    assert!(markdown.contains("**Codex subagent:** completed"));
    assert!(!markdown.contains("must-not-render"));
    assert!(!markdown.contains("thread-secret"));
    assert!(!markdown.contains("/private/agent"));

    snapshot.raw_output = Some(AcpRedactedValue::new(serde_json::json!({
        "authorization": "must-not-render"
    })));
    assert!(!format_tool_call(&snapshot).contains("authorization"));
}
