use std::fmt;
use std::path::PathBuf;

use serde_json::Value;

/// An SDK-independent prompt composed of ordered ACP content blocks.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AcpPrompt {
    pub blocks: Vec<AcpPromptBlock>,
}

impl AcpPrompt {
    #[must_use]
    pub fn new(blocks: impl IntoIterator<Item = AcpPromptBlock>) -> Self {
        Self {
            blocks: blocks.into_iter().collect(),
        }
    }

    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::new([AcpPromptBlock::text(text)])
    }
}

impl fmt::Debug for AcpPrompt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcpPrompt")
            .field("blocks", &self.blocks)
            .finish()
    }
}

impl From<String> for AcpPrompt {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}

impl From<&str> for AcpPrompt {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl From<&String> for AcpPrompt {
    fn from(text: &String) -> Self {
        Self::text(text)
    }
}

impl From<AcpPromptBlock> for AcpPrompt {
    fn from(block: AcpPromptBlock) -> Self {
        Self::new([block])
    }
}

impl From<Vec<AcpPromptBlock>> for AcpPrompt {
    fn from(blocks: Vec<AcpPromptBlock>) -> Self {
        Self { blocks }
    }
}

/// An ordered content block in an [`AcpPrompt`].
#[derive(Clone, PartialEq, Eq)]
pub enum AcpPromptBlock {
    Text(String),
    Image {
        data: String,
        mime_type: String,
    },
    EmbeddedTextResource {
        text: String,
        uri: String,
        mime_type: Option<String>,
    },
    ResourceLink {
        name: String,
        uri: String,
        mime_type: Option<String>,
        size: Option<i64>,
    },
}

impl AcpPromptBlock {
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    #[must_use]
    pub fn image(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Image {
            data: data.into(),
            mime_type: mime_type.into(),
        }
    }

    #[must_use]
    pub fn embedded_text_resource(
        text: impl Into<String>,
        uri: impl Into<String>,
        mime_type: Option<String>,
    ) -> Self {
        Self::EmbeddedTextResource {
            text: text.into(),
            uri: uri.into(),
            mime_type,
        }
    }

    #[must_use]
    pub fn resource_link(
        name: impl Into<String>,
        uri: impl Into<String>,
        mime_type: Option<String>,
        size: Option<i64>,
    ) -> Self {
        Self::ResourceLink {
            name: name.into(),
            uri: uri.into(),
            mime_type,
            size,
        }
    }
}

impl fmt::Debug for AcpPromptBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(_) => formatter.write_str("Text(<redacted>)"),
            Self::Image { mime_type, .. } => formatter
                .debug_struct("Image")
                .field("data", &"<redacted>")
                .field("mime_type", mime_type)
                .finish(),
            Self::EmbeddedTextResource { mime_type, .. } => formatter
                .debug_struct("EmbeddedTextResource")
                .field("text", &"<redacted>")
                .field("uri", &"<redacted>")
                .field("mime_type", mime_type)
                .finish(),
            Self::ResourceLink {
                mime_type, size, ..
            } => formatter
                .debug_struct("ResourceLink")
                .field("name", &"<redacted>")
                .field("uri", &"<redacted>")
                .field("mime_type", mime_type)
                .field("size", size)
                .finish(),
        }
    }
}

/// Stable snapshot of the ACP agent capabilities consumed by this runtime.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcpAgentCapabilities {
    pub load_session: bool,
    pub image: bool,
    pub embedded_context: bool,
    pub additional_directories: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
}

/// A normalized command advertised by the agent for the current session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAvailableCommand {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
}

/// An environment variable supplied to a stdio MCP server.
#[derive(Clone, PartialEq, Eq)]
pub struct AcpMcpEnvironmentVariable {
    pub name: String,
    pub value: String,
}

impl AcpMcpEnvironmentVariable {
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

impl fmt::Debug for AcpMcpEnvironmentVariable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcpMcpEnvironmentVariable")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// An HTTP header supplied to an HTTP or SSE MCP server.
#[derive(Clone, PartialEq, Eq)]
pub struct AcpMcpHttpHeader {
    pub name: String,
    pub value: String,
}

impl AcpMcpHttpHeader {
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

impl fmt::Debug for AcpMcpHttpHeader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AcpMcpHttpHeader")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// SDK-independent MCP server configuration passed during session setup.
#[derive(Clone, PartialEq, Eq)]
pub enum AcpMcpServer {
    Stdio {
        name: String,
        command: PathBuf,
        args: Vec<String>,
        env: Vec<AcpMcpEnvironmentVariable>,
    },
    Http {
        name: String,
        url: String,
        headers: Vec<AcpMcpHttpHeader>,
    },
    Sse {
        name: String,
        url: String,
        headers: Vec<AcpMcpHttpHeader>,
    },
}

impl AcpMcpServer {
    #[must_use]
    pub fn stdio(name: impl Into<String>, command: impl Into<PathBuf>) -> Self {
        Self::Stdio {
            name: name.into(),
            command: command.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    #[must_use]
    pub fn http(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self::Http {
            name: name.into(),
            url: url.into(),
            headers: Vec::new(),
        }
    }

    #[must_use]
    pub fn sse(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self::Sse {
            name: name.into(),
            url: url.into(),
            headers: Vec::new(),
        }
    }
}

impl fmt::Debug for AcpMcpServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdio {
                name,
                command,
                args,
                env,
            } => formatter
                .debug_struct("Stdio")
                .field("name", name)
                .field("command", command)
                .field("args", &RedactedCount(args.len()))
                .field("env", env)
                .finish(),
            Self::Http {
                name,
                url: _,
                headers,
            } => formatter
                .debug_struct("Http")
                .field("name", name)
                .field("url", &"<redacted>")
                .field("headers", headers)
                .finish(),
            Self::Sse {
                name,
                url: _,
                headers,
            } => formatter
                .debug_struct("Sse")
                .field("name", name)
                .field("url", &"<redacted>")
                .field("headers", headers)
                .finish(),
        }
    }
}

struct RedactedCount(usize);

impl fmt::Debug for RedactedCount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.0;
        write!(formatter, "<{count} redacted>")
    }
}

/// Arbitrary structured ACP data whose debug representation never exposes its value.
#[derive(Clone, PartialEq)]
pub struct AcpRedactedValue(Value);

impl AcpRedactedValue {
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self(value)
    }

    #[must_use]
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    #[must_use]
    pub fn into_value(self) -> Value {
        self.0
    }
}

impl From<Value> for AcpRedactedValue {
    fn from(value: Value) -> Self {
        Self::new(value)
    }
}

impl fmt::Debug for AcpRedactedValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
