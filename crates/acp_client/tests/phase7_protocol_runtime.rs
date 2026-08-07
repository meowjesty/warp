use std::path::{Path, PathBuf};
use std::time::Duration;

use acp_client::{
    AcpAgentCapabilities, AcpConversationSession, AcpErrorKind, AcpLaunchConfig,
    AcpMcpEnvironmentVariable, AcpMcpHttpHeader, AcpMcpServer, AcpPrompt, AcpPromptBlock,
    AcpSessionStart, AcpTimeouts, AcpToolCallUpdate, AcpTurnEvent, AcpTurnEvents,
};
use serde_json::Value;

fn fixture_config(extra_args: Vec<String>) -> AcpLaunchConfig {
    let cwd = std::env::current_dir().expect("test working directory should exist");
    let mut config = AcpLaunchConfig::new(env!("CARGO_BIN_EXE_acp-echo-fixture"), cwd);
    config.args = vec!["--behavior".to_owned(), "normal".to_owned()];
    config.args.extend(extra_args);
    config.query_authentication_status = false;
    config.timeouts = AcpTimeouts {
        initialize: Duration::from_secs(3),
        authentication: Duration::from_secs(3),
        new_session: Duration::from_secs(3),
        prompt: Duration::from_secs(3),
        cancellation_grace: Duration::from_millis(250),
        shutdown_grace: Duration::from_millis(250),
    };
    config
}

fn report_args(path: &Path) -> Vec<String> {
    vec![
        "--request-report-file".to_owned(),
        path.to_string_lossy().into_owned(),
    ]
}

fn read_report(path: &Path) -> Vec<Value> {
    serde_json::from_slice(&std::fs::read(path).expect("read fixture request report"))
        .expect("parse fixture request report")
}

fn request<'a>(report: &'a [Value], method: &str) -> &'a Value {
    report
        .iter()
        .find(|message| message.get("method").and_then(Value::as_str) == Some(method))
        .unwrap_or_else(|| panic!("fixture report omitted {method}"))
}

async fn collect_turn(receiver: AcpTurnEvents) -> Vec<AcpTurnEvent> {
    let mut events = Vec::new();
    loop {
        let event = receiver.recv().await.expect("receive turn event");
        let terminal = matches!(event, AcpTurnEvent::Finished(_) | AcpTurnEvent::Failed(_));
        events.push(event);
        if terminal {
            return events;
        }
    }
}

#[tokio::test]
async fn snapshots_agent_capabilities_and_advertises_no_client_handlers() {
    let temp_dir = tempfile::tempdir().expect("create request report directory");
    let report_path = temp_dir.path().join("requests.json");
    let mut args = report_args(&report_path);
    args.extend([
        "--image-capability".to_owned(),
        "--embedded-context-capability".to_owned(),
        "--additional-directories-capability".to_owned(),
        "--mcp-http-capability".to_owned(),
        "--mcp-sse-capability".to_owned(),
    ]);
    let session = AcpConversationSession::launch(fixture_config(args))
        .await
        .expect("launch fully capable fixture");

    assert_eq!(
        session.agent_capabilities(),
        AcpAgentCapabilities {
            load_session: true,
            image: true,
            embedded_context: true,
            additional_directories: true,
            mcp_http: true,
            mcp_sse: true,
        }
    );
    let report = read_report(&report_path);
    let initialize = request(&report, "initialize");
    assert_eq!(
        initialize.pointer("/params/clientCapabilities/fs/readTextFile"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        initialize.pointer("/params/clientCapabilities/fs/writeTextFile"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        initialize.pointer("/params/clientCapabilities/terminal"),
        Some(&Value::Bool(false))
    );
    assert!(
        initialize
            .pointer("/params/clientCapabilities/session")
            .is_none()
    );

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn sends_typed_prompt_blocks_in_order_when_capabilities_allow_them() {
    let temp_dir = tempfile::tempdir().expect("create request report directory");
    let report_path = temp_dir.path().join("requests.json");
    let mut args = report_args(&report_path);
    args.extend([
        "--image-capability".to_owned(),
        "--embedded-context-capability".to_owned(),
    ]);
    let session = AcpConversationSession::launch(fixture_config(args))
        .await
        .expect("launch prompt-capable fixture");
    let prompt = AcpPrompt::new([
        AcpPromptBlock::text("typed blocks"),
        AcpPromptBlock::image("aW1hZ2U=", "image/png"),
        AcpPromptBlock::embedded_text_resource(
            "embedded context",
            "file:///context.txt",
            Some("text/plain".to_owned()),
        ),
        AcpPromptBlock::resource_link(
            "linked context",
            "file:///linked.txt",
            Some("text/plain".to_owned()),
            Some(42),
        ),
    ]);

    let events = session.prompt(prompt).await.expect("send typed prompt");
    let _ = collect_turn(events).await;
    let report = read_report(&report_path);
    let blocks = request(&report, "session/prompt")
        .pointer("/params/prompt")
        .and_then(Value::as_array)
        .expect("prompt blocks should be an array");
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.get("type").and_then(Value::as_str))
            .collect::<Vec<_>>(),
        vec![
            Some("text"),
            Some("image"),
            Some("resource"),
            Some("resource_link"),
        ]
    );
    assert_eq!(blocks[0]["text"], "typed blocks");
    assert_eq!(blocks[1]["data"], "aW1hZ2U=");
    assert_eq!(blocks[2]["resource"]["text"], "embedded context");
    assert_eq!(blocks[3]["size"], 42);

    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn rejects_unadvertised_image_and_embedded_prompt_blocks_without_dropping_them() {
    let session = AcpConversationSession::launch(fixture_config(Vec::new()))
        .await
        .expect("launch baseline fixture");

    let image_error = session
        .prompt(AcpPrompt::new([AcpPromptBlock::image(
            "aW1hZ2U=",
            "image/png",
        )]))
        .await
        .err()
        .expect("unadvertised image must be rejected");
    assert_eq!(image_error.kind, AcpErrorKind::InvalidConfiguration);

    let embedded_error = session
        .prompt(AcpPrompt::new([AcpPromptBlock::embedded_text_resource(
            "context",
            "file:///context",
            None,
        )]))
        .await
        .err()
        .expect("unadvertised embedded context must be rejected");
    assert_eq!(embedded_error.kind, AcpErrorKind::InvalidConfiguration);

    let events = session
        .prompt("actor remains usable")
        .await
        .expect("send baseline text after rejected prompts");
    let _ = collect_turn(events).await;
    session.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn sends_normalized_additional_directories_for_new_and_load_and_rejects_without_capability() {
    let temp_dir = tempfile::tempdir().expect("create workspace directories");
    let cwd = temp_dir.path().join("cwd");
    let first = temp_dir.path().join("first");
    let second = temp_dir.path().join("second");
    std::fs::create_dir_all(&cwd).expect("create cwd");
    std::fs::create_dir_all(&first).expect("create first additional directory");
    std::fs::create_dir_all(&second).expect("create second additional directory");
    let expected = vec![
        first.canonicalize().expect("canonicalize first directory"),
        second
            .canonicalize()
            .expect("canonicalize second directory"),
    ];

    for session_start in [
        AcpSessionStart::New,
        AcpSessionStart::Load("fixture-session".to_owned()),
    ] {
        let report_path = temp_dir.path().join(match &session_start {
            AcpSessionStart::New => "new.json",
            AcpSessionStart::Load(_) => "load.json",
        });
        let mut args = report_args(&report_path);
        args.push("--additional-directories-capability".to_owned());
        let mut config = fixture_config(args);
        config.cwd.clone_from(&cwd);
        config.additional_directories =
            vec![first.clone(), second.clone(), first.join("."), cwd.clone()];
        config.session_start = session_start.clone();
        let session = AcpConversationSession::launch(config)
            .await
            .expect("fixture should accept additional directories");
        let method = match session_start {
            AcpSessionStart::New => "session/new",
            AcpSessionStart::Load(_) => "session/load",
        };
        let report = read_report(&report_path);
        let actual = request(&report, method)
            .pointer("/params/additionalDirectories")
            .and_then(Value::as_array)
            .expect("additional directories should be present")
            .iter()
            .map(|value| PathBuf::from(value.as_str().expect("directory path should be a string")))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
        session.shutdown().await.expect("shut down fixture actor");
    }

    for session_start in [
        AcpSessionStart::New,
        AcpSessionStart::Load("fixture-session".to_owned()),
    ] {
        let mut config = fixture_config(Vec::new());
        config.cwd.clone_from(&cwd);
        config.additional_directories = vec![first.clone()];
        config.session_start = session_start;
        let error = AcpConversationSession::launch(config)
            .await
            .err()
            .expect("missing additional-directories capability must fail closed");
        assert_eq!(error.kind, AcpErrorKind::InvalidConfiguration);
    }
}

#[test]
fn validates_additional_directories_and_stdio_commands_before_process_launch() {
    let mut relative_directory = fixture_config(Vec::new());
    relative_directory.additional_directories = vec![PathBuf::from("relative-directory")];
    let error = match AcpConversationSession::start(relative_directory) {
        Ok(_) => panic!("relative additional directory must fail before launch"),
        Err(error) => error,
    };
    assert_eq!(error.kind, AcpErrorKind::InvalidConfiguration);

    let mut relative_command = fixture_config(Vec::new());
    relative_command.mcp_servers = vec![AcpMcpServer::stdio("relative", "mcp-server")];
    let error = match AcpConversationSession::start(relative_command) {
        Ok(_) => panic!("relative stdio command must fail before launch"),
        Err(error) => error,
    };
    assert_eq!(error.kind, AcpErrorKind::InvalidConfiguration);
}

#[tokio::test]
async fn sends_stdio_and_capability_gated_http_mcp_servers_for_new_and_load() {
    let temp_dir = tempfile::tempdir().expect("create request report directory");
    let command = std::env::current_exe().expect("resolve absolute test executable");
    let command_string = command.to_string_lossy().into_owned();

    for session_start in [
        AcpSessionStart::New,
        AcpSessionStart::Load("fixture-session".to_owned()),
    ] {
        let report_path = temp_dir.path().join(match &session_start {
            AcpSessionStart::New => "mcp-new.json",
            AcpSessionStart::Load(_) => "mcp-load.json",
        });
        let mut args = report_args(&report_path);
        args.push("--mcp-http-capability".to_owned());
        let mut config = fixture_config(args);
        config.session_start = session_start.clone();
        config.mcp_servers = vec![
            AcpMcpServer::Stdio {
                name: "local-tools".to_owned(),
                command: command.clone(),
                args: vec!["--fixture-mcp".to_owned()],
                env: vec![AcpMcpEnvironmentVariable::new("MCP_TOKEN", "secret")],
            },
            AcpMcpServer::Http {
                name: "remote-tools".to_owned(),
                url: "https://mcp.example.invalid".to_owned(),
                headers: vec![AcpMcpHttpHeader::new("Authorization", "secret")],
            },
        ];
        let session = AcpConversationSession::launch(config)
            .await
            .expect("fixture should accept supported MCP transports");
        let method = match session_start {
            AcpSessionStart::New => "session/new",
            AcpSessionStart::Load(_) => "session/load",
        };
        let report = read_report(&report_path);
        let servers = request(&report, method)
            .pointer("/params/mcpServers")
            .and_then(Value::as_array)
            .expect("MCP servers should be present");
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["name"], "local-tools");
        assert_eq!(servers[0]["command"], command_string);
        assert_eq!(servers[1]["type"], "http");
        assert_eq!(servers[1]["name"], "remote-tools");
        session.shutdown().await.expect("shut down fixture actor");
    }

    let mut unsupported = fixture_config(Vec::new());
    unsupported.mcp_servers = vec![AcpMcpServer::http(
        "unsupported",
        "https://mcp.example.invalid",
    )];
    let error = AcpConversationSession::launch(unsupported)
        .await
        .err()
        .expect("HTTP MCP without capability must fail closed");
    assert_eq!(error.kind, AcpErrorKind::InvalidConfiguration);
}

#[tokio::test]
async fn updates_available_commands_before_and_during_turns_and_during_load() {
    let before = AcpConversationSession::launch(fixture_config(vec![
        "--commands-before-session".to_owned(),
    ]))
    .await
    .expect("launch fixture with pre-session commands");
    let before_commands = before.available_commands();
    assert_eq!(before_commands[0].name, "fixture-before-session");
    assert_eq!(
        before_commands[0].input_hint.as_deref(),
        Some("optional input")
    );
    before.shutdown().await.expect("shut down fixture actor");

    let during =
        AcpConversationSession::launch(fixture_config(vec!["--commands-during-prompt".to_owned()]))
            .await
            .expect("launch fixture with prompt-time commands");
    assert!(during.available_commands().is_empty());
    let events = during
        .prompt("send config update")
        .await
        .expect("send command and config update prompt");
    let events = collect_turn(events).await;
    let during_commands = during.available_commands();
    assert_eq!(during_commands[0].name, "fixture-during-prompt");
    assert!(events.iter().any(|event| matches!(
        event,
        AcpTurnEvent::ConfigOptionsUpdated(options)
            if options.first().is_some_and(|option| option.id == "fixture-model")
    )));
    assert!(matches!(
        &during.config_options()[0].kind,
        acp_client::AcpSessionConfigOptionKind::Select { current_value, .. }
            if current_value == "fixture-smart"
    ));
    during.shutdown().await.expect("shut down fixture actor");

    let mut load_config = fixture_config(vec!["--commands-during-load".to_owned()]);
    load_config.session_start = AcpSessionStart::Load("fixture-session".to_owned());
    let loaded = AcpConversationSession::launch(load_config)
        .await
        .expect("load fixture with load-time commands");
    let loaded_commands = loaded.available_commands();
    assert_eq!(loaded_commands[0].name, "fixture-during-load");
    loaded.shutdown().await.expect("shut down fixture actor");
}

#[tokio::test]
async fn preserves_tool_raw_input_output_and_metadata_with_redacted_debug() {
    let session = AcpConversationSession::launch(fixture_config(Vec::new()))
        .await
        .expect("launch fixture actor");
    let events = session
        .prompt("normalize this turn")
        .await
        .expect("send normalization prompt");
    let tool_updates = collect_turn(events)
        .await
        .into_iter()
        .filter_map(|event| match event {
            AcpTurnEvent::ToolCallUpdated(update) => Some(update),
            AcpTurnEvent::TextDelta(_)
            | AcpTurnEvent::ReasoningDelta(_)
            | AcpTurnEvent::PlanUpdated(_)
            | AcpTurnEvent::PermissionRequested(_)
            | AcpTurnEvent::ConfigOptionsUpdated(_)
            | AcpTurnEvent::UsageUpdated(_)
            | AcpTurnEvent::Finished(_)
            | AcpTurnEvent::Failed(_) => None,
        })
        .collect::<Vec<AcpToolCallUpdate>>();

    assert_eq!(tool_updates.len(), 2);
    assert_eq!(
        tool_updates[0]
            .raw_input
            .as_ref()
            .expect("initial raw input")
            .as_value()["secretInput"],
        "fixture raw input"
    );
    assert_eq!(
        tool_updates[0]
            .raw_output
            .as_ref()
            .expect("initial raw output")
            .as_value()["secretOutput"],
        "fixture initial output"
    );
    assert_eq!(
        tool_updates[0]
            .meta
            .as_ref()
            .expect("initial metadata")
            .as_value()["fixtureMeta"],
        "fixture initial metadata"
    );
    assert_eq!(
        tool_updates[1]
            .raw_input
            .as_ref()
            .expect("replacement raw input")
            .as_value()["secretInput"],
        "fixture replacement input"
    );
    assert_eq!(
        tool_updates[1]
            .raw_output
            .as_ref()
            .expect("replacement raw output")
            .as_value()["secretOutput"],
        "fixture replacement output"
    );
    assert_eq!(
        tool_updates[1]
            .meta
            .as_ref()
            .expect("update metadata")
            .as_value()["fixtureMeta"],
        "fixture update metadata"
    );
    let debug = format!("{tool_updates:?}");
    assert!(!debug.contains("fixture raw input"));
    assert!(!debug.contains("fixture replacement output"));
    assert!(!debug.contains("fixture update metadata"));

    session.shutdown().await.expect("shut down fixture actor");
}
