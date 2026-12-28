//! Structured, bounded error type shared by the whole crate.

use std::fmt;

/// Maximum number of bytes of peer-supplied text retained in an error message.
pub const MAX_ERROR_DETAIL: usize = 512;

/// Errors produced by the MCP client, transports and validation helpers.
///
/// Every variant maps to a stable [`McpError::code`] string so callers can
/// branch on the failure class instead of matching free-form text. Error
/// messages never contain credentials, and peer-supplied text is truncated to
/// [`MAX_ERROR_DETAIL`] bytes with control characters replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpError {
    /// The transport failed (I/O error, spawn failure, broken pipe).
    Transport {
        /// Truncated, control-character-stripped detail.
        detail: String,
    },
    /// A frame exceeded [`crate::transport::MAX_MESSAGE_BYTES`].
    MessageTooLarge {
        /// The enforced limit in bytes.
        limit: usize,
    },
    /// An inbound frame was not valid JSON.
    MalformedJson,
    /// An inbound frame violated JSON-RPC 2.0 framing rules.
    Protocol {
        /// Static reason label (never attacker-controlled).
        reason: &'static str,
    },
    /// A response arrived for a request id that was already completed.
    DuplicateResponseId {
        /// The offending id.
        id: u64,
    },
    /// A response arrived for an id that is not pending.
    UnknownResponseId {
        /// The offending id.
        id: u64,
    },
    /// The server selected a protocol version this client does not support.
    UnsupportedProtocolVersion {
        /// Version selected by the server (truncated).
        selected: String,
        /// The versions this client accepts, comma separated.
        supported: &'static str,
    },
    /// A method was called before the `initialize` handshake completed.
    NotInitialized,
    /// The tool name is not syntactically valid.
    InvalidToolName,
    /// The tool was not returned by `tools/list`.
    UnknownTool,
    /// The tool is not allowed by the caller-supplied [`crate::tools::ToolScope`].
    Denied {
        /// The denied tool name (already validated, bounded).
        tool: String,
    },
    /// A tool definition failed schema validation.
    InvalidToolSchema {
        /// The offending tool name (bounded) or `<unnamed>`.
        tool: String,
        /// Static reason label.
        reason: &'static str,
    },
    /// Two tools in one `tools/list` response shared a name.
    DuplicateToolName {
        /// The duplicated name.
        tool: String,
    },
    /// Too many tools were returned by `tools/list`.
    TooManyTools {
        /// The enforced limit.
        limit: usize,
    },
    /// Tool arguments were not an object or exceeded depth/node limits.
    InvalidArguments {
        /// Static reason label.
        reason: &'static str,
    },
    /// Serialized tool arguments exceeded the per-call limit.
    ArgumentsTooLarge {
        /// The enforced limit in bytes.
        limit: usize,
    },
    /// The peer reported a JSON-RPC error response.
    ServerError {
        /// JSON-RPC error code.
        code: i64,
        /// Truncated, sanitized message.
        message: String,
    },
    /// The tool result payload was malformed.
    InvalidResult {
        /// Static reason label.
        reason: &'static str,
    },
    /// The tool result exceeded content-block or byte limits.
    ResultTooLarge {
        /// The enforced limit in bytes.
        limit: usize,
    },
    /// The configured endpoint (program/argv) was rejected.
    InvalidEndpoint {
        /// Static reason label.
        reason: &'static str,
    },
    /// A read did not complete before the supplied deadline.
    TransportTimeout,
    /// A request deadline elapsed.
    Timeout {
        /// The request id that timed out.
        request_id: u64,
    },
    /// A request was cancelled by the caller.
    Cancelled {
        /// The cancelled request id.
        request_id: u64,
    },
    /// The transport reached end of stream.
    Closed,
    /// The request-id space is exhausted.
    IdExhausted,
}

impl McpError {
    /// Stable, machine-readable error code (snake case, no attacker data).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Transport { .. } => "transport",
            Self::MessageTooLarge { .. } => "message_too_large",
            Self::MalformedJson => "malformed_json",
            Self::Protocol { .. } => "protocol",
            Self::DuplicateResponseId { .. } => "duplicate_response_id",
            Self::UnknownResponseId { .. } => "unknown_response_id",
            Self::UnsupportedProtocolVersion { .. } => "unsupported_protocol_version",
            Self::NotInitialized => "not_initialized",
            Self::InvalidToolName => "invalid_tool_name",
            Self::UnknownTool => "unknown_tool",
            Self::Denied { .. } => "denied",
            Self::InvalidToolSchema { .. } => "invalid_tool_schema",
            Self::DuplicateToolName { .. } => "duplicate_tool_name",
            Self::TooManyTools { .. } => "too_many_tools",
            Self::InvalidArguments { .. } => "invalid_arguments",
            Self::ArgumentsTooLarge { .. } => "arguments_too_large",
            Self::ServerError { .. } => "server_error",
            Self::InvalidResult { .. } => "invalid_result",
            Self::ResultTooLarge { .. } => "result_too_large",
            Self::InvalidEndpoint { .. } => "invalid_endpoint",
            Self::TransportTimeout => "transport_timeout",
            Self::Timeout { .. } => "timeout",
            Self::Cancelled { .. } => "cancelled",
            Self::Closed => "closed",
            Self::IdExhausted => "id_exhausted",
        }
    }

    /// Build a transport error from an I/O failure, truncating and sanitizing
    /// the detail so that unbounded peer data cannot reach logs.
    #[must_use]
    pub fn transport(detail: impl fmt::Display) -> Self {
        Self::Transport {
            detail: sanitize_detail(&detail.to_string()),
        }
    }

    /// Build a server error from a JSON-RPC error object, truncating and
    /// sanitizing the message.
    #[must_use]
    pub fn server(code: i64, message: &str) -> Self {
        Self::ServerError {
            code,
            message: sanitize_detail(message),
        }
    }
}

/// Truncate to [`MAX_ERROR_DETAIL`] bytes on a char boundary and replace
/// control characters (except tab) with `?`.
fn sanitize_detail(input: &str) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if out.len() + ch.len_utf8() > MAX_ERROR_DETAIL {
            break;
        }
        if ch.is_control() && ch != '\t' {
            out.push('?');
        } else {
            out.push(ch);
        }
    }
    out
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport { detail } => write!(f, "transport error: {detail}"),
            Self::MessageTooLarge { limit } => {
                write!(f, "message exceeds the {limit} byte limit")
            }
            Self::MalformedJson => f.write_str("inbound frame is not valid JSON"),
            Self::Protocol { reason } => write!(f, "protocol violation: {reason}"),
            Self::DuplicateResponseId { id } => {
                write!(f, "duplicate response for request id {id}")
            }
            Self::UnknownResponseId { id } => write!(f, "unknown response id {id}"),
            Self::UnsupportedProtocolVersion {
                selected,
                supported,
            } => write!(
                f,
                "server selected unsupported protocol version '{selected}' (supported: {supported})"
            ),
            Self::NotInitialized => f.write_str("client is not initialized"),
            Self::InvalidToolName => f.write_str("tool name is not valid"),
            Self::UnknownTool => f.write_str("tool was not discovered via tools/list"),
            Self::Denied { tool } => write!(f, "tool '{tool}' is not allowed by the tool scope"),
            Self::InvalidToolSchema { tool, reason } => {
                write!(f, "tool '{tool}' has an invalid schema: {reason}")
            }
            Self::DuplicateToolName { tool } => write!(f, "duplicate tool name '{tool}'"),
            Self::TooManyTools { limit } => write!(f, "too many tools (limit {limit})"),
            Self::InvalidArguments { reason } => write!(f, "invalid arguments: {reason}"),
            Self::ArgumentsTooLarge { limit } => {
                write!(f, "arguments exceed the {limit} byte limit")
            }
            Self::ServerError { code, message } => {
                write!(f, "server error {code}: {message}")
            }
            Self::InvalidResult { reason } => write!(f, "invalid tool result: {reason}"),
            Self::ResultTooLarge { limit } => {
                write!(f, "tool result exceeds the {limit} byte limit")
            }
            Self::InvalidEndpoint { reason } => write!(f, "invalid endpoint: {reason}"),
            Self::TransportTimeout => f.write_str("transport read timed out"),
            Self::Timeout { request_id } => {
                write!(f, "request {request_id} timed out")
            }
            Self::Cancelled { request_id } => {
                write!(f, "request {request_id} was cancelled")
            }
            Self::Closed => f.write_str("transport closed"),
            Self::IdExhausted => f.write_str("request id space exhausted"),
        }
    }
}

impl std::error::Error for McpError {}
