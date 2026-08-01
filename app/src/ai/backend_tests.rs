use std::path::PathBuf;

use warpui::{App, SingletonEntity as _};

use super::{
    AcpAgentConfig, AcpAgentId, AgentBackend, AgentBackendAvailability, AgentBackendSelectionModel,
    BackendUnavailableReason,
};
use crate::auth::AuthStateProvider;
use crate::settings::AcpAgentLaunchSettings;

#[test]
fn codex_configuration_has_stable_device_local_identity() {
    let config = AcpAgentConfig::codex();

    let launch_settings = AcpAgentLaunchSettings::default();
    assert_eq!(config.id.as_str(), "codex");
    assert_eq!(
        AcpAgentConfig::configured_with_launch_settings(&config.id, &launch_settings)
            .expect("Codex should be configured")
            .id,
        config.id
    );
    assert!(
        AcpAgentConfig::configured_with_launch_settings(
            &AcpAgentId::new("unknown"),
            &launch_settings,
        )
        .is_none()
    );
}

#[test]
fn launch_fingerprint_is_stable_and_covers_executable_and_ordered_arguments() {
    let settings = AcpAgentLaunchSettings {
        executable: PathBuf::from("codex-acp"),
        args: vec!["--model".to_owned(), "gpt-5".to_owned()],
        allowed_mcp_server_ids: vec!["server-a".to_owned()],
    };
    let config = AcpAgentConfig::codex_with_launch_settings(&settings);
    let fingerprint = config.launch_fingerprint();

    assert_eq!(fingerprint, config.launch_fingerprint());

    let mut changed_executable = settings.clone();
    changed_executable.executable = PathBuf::from("custom-codex-acp");
    assert_ne!(
        fingerprint,
        AcpAgentConfig::codex_with_launch_settings(&changed_executable).launch_fingerprint()
    );

    let mut reordered_arguments = settings.clone();
    reordered_arguments.args.reverse();
    assert_ne!(
        fingerprint,
        AcpAgentConfig::codex_with_launch_settings(&reordered_arguments).launch_fingerprint()
    );

    let mut changed_allowlist = settings;
    changed_allowlist.allowed_mcp_server_ids = vec!["server-b".to_owned()];
    assert_ne!(
        fingerprint,
        AcpAgentConfig::codex_with_launch_settings(&changed_allowlist).launch_fingerprint()
    );
}

#[test]
fn local_acp_availability_does_not_depend_on_warp_auth() {
    let backend = AgentBackend::Acp(AcpAgentConfig::codex().id);
    let logged_out = backend.availability_for_warp_auth(false);
    let logged_in = backend.availability_for_warp_auth(true);

    assert_eq!(logged_out, logged_in);
    if cfg!(all(not(target_family = "wasm"), feature = "local_fs")) {
        assert_eq!(logged_out, AgentBackendAvailability::LocalAvailable);
    } else {
        assert_eq!(
            logged_out,
            AgentBackendAvailability::Unavailable(
                BackendUnavailableReason::LocalProcessesUnsupported
            )
        );
    }
}

#[test]
fn logged_out_selection_model_defaults_to_local_acp_when_supported() {
    App::test((), |app| async move {
        app.add_singleton_model(|_| AuthStateProvider::new_logged_out_for_test());
        app.add_singleton_model(AgentBackendSelectionModel::new);

        let expected = if cfg!(all(not(target_family = "wasm"), feature = "local_fs")) {
            AgentBackend::Acp(AcpAgentConfig::codex().id)
        } else {
            AgentBackend::WarpHosted
        };
        app.read(|ctx| {
            assert_eq!(AgentBackendSelectionModel::as_ref(ctx).selected(), expected);
        });
    });
}

#[test]
fn warp_hosted_availability_requires_warp_login() {
    assert_eq!(
        AgentBackend::WarpHosted.availability_for_warp_auth(false),
        AgentBackendAvailability::RequiresWarpLogin
    );
    assert_eq!(
        AgentBackend::WarpHosted.availability_for_warp_auth(true),
        AgentBackendAvailability::HostedAvailable
    );
}
