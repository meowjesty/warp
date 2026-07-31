use std::time::Duration;

use acp_client::{ProbeAuthStatus, ProbeOptions, run_load_probe, run_probe};
use agent_client_protocol::AcpAgentConfig;
use agent_client_protocol::schema::v1::{ContentBlock, SessionUpdate, StopReason};
use instant::Instant;

fn fixture_config(behavior: &str, extra_args: &[String]) -> AcpAgentConfig {
    let mut args = vec!["--behavior".to_owned(), behavior.to_owned()];
    args.extend_from_slice(extra_args);
    AcpAgentConfig::new(env!("CARGO_BIN_EXE_acp-echo-fixture")).args(args)
}

fn probe_options(prompt: &str) -> ProbeOptions {
    let cwd = std::env::current_dir().expect("test working directory should exist");
    let mut options = ProbeOptions::new(cwd, prompt);
    options.timeout = Duration::from_secs(5);
    options
}

fn streamed_text(updates: &[SessionUpdate]) -> Vec<&str> {
    updates
        .iter()
        .filter_map(|update| match update {
            SessionUpdate::AgentMessageChunk(chunk) | SessionUpdate::AgentThoughtChunk(chunk) => {
                match &chunk.content {
                    ContentBlock::Text(text) => Some(text.text.as_str()),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn official_sdk_initializes_and_streams_from_fixture() {
    let report = run_probe(
        fixture_config("normal", &[]),
        probe_options("hello fixture"),
    )
    .await
    .expect("fixture probe should succeed");

    assert_eq!(report.initialize.protocol_version.as_u16(), 1);
    assert_eq!(
        report
            .initialize
            .agent_info
            .as_ref()
            .map(|info| info.name.as_str()),
        Some("warp-acp-echo-fixture")
    );
    assert_eq!(report.prompt.stop_reason, StopReason::EndTurn);
    assert_eq!(
        streamed_text(&report.updates),
        vec!["fixture thought", "echo: hello fixture"]
    );
}

#[tokio::test]
async fn official_sdk_answers_fixture_permission_request() {
    let mut options = probe_options("request permission");
    options.session_mode = Some("read-only".to_owned());
    let report = run_probe(fixture_config("normal", &[]), options)
        .await
        .expect("permission probe should succeed");

    assert_eq!(report.permission_requests.len(), 1);
    assert_eq!(
        report.permission_requests[0]
            .options
            .first()
            .map(|option| option.option_id.to_string()),
        Some("allow-once".to_owned())
    );
    assert_eq!(report.prompt.stop_reason, StopReason::EndTurn);
    assert_eq!(
        streamed_text(&report.updates),
        vec!["fixture thought", "permission granted"]
    );
}

#[tokio::test]
async fn session_cancel_reaches_fixture_and_returns_cancelled() {
    let mut options = probe_options("cancel this turn");
    options.cancel_after = Some(Duration::from_millis(25));

    let report = run_probe(fixture_config("normal", &[]), options)
        .await
        .expect("cancelled probe should complete cleanly");

    assert_eq!(report.prompt.stop_reason, StopReason::Cancelled);
    assert_eq!(streamed_text(&report.updates), vec!["fixture thought"]);
}

#[tokio::test]
async fn codex_auth_status_extension_is_sanitized() {
    let mut options = probe_options("check auth status");
    options.query_authentication_status = true;

    let report = run_probe(fixture_config("normal", &[]), options)
        .await
        .expect("auth-status probe should succeed");

    assert_eq!(report.auth_status, Some(ProbeAuthStatus::ChatGpt));
    assert!(
        !serde_json::to_string(&report.auth_status)
            .expect("serialize sanitized auth status")
            .contains("fixture@example.invalid")
    );
}

#[tokio::test]
async fn official_sdk_loads_session_in_fresh_fixture_process() {
    let config = fixture_config("normal", &[]);
    let initial = run_probe(config.clone(), probe_options("first turn"))
        .await
        .expect("initial fixture probe should succeed");
    let loaded = run_load_probe(
        config,
        initial.session.session_id,
        probe_options("second turn"),
    )
    .await
    .expect("session-load fixture probe should succeed");

    assert_eq!(loaded.prompt.stop_reason, StopReason::EndTurn);
    assert_eq!(
        streamed_text(&loaded.updates),
        vec![
            "fixture loaded history",
            "fixture thought",
            "echo: second turn"
        ]
    );
}

#[tokio::test]
async fn malformed_fixture_frame_fails_the_probe() {
    let error = run_probe(
        fixture_config("malformed-on-prompt", &[]),
        probe_options("trigger malformed output"),
    )
    .await
    .expect_err("malformed output should fail the probe");

    assert!(
        format!("{error:#}").contains("connection failed"),
        "unexpected error: {error:#}"
    );
}

#[tokio::test]
async fn fixture_eof_during_prompt_fails_the_probe() {
    let error = run_probe(
        fixture_config("eof-on-prompt", &[]),
        probe_options("trigger eof"),
    )
    .await
    .expect_err("EOF during a prompt should fail the probe");

    assert!(
        format!("{error:#}").contains("connection failed"),
        "unexpected error: {error:#}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_reaps_nonresponsive_fixture() {
    let temp_dir = tempfile::tempdir().expect("create fixture PID directory");
    let pid_file = temp_dir.path().join("fixture.pid");
    let extra_args = vec![
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ];
    let mut options = probe_options("hang forever");
    options.timeout = Duration::from_millis(250);

    let started_at = Instant::now();
    let error = run_probe(fixture_config("hang-on-prompt", &extra_args), options)
        .await
        .expect_err("nonresponsive fixture should time out");
    assert!(
        format!("{error:#}").contains("timed out"),
        "unexpected error: {error:#}"
    );
    assert!(started_at.elapsed() < Duration::from_secs(2));

    let pid: i32 = std::fs::read_to_string(&pid_file)
        .expect("fixture should record its PID")
        .parse()
        .expect("fixture PID should be numeric");
    for _ in 0..20 {
        if !process_exists(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!process_exists(pid), "fixture process {pid} was not reaped");
}

#[cfg(unix)]
fn process_exists(pid: i32) -> bool {
    // SAFETY: signal 0 does not deliver a signal; it only queries whether the
    // process exists and whether this process may signal it.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
