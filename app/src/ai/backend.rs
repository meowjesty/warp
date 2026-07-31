mod event;
#[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
pub(crate) mod local_acp;

pub(crate) use event::{
    AgentBackendContentSnapshot, AgentBackendEvent, AgentBackendFinishReason, AgentBackendUsage,
};
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

use crate::auth::AuthStateProvider;

/// Agent implementations that can power the native Agent surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentBackend {
    /// Warp's hosted Agent service.
    WarpHosted,
    /// A locally launched Agent Client Protocol adapter.
    LocalAcp,
}

/// Why an Agent backend cannot currently be selected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendUnavailableReason {
    /// Local processes cannot be launched on this platform.
    LocalProcessesUnsupported,
}

/// Availability is backend-specific so local agents never inherit Warp account requirements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentBackendAvailability {
    LocalAvailable,
    HostedAvailable,
    RequiresWarpLogin,
    Unavailable(BackendUnavailableReason),
}

impl AgentBackend {
    pub fn availability(self, ctx: &AppContext) -> AgentBackendAvailability {
        let has_warp_account = !AuthStateProvider::as_ref(ctx)
            .get()
            .is_anonymous_or_logged_out();
        self.availability_for_warp_auth(has_warp_account)
    }

    fn availability_for_warp_auth(self, has_warp_account: bool) -> AgentBackendAvailability {
        match self {
            AgentBackend::WarpHosted if has_warp_account => {
                AgentBackendAvailability::HostedAvailable
            }
            AgentBackend::WarpHosted => AgentBackendAvailability::RequiresWarpLogin,
            AgentBackend::LocalAcp
                if cfg!(all(not(target_family = "wasm"), feature = "local_fs")) =>
            {
                AgentBackendAvailability::LocalAvailable
            }
            AgentBackend::LocalAcp => AgentBackendAvailability::Unavailable(
                BackendUnavailableReason::LocalProcessesUnsupported,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentBackendSelectionEvent {
    Changed,
}

/// Surface-scoped backend choice. Conversation-level persistence is added in Phase 3.
pub struct AgentBackendSelectionModel {
    selected: AgentBackend,
}

impl AgentBackendSelectionModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        Self {
            selected: Self::default_backend(ctx),
        }
    }

    pub fn selected(&self) -> AgentBackend {
        self.selected
    }

    pub fn set_selected(&mut self, selected: AgentBackend, ctx: &mut ModelContext<Self>) {
        if self.selected == selected {
            return;
        }

        self.selected = selected;
        ctx.notify();
        ctx.emit(AgentBackendSelectionEvent::Changed);
    }

    fn default_backend(ctx: &AppContext) -> AgentBackend {
        let local_available =
            AgentBackend::LocalAcp.availability(ctx) == AgentBackendAvailability::LocalAvailable;
        let logged_in = AuthStateProvider::as_ref(ctx).get().is_logged_in();
        if !logged_in && local_available {
            AgentBackend::LocalAcp
        } else {
            AgentBackend::WarpHosted
        }
    }

    pub fn selected_or_default(ctx: &AppContext) -> AgentBackend {
        if ctx.has_singleton_model::<Self>() {
            Self::as_ref(ctx).selected()
        } else {
            Self::default_backend(ctx)
        }
    }
}

impl Entity for AgentBackendSelectionModel {
    type Event = AgentBackendSelectionEvent;
}

impl SingletonEntity for AgentBackendSelectionModel {}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
