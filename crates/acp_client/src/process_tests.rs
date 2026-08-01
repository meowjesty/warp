use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use agent_client_protocol::Error;
use agent_client_protocol::schema::v1::ErrorCode;
use futures::StreamExt;
use futures::io::{BufReader, Cursor};

use super::{
    AcpExecutableReadiness, CappedLines, MAX_PROTOCOL_FRAME_BYTES, PROCESS_ERROR_CODE,
    combine_protocol_and_cleanup, executable_readiness, executable_readiness_with_path,
    is_allowed_environment_variable, process_error, reviewed_path,
};

#[test]
fn environment_allowlist_excludes_credentials_and_unrelated_values() {
    assert!(is_allowed_environment_variable(OsStr::new("PATH")));
    assert!(is_allowed_environment_variable(OsStr::new("CODEX_HOME")));
    assert!(!is_allowed_environment_variable(OsStr::new(
        "OPENAI_API_KEY"
    )));
    assert!(!is_allowed_environment_variable(OsStr::new(
        "CODEX_API_KEY"
    )));
    assert!(!is_allowed_environment_variable(OsStr::new("WARP_API_KEY")));
    assert!(!is_allowed_environment_variable(OsStr::new(
        "WARP_ACCESS_TOKEN"
    )));
    assert!(!is_allowed_environment_variable(OsStr::new(
        "ACP_UNRELATED_SECRET"
    )));
}

#[test]
fn reviewed_path_excludes_relative_entries() {
    let absolute = std::env::current_exe()
        .expect("resolve test executable")
        .parent()
        .expect("test executable should have a parent")
        .to_path_buf();
    let path = std::env::join_paths([
        PathBuf::from("."),
        PathBuf::from("relative/bin"),
        absolute.clone(),
    ])
    .expect("construct test PATH");

    assert_eq!(reviewed_path(&path), std::env::join_paths([absolute]).ok());
}

#[test]
fn executable_readiness_reports_resolved_explicit_executable() {
    let executable = std::env::current_exe().expect("resolve test executable");

    assert_eq!(
        executable_readiness(&executable),
        AcpExecutableReadiness::Ready {
            resolved_path: executable
        }
    );
}

#[test]
fn executable_readiness_reports_missing_explicit_executable() {
    let directory = tempfile::tempdir().expect("create executable directory");
    let executable = directory.path().join("missing-acp-adapter");

    assert_eq!(
        executable_readiness(executable),
        AcpExecutableReadiness::NotFound
    );
}

#[cfg(unix)]
#[test]
fn executable_readiness_rejects_non_executable_file() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("create executable directory");
    let executable = directory.path().join("codex-acp");
    std::fs::write(&executable, b"#!/bin/sh\n").expect("write executable fixture");
    let mut permissions = executable
        .metadata()
        .expect("read executable metadata")
        .permissions();
    permissions.set_mode(0o600);
    std::fs::set_permissions(&executable, permissions).expect("clear executable permission");

    assert_eq!(
        executable_readiness(executable),
        AcpExecutableReadiness::NotFound
    );
}

#[cfg(unix)]
#[test]
fn executable_readiness_ignores_relative_path_entries() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("create executable directory");
    let executable = directory.path().join("codex-acp");
    std::fs::write(&executable, b"#!/bin/sh\n").expect("write executable fixture");
    let mut permissions = executable
        .metadata()
        .expect("read executable metadata")
        .permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&executable, permissions).expect("mark fixture executable");
    let path = std::env::join_paths([PathBuf::from("."), directory.path().to_path_buf()])
        .expect("construct test PATH");

    assert_eq!(
        executable_readiness_with_path(Path::new("codex-acp"), &path),
        AcpExecutableReadiness::Ready {
            resolved_path: executable
        }
    );
    assert_eq!(
        executable_readiness_with_path(Path::new("workspace-adapter"), OsStr::new(".")),
        AcpExecutableReadiness::NotFound
    );
}

#[test]
fn cleanup_failure_overrides_an_existing_protocol_failure() {
    let result = combine_protocol_and_cleanup(
        Err(Error::new(-32603, "protocol failed")),
        Err(process_error("cleanup failed")),
    );

    assert!(matches!(
        result.unwrap_err().code,
        ErrorCode::Other(code) if code == PROCESS_ERROR_CODE
    ));
}

#[tokio::test]
async fn capped_lines_reads_newline_delimited_frames() {
    let input = Cursor::new(b"first\r\nsecond\nthird".to_vec());
    let mut lines = CappedLines::new(BufReader::new(input));

    assert_eq!(lines.next().await.unwrap().unwrap(), "first");
    assert_eq!(lines.next().await.unwrap().unwrap(), "second");
    assert_eq!(lines.next().await.unwrap().unwrap(), "third");
    assert!(lines.next().await.is_none());
}

#[tokio::test]
async fn capped_lines_rejects_oversized_frames() {
    let input = Cursor::new(vec![b'x'; MAX_PROTOCOL_FRAME_BYTES + 1]);
    let mut lines = CappedLines::new(BufReader::new(input));

    let error = lines.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn capped_lines_rejects_non_utf8_frames() {
    let input = Cursor::new(vec![0xff, b'\n']);
    let mut lines = CappedLines::new(BufReader::new(input));

    let error = lines.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}
