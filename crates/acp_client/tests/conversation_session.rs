use std::path::{Path, PathBuf};
use std::time::Duration;

use acp_client::{
    AcpConversationSession, AcpErrorKind, AcpFinishReason, AcpLaunchConfig, AcpPermissionDecision,
    AcpPermissionOptionKind, AcpPlanPriority, AcpPlanStatus, AcpSessionConfigOptionCategory,
    AcpSessionConfigOptionKind, AcpSessionConfigValue, AcpSessionStart, AcpTimeouts, AcpToolKind,
    AcpToolStatus, AcpTurnEvent, AcpTurnEvents,
};
use command::blocking::Command;
use serde_json::Value;

fn fixture_config(extra_args: &[String]) -> AcpLaunchConfig {
    let cwd = std::env::current_dir().expect("test working directory should exist");
    let mut args = vec!["--behavior".to_owned(), "normal".to_owned()];
    args.extend_from_slice(extra_args);
    AcpLaunchConfig {
        executable: PathBuf::from(env!("CARGO_BIN_EXE_acp-echo-fixture")),
        args,
        cwd,
        additional_directories: Vec::new(),
        mcp_servers: Vec::new(),
        session_start: AcpSessionStart::New,
        query_authentication_status: true,
        timeouts: AcpTimeouts {
            initialize: Duration::from_secs(3),
            authentication: Duration::from_secs(3),
            new_session: Duration::from_secs(3),
            prompt: Duration::from_secs(3),
            cancellation_grace: Duration::from_millis(250),
            shutdown_grace: Duration::from_millis(250),
        },
    }
}

async fn collect_turn(receiver: AcpTurnEvents) -> Vec<AcpTurnEvent> {
    let mut events = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(3), receiver.recv())
            .await
            .expect("turn event should arrive before timeout")
            .expect("turn event channel should remain open through its terminal event");
        let terminal = matches!(event, AcpTurnEvent::Finished(_) | AcpTurnEvent::Failed(_));
        events.push(event);
        if terminal {
            return events;
        }
    }
}

#[tokio::test]
async fn repeated_prompts_reuse_the_same_child_and_session() {
    let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor");
    let pid_before = read_pid(&pid_file);

    let first = collect_turn(
        session
            .prompt("first turn")
            .await
            .expect("send first prompt"),
    )
    .await;
    let second = collect_turn(
        session
            .prompt("second turn")
            .await
            .expect("send second prompt"),
    )
    .await;

    assert_eq!(
        first.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::EndTurn))
    );
    assert_eq!(
        second.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::EndTurn))
    );
    assert_eq!(read_pid(&pid_file), pid_before);

    session.shutdown().await.expect("shut down fixture actor");
    assert_process_reaped(pid_before).await;
}

#[tokio::test]
async fn new_session_exposes_opaque_session_id() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");

    assert_eq!(session.session_id().as_deref(), Some("fixture-session"));
    let options = session.config_options();
    assert_eq!(options.len(), 2, "unknown option kinds must be skipped");
    assert_eq!(options[0].id, "fixture-model");
    assert_eq!(options[0].name, "Fixture model");
    assert_eq!(
        options[0].description.as_deref(),
        Some("Model used by the deterministic fixture")
    );
    assert_eq!(
        options[0].category,
        Some(AcpSessionConfigOptionCategory::Model)
    );
    assert!(matches!(
        &options[0].kind,
        AcpSessionConfigOptionKind::Select {
            current_value,
            options,
        } if current_value == "fixture-fast"
            && options.len() == 2
            && options[0].value == "fixture-fast"
            && options[0].name == "Fixture Fast"
            && options[0].description.as_deref() == Some("Fast fixture model")
    ));
    assert_eq!(
        options[1].category,
        Some(AcpSessionConfigOptionCategory::Other("_fixture".to_owned()))
    );
    assert!(matches!(
        options[1].kind,
        AcpSessionConfigOptionKind::Boolean {
            current_value: false
        }
    ));

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn loads_existing_session_without_creating_a_new_one() {
    let mut config = fixture_config(&[]);
    config.args[1] = "hang-on-new-session".to_owned();
    config.session_start = AcpSessionStart::Load("fixture-session".to_owned());

    let session = AcpConversationSession::launch(config)
        .await
        .expect("load fixture session");

    assert_eq!(session.session_id().as_deref(), Some("fixture-session"));
    assert_eq!(session.config_options().len(), 2);
    assert!(matches!(
        &session.config_options()[0].kind,
        AcpSessionConfigOptionKind::Select { current_value, .. }
            if current_value == "fixture-fast"
    ));
    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn config_option_update_emits_ordered_event_and_replaces_snapshot() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let events = collect_turn(
        session
            .prompt("send config update")
            .await
            .expect("send configuration update prompt"),
    )
    .await;

    assert_eq!(
        events.iter().map(event_kind).collect::<Vec<_>>(),
        vec!["reasoning", "config", "text", "finished"]
    );
    let updated = events
        .iter()
        .find_map(|event| match event {
            AcpTurnEvent::ConfigOptionsUpdated(options) => Some(options),
            _ => None,
        })
        .expect("configuration update event");
    assert!(matches!(
        &updated[0].kind,
        AcpSessionConfigOptionKind::Select { current_value, .. }
            if current_value == "fixture-smart"
    ));
    assert!(matches!(
        &updated[1].kind,
        AcpSessionConfigOptionKind::Boolean {
            current_value: true
        }
    ));
    assert_eq!(session.config_options().as_slice(), updated.as_slice());

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn sets_exact_select_and_boolean_config_options() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");

    session
        .set_config_option(
            "fixture-model",
            AcpSessionConfigValue::Select("fixture-smart".to_owned()),
        )
        .await
        .expect("set exact advertised select value");
    assert!(matches!(
        &session.config_options()[0].kind,
        AcpSessionConfigOptionKind::Select { current_value, .. }
            if current_value == "fixture-smart"
    ));

    session
        .set_config_option("fixture-thinking", AcpSessionConfigValue::Boolean(true))
        .await
        .expect("set exact advertised boolean value");
    assert!(matches!(
        &session.config_options()[1].kind,
        AcpSessionConfigOptionKind::Boolean {
            current_value: true
        }
    ));

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn rejects_invalid_config_ids_and_values_without_sending_them() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let initial = session.config_options();

    let unknown_id = session
        .set_config_option(
            "not-advertised",
            AcpSessionConfigValue::Select("fixture-smart".to_owned()),
        )
        .await
        .expect_err("unknown configuration ID must be rejected");
    assert_eq!(unknown_id.kind, AcpErrorKind::InvalidConfiguration);

    let unknown_value = session
        .set_config_option(
            "fixture-model",
            AcpSessionConfigValue::Select("not-advertised".to_owned()),
        )
        .await
        .expect_err("unknown select value must be rejected");
    assert_eq!(unknown_value.kind, AcpErrorKind::InvalidConfiguration);

    let wrong_kind = session
        .set_config_option("fixture-model", AcpSessionConfigValue::Boolean(true))
        .await
        .expect_err("wrong configuration value kind must be rejected");
    assert_eq!(wrong_kind.kind, AcpErrorKind::InvalidConfiguration);
    assert_eq!(session.config_options(), initial);

    session
        .set_config_option("fixture-thinking", AcpSessionConfigValue::Boolean(true))
        .await
        .expect("actor remains usable after rejected values");
    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn rejected_load_is_explicit_and_does_not_publish_session_id() {
    let mut config = fixture_config(&[]);
    config.args[1] = "fail-on-load".to_owned();
    config.session_start = AcpSessionStart::Load("fixture-session".to_owned());
    let launch = AcpConversationSession::start(config).expect("spawn fixture actor");
    let pre_ready_handle = launch.handle();

    let error = match launch.wait().await {
        Ok(_) => panic!("rejected session load should not become ready"),
        Err(error) => error,
    };

    assert_eq!(error.kind, AcpErrorKind::LoadSession);
    assert_eq!(error.message, "failed to load the ACP session");
    assert_eq!(pre_ready_handle.session_id(), None);
}

#[tokio::test]
async fn load_requires_adapter_capability() {
    let mut config = fixture_config(&[]);
    config.args[1] = "no-load-capability".to_owned();
    config.session_start = AcpSessionStart::Load("fixture-session".to_owned());
    let launch = AcpConversationSession::start(config).expect("spawn fixture actor");
    let pre_ready_handle = launch.handle();

    let error = match launch.wait().await {
        Ok(_) => panic!("unsupported session load should not become ready"),
        Err(error) => error,
    };

    assert_eq!(error.kind, AcpErrorKind::LoadSessionUnsupported);
    assert_eq!(pre_ready_handle.session_id(), None);
}

#[tokio::test]
async fn normalizes_reasoning_text_plan_tool_usage_and_finish() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let events = collect_turn(
        session
            .prompt("normalize this turn")
            .await
            .expect("send normalization prompt"),
    )
    .await;

    assert_eq!(
        events.iter().map(event_kind).collect::<Vec<_>>(),
        vec![
            "reasoning",
            "plan",
            "tool",
            "tool",
            "usage",
            "text",
            "finished",
        ]
    );
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::ReasoningDelta(delta) if delta.text == "fixture thought"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::TextDelta(delta) if delta.text == "echo: normalize this turn"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::PlanUpdated(plan)
            if plan.entries.len() == 2
                && plan.entries[0].priority == AcpPlanPriority::High
                && plan.entries[0].status == AcpPlanStatus::Completed
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::ToolCallUpdated(update)
            if update.tool_call_id == "fixture-normalize-tool"
                && update.kind == Some(AcpToolKind::Execute)
                && update.status == Some(AcpToolStatus::InProgress)
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::ToolCallUpdated(update)
            if update.tool_call_id == "fixture-normalize-tool"
                && update.status == Some(AcpToolStatus::Completed)
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::UsageUpdated(usage)
            if usage.used_tokens == 128
                && usage.context_window_tokens == 4096
                && usage.cost.as_ref().is_some_and(|cost| cost.currency == "USD")
    )));
    assert_eq!(
        events.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::EndTurn))
    );

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn permission_request_exposes_exact_options_and_accepts_one_response() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let events = session
        .prompt("permission please")
        .await
        .expect("send permission prompt");

    let mut events_before_permission = Vec::new();
    let request = loop {
        match events.recv().await.expect("permission event") {
            AcpTurnEvent::PermissionRequested(request) => break request,
            event => events_before_permission.push(event),
        }
    };
    assert_eq!(events_before_permission.len(), 1);
    assert!(matches!(
        &events_before_permission[0],
        AcpTurnEvent::ReasoningDelta(delta) if delta.text == "fixture thought"
    ));
    assert_eq!(request.tool_call.tool_call_id, "fixture-tool");
    assert_eq!(request.tool_call.title.as_deref(), Some("Fixture tool"));
    assert_eq!(request.options.len(), 2);
    assert_eq!(request.options[0].name, "Allow once");
    assert_eq!(request.options[0].kind, AcpPermissionOptionKind::AllowOnce);
    assert_eq!(request.options[1].name, "Reject");
    assert_eq!(request.options[1].kind, AcpPermissionOptionKind::RejectOnce);

    session
        .respond_to_permission(
            request.request_id,
            AcpPermissionDecision::Selected {
                option_id: request.options[0].option_id.clone(),
            },
        )
        .await
        .expect("select advertised permission option");
    let duplicate = session
        .respond_to_permission(request.request_id, AcpPermissionDecision::Cancelled)
        .await
        .expect_err("permission request must resolve exactly once");
    assert_eq!(duplicate.kind, AcpErrorKind::Closed);

    let mut all_events = events_before_permission;
    all_events.extend(collect_turn(events).await);
    assert!(all_events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::ReasoningDelta(delta) if delta.text == "fixture thought"
    )));
    assert!(all_events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::TextDelta(delta) if delta.text == "permission granted"
    )));
    assert_eq!(
        all_events.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::EndTurn))
    );
    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn permission_request_returns_the_exact_reject_option() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let events = session
        .prompt("permission please")
        .await
        .expect("send permission prompt");
    let request = loop {
        if let AcpTurnEvent::PermissionRequested(request) =
            events.recv().await.expect("permission event")
        {
            break request;
        }
    };
    session
        .respond_to_permission(
            request.request_id,
            AcpPermissionDecision::Selected {
                option_id: request.options[1].option_id.clone(),
            },
        )
        .await
        .expect("select exact rejection option");

    let remaining = collect_turn(events).await;
    assert!(remaining.iter().any(|event| matches!(
        event,
        AcpTurnEvent::TextDelta(delta) if delta.text == "permission denied"
    )));
    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn permission_request_rejects_unadvertised_option_without_consuming_request() {
    let session = AcpConversationSession::launch(fixture_config(&[]))
        .await
        .expect("launch fixture actor");
    let events = session
        .prompt("permission please")
        .await
        .expect("send permission prompt");
    let request = loop {
        if let AcpTurnEvent::PermissionRequested(request) =
            events.recv().await.expect("permission event")
        {
            break request;
        }
    };

    let error = session
        .respond_to_permission(
            request.request_id,
            AcpPermissionDecision::Selected {
                option_id: "not-advertised".to_owned(),
            },
        )
        .await
        .expect_err("unadvertised option must fail closed");
    assert_eq!(error.kind, AcpErrorKind::InvalidConfiguration);
    session
        .respond_to_permission(request.request_id, AcpPermissionDecision::Cancelled)
        .await
        .expect("request remains cancellable after invalid selection");
    let _ = collect_turn(events).await;
    session.shutdown().await.expect("shut down fixture actor");
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_interrupts_each_handshake_stage_and_reaps_the_child() {
    for behavior in [
        "hang-on-initialize",
        "hang-on-authentication",
        "hang-on-new-session",
    ] {
        let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
        let pid_file = temp_dir.path().join("fixture.pid");
        let args = vec![
            "--pid-file".to_owned(),
            pid_file.to_string_lossy().into_owned(),
        ];
        let mut config = fixture_config(&args);
        config.args[1] = behavior.to_owned();
        let launch = AcpConversationSession::start(config).expect("spawn fixture actor");
        let session = launch.handle();
        assert_eq!(session.session_id(), None);
        let pid = wait_for_pid(&pid_file).await;

        tokio::time::timeout(Duration::from_secs(3), session.cancel())
            .await
            .expect("handshake cancellation should be bounded")
            .expect("cancel fixture actor during handshake");
        let result = tokio::time::timeout(Duration::from_secs(3), launch.wait())
            .await
            .expect("launch result should resolve after cancellation");
        let error = match result {
            Ok(_) => panic!("cancelled launch should not become ready"),
            Err(error) => error,
        };

        assert_eq!(error.kind, AcpErrorKind::Closed);
        assert_process_reaped(pid).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_sends_session_cancel_and_reaps_the_child() {
    let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor");
    let pid = read_pid(&pid_file);
    let events = session
        .prompt("cancel this turn")
        .await
        .expect("send cancellable prompt");

    tokio::time::timeout(Duration::from_secs(3), session.cancel())
        .await
        .expect("cancellation should be bounded")
        .expect("cancel fixture actor");
    let events = collect_turn(events).await;

    assert_eq!(
        events.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::Cancelled))
    );
    assert_process_reaped(pid).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_reaps_child_when_update_queue_is_full() {
    let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor");
    let pid = read_pid(&pid_file);
    let events = session
        .prompt("fill event queue")
        .await
        .expect("start queue-filling prompt");
    tokio::time::sleep(Duration::from_millis(100)).await;

    tokio::time::timeout(Duration::from_secs(3), session.cancel())
        .await
        .expect("cancellation should not depend on update consumption")
        .expect("cancel fixture actor");
    let events = collect_turn(events).await;

    assert_eq!(events.len(), 65);
    assert!(matches!(
        &events[0],
        AcpTurnEvent::ReasoningDelta(delta) if delta.text == "fixture thought"
    ));
    for index in 0..63 {
        assert!(matches!(
            &events[index + 1],
            AcpTurnEvent::TextDelta(delta)
                if delta.text == format!("queued update {index}")
        ));
    }
    assert_eq!(
        events.last(),
        Some(&AcpTurnEvent::Finished(AcpFinishReason::Cancelled))
    );
    assert_process_reaped(pid).await;
}

#[cfg(unix)]
#[tokio::test]
async fn update_queue_overflow_fails_only_after_child_reaping() {
    let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor");
    let pid = read_pid(&pid_file);
    let events = session
        .prompt("overflow event queue")
        .await
        .expect("start overflowing prompt");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let events = collect_turn(events).await;

    assert_eq!(events.len(), 65);
    assert!(matches!(
        events.last(),
        Some(AcpTurnEvent::Failed(failure))
            if failure.message.contains("produced updates faster")
    ));
    assert!(
        !process_exists(pid),
        "terminal failure preceded child reaping"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn shutdown_reaps_the_entire_adapter_process_group() {
    let temp_dir = tempfile::tempdir().expect("create process-tree PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let descendant_pid_file = temp_dir.path().join("descendant.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
        "--descendant-pid-file".to_owned(),
        descendant_pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor with descendant");
    let pid = read_pid(&pid_file);
    let descendant_pid = wait_for_pid(&descendant_pid_file).await;

    session.shutdown().await.expect("shut down fixture actor");

    assert_process_reaped(pid).await;
    assert_process_reaped(descendant_pid).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_last_session_handle_reaps_the_process_group() {
    let temp_dir = tempfile::tempdir().expect("create process-tree PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let descendant_pid_file = temp_dir.path().join("descendant.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
        "--descendant-pid-file".to_owned(),
        descendant_pid_file.to_string_lossy().into_owned(),
    ];
    let session = AcpConversationSession::launch(fixture_config(&args))
        .await
        .expect("launch fixture actor with descendant");
    let pid = read_pid(&pid_file);
    let descendant_pid = wait_for_pid(&descendant_pid_file).await;

    drop(session);

    assert_process_reaped(pid).await;
    assert_process_reaped(descendant_pid).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn adapter_crashes_are_redacted_and_reaped_before_failure_delivery() {
    for behavior in ["malformed-on-prompt", "eof-on-prompt"] {
        let temp_dir = tempfile::tempdir().expect("create adapter crash PID directory");
        let pid_file = temp_dir.path().join("fixture.pid");
        let args = vec![
            "--pid-file".to_owned(),
            pid_file.to_string_lossy().into_owned(),
            "--emit-sensitive-stderr".to_owned(),
        ];
        let mut config = fixture_config(&args);
        config.args[1] = behavior.to_owned();
        let session = AcpConversationSession::launch(config)
            .await
            .expect("launch crashing fixture actor");
        let pid = read_pid(&pid_file);
        let events = collect_turn(
            session
                .prompt("prompt-secret")
                .await
                .expect("send prompt to crashing fixture"),
        )
        .await;

        let Some(AcpTurnEvent::Failed(failure)) = events.last() else {
            panic!("adapter crash should produce a terminal failure");
        };
        for forbidden in [
            "fixture-secret",
            "prompt-secret",
            "/home/alice/private",
            "session-secret",
        ] {
            assert!(!failure.message.contains(forbidden));
        }
        assert!(
            !process_exists(pid),
            "adapter failure was delivered before the child was reaped"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn prompt_timeout_is_bounded_redacted_and_eventually_reaps_the_adapter() {
    let temp_dir = tempfile::tempdir().expect("create timeout PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
        "--emit-sensitive-stderr".to_owned(),
    ];
    let mut config = fixture_config(&args);
    config.args[1] = "hang-on-prompt".to_owned();
    config.timeouts.prompt = Duration::from_millis(100);
    let session = AcpConversationSession::launch(config)
        .await
        .expect("launch nonresponsive fixture actor");
    let pid = read_pid(&pid_file);
    let events = collect_turn(
        session
            .prompt("prompt-secret")
            .await
            .expect("send prompt to nonresponsive fixture"),
    )
    .await;

    let Some(AcpTurnEvent::Failed(failure)) = events.last() else {
        panic!("prompt timeout should produce a terminal failure");
    };
    assert!(failure.message.contains("timed out"));
    for forbidden in [
        "fixture-secret",
        "prompt-secret",
        "/home/alice/private",
        "session-secret",
    ] {
        assert!(!failure.message.contains(forbidden));
    }
    assert_process_reaped(pid).await;
}

#[test]
fn environment_variables_are_stripped_from_the_adapter() {
    const CHILD_MARKER: &str = "ACP_ENV_STRIP_TEST_CHILD";
    const REPORT_PATH: &str = "ACP_ENV_STRIP_TEST_REPORT";

    if std::env::var_os(CHILD_MARKER).is_some() {
        let report_path = PathBuf::from(
            std::env::var_os(REPORT_PATH).expect("child environment report path should be set"),
        );
        let runtime = tokio::runtime::Runtime::new().expect("create child test runtime");
        runtime.block_on(async {
            let args = vec![
                "--env-report-file".to_owned(),
                report_path.to_string_lossy().into_owned(),
            ];
            let session = AcpConversationSession::launch(fixture_config(&args))
                .await
                .expect("launch fixture actor with stripped environment");
            session.shutdown().await.expect("shut down fixture actor");
        });
        let report: Value = serde_json::from_slice(
            &std::fs::read(report_path).expect("read child environment report"),
        )
        .expect("parse child environment report");
        assert_eq!(report["openaiApiKeyPresent"], false);
        assert_eq!(report["codexApiKeyPresent"], false);
        assert_eq!(report["warpApiKeyPresent"], false);
        assert_eq!(report["warpAccessTokenPresent"], false);
        assert_eq!(report["unrelatedSecretPresent"], false);
        return;
    }

    let temp_dir = tempfile::tempdir().expect("create environment report directory");
    let report_path = temp_dir.path().join("environment.json");
    let status = Command::new(std::env::current_exe().expect("find integration test executable"))
        .args([
            "--exact",
            "environment_variables_are_stripped_from_the_adapter",
        ])
        .env(CHILD_MARKER, "1")
        .env(REPORT_PATH, &report_path)
        .env("OPENAI_API_KEY", "must-not-reach-adapter")
        .env("CODEX_API_KEY", "must-not-reach-adapter")
        .env("WARP_API_KEY", "must-not-reach-adapter")
        .env("WARP_ACCESS_TOKEN", "must-not-reach-adapter")
        .env("ACP_UNRELATED_SECRET", "must-not-reach-adapter")
        .status()
        .expect("run isolated environment stripping test");
    assert!(
        status.success(),
        "isolated environment stripping test failed"
    );
}

async fn wait_for_pid(path: &Path) -> i32 {
    for _ in 0..40 {
        if path.exists() {
            return read_pid(path);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    read_pid(path)
}

fn event_kind(event: &AcpTurnEvent) -> &'static str {
    match event {
        AcpTurnEvent::TextDelta(_) => "text",
        AcpTurnEvent::ReasoningDelta(_) => "reasoning",
        AcpTurnEvent::PlanUpdated(_) => "plan",
        AcpTurnEvent::ToolCallUpdated(_) => "tool",
        AcpTurnEvent::PermissionRequested(_) => "permission",
        AcpTurnEvent::ConfigOptionsUpdated(_) => "config",
        AcpTurnEvent::UsageUpdated(_) => "usage",
        AcpTurnEvent::Finished(_) => "finished",
        AcpTurnEvent::Failed(_) => "failed",
    }
}

fn read_pid(path: &Path) -> i32 {
    std::fs::read_to_string(path)
        .expect("fixture should record its PID")
        .parse()
        .expect("fixture PID should be numeric")
}

#[cfg(unix)]
async fn assert_process_reaped(pid: i32) {
    for _ in 0..40 {
        if !process_exists(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!process_exists(pid), "fixture process {pid} was not reaped");
}

#[cfg(unix)]
fn process_exists(pid: i32) -> bool {
    // SAFETY: signal 0 does not deliver a signal; it only queries process existence.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
