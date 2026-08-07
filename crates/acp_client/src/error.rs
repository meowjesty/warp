use std::fmt;

/// Stable categories for failures produced by the local ACP runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpErrorKind {
    InvalidConfiguration,
    Launch,
    Initialize,
    Authentication,
    NewSession,
    LoadSession,
    LoadSessionUnsupported,
    Prompt,
    Protocol,
    Timeout,
    Connection,
    Process,
    Busy,
    Closed,
}

/// A sanitized ACP runtime failure.
///
/// Messages never include prompts, environment values, session IDs, or adapter
/// stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpError {
    pub kind: AcpErrorKind,
    pub message: String,
}

impl AcpError {
    pub(crate) fn new(kind: AcpErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn invalid_configuration(message: impl Into<String>) -> Self {
        Self::new(AcpErrorKind::InvalidConfiguration, message)
    }

    pub(crate) fn launch() -> Self {
        Self::new(AcpErrorKind::Launch, "failed to launch the ACP adapter")
    }

    pub(crate) fn initialize() -> Self {
        Self::new(
            AcpErrorKind::Initialize,
            "failed to initialize the ACP adapter",
        )
    }

    pub(crate) fn authentication(message: impl Into<String>) -> Self {
        Self::new(AcpErrorKind::Authentication, message)
    }

    pub(crate) fn new_session() -> Self {
        Self::new(AcpErrorKind::NewSession, "failed to create an ACP session")
    }

    pub(crate) fn load_session() -> Self {
        Self::new(AcpErrorKind::LoadSession, "failed to load the ACP session")
    }

    pub(crate) fn load_session_unsupported() -> Self {
        Self::new(
            AcpErrorKind::LoadSessionUnsupported,
            "the ACP adapter cannot resume saved sessions",
        )
    }

    pub(crate) fn prompt() -> Self {
        Self::new(AcpErrorKind::Prompt, "the ACP prompt failed")
    }

    pub(crate) fn timeout(stage: &str) -> Self {
        Self::new(
            AcpErrorKind::Timeout,
            format!("the ACP adapter timed out during {stage}"),
        )
    }

    pub(crate) fn connection() -> Self {
        Self::new(AcpErrorKind::Connection, "the ACP connection failed")
    }

    pub(crate) fn process() -> Self {
        Self::new(
            AcpErrorKind::Process,
            "failed to terminate and reap the ACP adapter process",
        )
    }

    pub(crate) fn busy() -> Self {
        Self::new(AcpErrorKind::Busy, "an ACP prompt is already active")
    }

    pub(crate) fn closed() -> Self {
        Self::new(AcpErrorKind::Closed, "the ACP session is closed")
    }
}

impl fmt::Display for AcpError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AcpError {}
