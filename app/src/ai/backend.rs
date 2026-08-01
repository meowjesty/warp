mod event;
#[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
pub(crate) mod local_acp;
#[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
mod telemetry;

use std::path::PathBuf;

pub(crate) use event::{
    AgentBackendContentSnapshot, AgentBackendEvent, AgentBackendFinishReason, AgentBackendUsage,
};
pub use persistence::model::{AcpAgentId, PersistedAgentBackendIdentity};
use sha2::{Digest, Sha256};
#[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
pub(crate) use telemetry::LocalAcpTelemetryEvent;
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

use crate::auth::AuthStateProvider;
use crate::settings::AcpAgentLaunchSettings;

pub const CODEX_ACP_AGENT_ID: &str = "codex";

/// Agent implementations that can power the native Agent surface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentBackend {
    /// Warp's hosted Agent service.
    WarpHosted,
    /// A locally launched Agent Client Protocol adapter.
    Acp(AcpAgentId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcpWorkingDirectoryPolicy {
    ActiveTerminal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcpAgentConfig {
    pub id: AcpAgentId,
    pub display_name: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub allowed_mcp_server_ids: Vec<String>,
    pub working_directory_policy: AcpWorkingDirectoryPolicy,
}

impl AcpAgentConfig {
    pub fn codex() -> Self {
        Self {
            id: AcpAgentId::new(CODEX_ACP_AGENT_ID),
            display_name: "Codex".to_string(),
            executable: PathBuf::from("codex-acp"),
            args: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            working_directory_policy: AcpWorkingDirectoryPolicy::ActiveTerminal,
        }
    }

    pub fn codex_with_launch_settings(settings: &AcpAgentLaunchSettings) -> Self {
        Self {
            executable: settings.executable.clone(),
            args: settings.args.clone(),
            allowed_mcp_server_ids: settings.allowed_mcp_server_ids.clone(),
            ..Self::codex()
        }
    }

    pub fn configured_with_launch_settings(
        agent_id: &AcpAgentId,
        settings: &AcpAgentLaunchSettings,
    ) -> Option<Self> {
        let config = Self::codex_with_launch_settings(settings);
        (config.id == *agent_id).then_some(config)
    }

    pub fn launch_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"warp-acp-launch-config-v2\0");
        update_launch_fingerprint(&mut hasher, self.id.as_str().as_bytes());
        update_launch_fingerprint(&mut hasher, self.executable.as_os_str().as_encoded_bytes());
        for argument in &self.args {
            update_launch_fingerprint(&mut hasher, argument.as_bytes());
        }
        for server_id in &self.allowed_mcp_server_ids {
            update_launch_fingerprint(&mut hasher, server_id.as_bytes());
        }
        format!("{:x}", hasher.finalize())
    }
}

fn update_launch_fingerprint(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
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
    pub fn availability(&self, ctx: &AppContext) -> AgentBackendAvailability {
        let has_warp_account = !AuthStateProvider::as_ref(ctx)
            .get()
            .is_anonymous_or_logged_out();
        self.availability_for_warp_auth(has_warp_account)
    }

    fn availability_for_warp_auth(&self, has_warp_account: bool) -> AgentBackendAvailability {
        match self {
            AgentBackend::WarpHosted if has_warp_account => {
                AgentBackendAvailability::HostedAvailable
            }
            AgentBackend::WarpHosted => AgentBackendAvailability::RequiresWarpLogin,
            AgentBackend::Acp(_)
                if cfg!(all(not(target_family = "wasm"), feature = "local_fs")) =>
            {
                AgentBackendAvailability::LocalAvailable
            }
            AgentBackend::Acp(_) => AgentBackendAvailability::Unavailable(
                BackendUnavailableReason::LocalProcessesUnsupported,
            ),
        }
    }

    pub fn persisted_identity(&self) -> PersistedAgentBackendIdentity {
        match self {
            Self::WarpHosted => PersistedAgentBackendIdentity::WarpHosted,
            Self::Acp(agent_id) => PersistedAgentBackendIdentity::Acp {
                agent_id: agent_id.clone(),
                session_id: None,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentBackendSelectionEvent {
    Changed,
}

/// Surface-scoped backend choice used only when creating a new conversation.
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
        self.selected.clone()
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
        let local_backend = AgentBackend::Acp(AcpAgentConfig::codex().id);
        let local_available =
            local_backend.availability(ctx) == AgentBackendAvailability::LocalAvailable;
        let logged_in = AuthStateProvider::as_ref(ctx).get().is_logged_in();
        if !logged_in && local_available {
            local_backend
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
