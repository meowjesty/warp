use warpui::{App, SingletonEntity as _};

use super::{
    AcpAgentConfig, AcpAgentId, AgentBackend, AgentBackendAvailability, AgentBackendSelectionModel,
    BackendUnavailableReason,
};
use crate::auth::AuthStateProvider;

#[test]
fn codex_configuration_has_stable_device_local_identity() {
    let config = AcpAgentConfig::codex();

    assert_eq!(config.id.as_str(), "codex");
    assert_eq!(
        AcpAgentConfig::configured(&config.id)
            .expect("Codex should be configured")
            .id,
        config.id
    );
    assert!(AcpAgentConfig::configured(&AcpAgentId::new("unknown")).is_none());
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
