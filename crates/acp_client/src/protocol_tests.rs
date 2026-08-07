use std::path::PathBuf;

use serde_json::json;

use super::{
    AcpMcpEnvironmentVariable, AcpMcpHttpHeader, AcpMcpServer, AcpPrompt, AcpPromptBlock,
    AcpRedactedValue,
};

#[test]
fn prompt_debug_redacts_text_and_image_payloads() {
    let prompt = AcpPrompt::new([
        AcpPromptBlock::text("secret prompt"),
        AcpPromptBlock::image("secret image", "image/png"),
        AcpPromptBlock::embedded_text_resource(
            "secret context",
            "file:///secret-context.txt",
            Some("text/plain".to_owned()),
        ),
        AcpPromptBlock::resource_link(
            "secret resource name",
            "file:///secret-linked.txt",
            None,
            None,
        ),
    ]);

    let debug = format!("{prompt:?}");
    assert!(!debug.contains("secret prompt"));
    assert!(!debug.contains("secret image"));
    assert!(!debug.contains("secret context"));
    assert!(!debug.contains("secret-context"));
    assert!(!debug.contains("secret resource name"));
    assert!(!debug.contains("secret-linked"));
    assert!(debug.contains("<redacted>"));
}

#[test]
fn mcp_debug_redacts_values_arguments_and_urls() {
    let stdio = AcpMcpServer::Stdio {
        name: "stdio".to_owned(),
        command: PathBuf::from("/usr/bin/mcp"),
        args: vec!["--token=secret-arg".to_owned()],
        env: vec![AcpMcpEnvironmentVariable::new("TOKEN", "secret-env")],
    };
    let http = AcpMcpServer::Http {
        name: "http".to_owned(),
        url: "https://secret-user:secret-password@example.invalid?token=secret".to_owned(),
        headers: vec![AcpMcpHttpHeader::new("Authorization", "secret-header")],
    };

    let debug = format!("{stdio:?} {http:?}");
    assert!(!debug.contains("secret-arg"));
    assert!(!debug.contains("secret-env"));
    assert!(!debug.contains("secret-user"));
    assert!(!debug.contains("secret-password"));
    assert!(!debug.contains("secret-header"));
    assert!(debug.contains("TOKEN"));
    assert!(debug.contains("Authorization"));
}

#[test]
fn redacted_value_supports_structured_access_without_debug_disclosure() {
    let value = AcpRedactedValue::new(json!({"token": "secret-value"}));

    assert_eq!(value.as_value()["token"], "secret-value");
    assert_eq!(format!("{value:?}"), "<redacted>");
}
