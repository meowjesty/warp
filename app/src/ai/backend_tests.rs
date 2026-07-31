use warpui::{App, SingletonEntity as _};

use super::{
    AgentBackend, AgentBackendAvailability, AgentBackendSelectionModel, BackendUnavailableReason,
};
use crate::auth::AuthStateProvider;

#[test]
fn local_acp_availability_does_not_depend_on_warp_auth() {
    let logged_out = AgentBackend::LocalAcp.availability_for_warp_auth(false);
    let logged_in = AgentBackend::LocalAcp.availability_for_warp_auth(true);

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
            AgentBackend::LocalAcp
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
