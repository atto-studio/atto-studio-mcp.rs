//! Synchronous MCP client: handshake, discovery, scoped invocation and
//! cancellation over a bounded [`Transport`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::McpError;
use crate::jsonrpc::{
    encode_error_response, encode_notification, encode_request, parse_inbound, ResponseOutcome,
};
use crate::tools::{validate_json_bounds, validate_tool_name, ToolDef, ToolScope};
use crate::transport::Transport;
use crate::untrusted::{parse_tool_result, ToolResult, MAX_CONTENT_BLOCKS};

/// Protocol versions this client can negotiate, newest first.
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2024-11-05"];
const SUPPORTED_VERSIONS_LABEL: &str = "2025-06-18, 2024-11-05";
/// Maximum argument bytes accepted per call.
pub const MAX_ARGUMENT_BYTES: usize = 65_536;
/// Maximum result bytes retained per call.
pub const MAX_RESULT_BYTES: usize = 1_048_576;

/// Cooperative cancellation token.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Create a token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Client limits and protocol selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    /// Version requested in `initialize`.
    pub protocol_version: String,
    /// Versions accepted from the server.
    pub supported_versions: Vec<String>,
    /// Maximum tools accepted from `tools/list`.
    pub max_tools: usize,
    /// Maximum serialized schema bytes per tool.
    pub max_tool_schema_bytes: usize,
    /// Maximum serialized argument bytes per call.
    pub max_arguments_bytes: usize,
    /// Maximum result bytes retained per call.
    pub max_result_bytes: usize,
    /// Maximum content blocks retained per result.
    pub max_content_blocks: usize,
    /// Overall request deadline in milliseconds.
    pub request_timeout_ms: u64,
    /// Read poll interval in milliseconds.
    pub poll_interval_ms: u64,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            protocol_version: SUPPORTED_VERSIONS[0].to_owned(),
            supported_versions: SUPPORTED_VERSIONS
                .iter()
                .map(|version| (*version).to_owned())
                .collect(),
            max_tools: crate::tools::MAX_TOOLS,
            max_tool_schema_bytes: crate::tools::MAX_SCHEMA_BYTES,
            max_arguments_bytes: MAX_ARGUMENT_BYTES,
            max_result_bytes: MAX_RESULT_BYTES,
            max_content_blocks: MAX_CONTENT_BLOCKS,
            request_timeout_ms: 30_000,
            poll_interval_ms: 10,
        }
    }
}

impl ClientConfig {
    /// Validate configured limits.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::InvalidEndpoint`] when a limit is zero or exceeds
    /// the crate-wide maximum, or when no protocol version is configured.
    pub fn validate(&self) -> Result<(), McpError> {
        if self.protocol_version.is_empty() || self.supported_versions.is_empty() {
            return Err(McpError::InvalidEndpoint {
                reason: "at least one protocol version is required",
            });
        }
        if !self
            .supported_versions
            .iter()
            .any(|version| version == &self.protocol_version)
        {
            return Err(McpError::InvalidEndpoint {
                reason: "requested protocol version is not in the supported list",
            });
        }
        let checks = [
            (self.max_tools, crate::tools::MAX_TOOLS),
            (self.max_tool_schema_bytes, crate::tools::MAX_SCHEMA_BYTES),
            (self.max_arguments_bytes, MAX_ARGUMENT_BYTES),
            (self.max_result_bytes, MAX_RESULT_BYTES),
            (self.max_content_blocks, MAX_CONTENT_BLOCKS),
        ];
        for (value, limit) in checks {
            if value == 0 || value > limit {
                return Err(McpError::InvalidEndpoint {
                    reason: "configured limit is out of range",
                });
            }
        }
        if self.request_timeout_ms == 0 || self.poll_interval_ms == 0 {
            return Err(McpError::InvalidEndpoint {
                reason: "timeouts must be non-zero",
            });
        }
        Ok(())
    }
}

/// Validated `initialize` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitializeResult {
    /// Negotiated protocol version.
    pub protocol_version: String,
    /// Server name, if reported.
    pub server_name: String,
    /// Server version, if reported.
    pub server_version: String,
    /// Server capabilities (untrusted, informational only).
    pub capabilities: Value,
}

/// A synchronous MCP client over a [`Transport`].
pub struct Client<T: Transport> {
    transport: T,
    config: ClientConfig,
    next_id: u64,
    completed: BTreeSet<u64>,
    initialized: bool,
    tools: BTreeMap<String, ToolDef>,
}

impl<T: Transport> Client<T> {
    /// Create a client. Call [`Client::initialize`] before discovery or calls.
    ///
    /// # Errors
    ///
    /// Returns the [`ClientConfig::validate`] error when limits are invalid.
    pub fn new(transport: T, config: ClientConfig) -> Result<Self, McpError> {
        config.validate()?;
        Ok(Self {
            transport,
            config,
            next_id: 1,
            completed: BTreeSet::new(),
            initialized: false,
            tools: BTreeMap::new(),
        })
    }

    /// Access the underlying transport (for diagnostics and tests).
    #[must_use]
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Mutable access to the underlying transport.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Perform the `initialize` handshake and send the initialized
    /// notification.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::UnsupportedProtocolVersion`] when the server selects
    /// a version outside the configured list, and any transport, timeout or
    /// framing error produced while exchanging frames.
    pub fn initialize(&mut self) -> Result<InitializeResult, McpError> {
        let params = json!({
            "protocolVersion": self.config.protocol_version,
            "capabilities": {},
            "clientInfo": {
                "name": "atto-studio",
                "version": env!("CARGO_PKG_VERSION"),
            },
        });
        let value = self.request("initialize", Some(&params), None)?;
        let object = value.as_object().ok_or(McpError::InvalidResult {
            reason: "initialize result must be an object",
        })?;
        let protocol_version = object
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or(McpError::InvalidResult {
                reason: "initialize result must name a protocol version",
            })?;
        if !self
            .config
            .supported_versions
            .iter()
            .any(|version| version == protocol_version)
        {
            return Err(McpError::UnsupportedProtocolVersion {
                selected: protocol_version.chars().take(64).collect(),
                supported: SUPPORTED_VERSIONS_LABEL,
            });
        }
        let server_info = object.get("serverInfo").and_then(Value::as_object);
        let server_name = server_info
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(128)
            .collect();
        let server_version = server_info
            .and_then(|info| info.get("version"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(64)
            .collect();
        let capabilities = object.get("capabilities").cloned().unwrap_or(Value::Null);
        self.initialized = true;
        let notification = encode_notification("notifications/initialized", None)?;
        self.transport.send_line(&notification)?;
        Ok(InitializeResult {
            protocol_version: protocol_version.to_owned(),
            server_name,
            server_version,
            capabilities,
        })
    }

    /// Discover and validate the server's tools.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::NotInitialized`] before the handshake, and schema,
    /// duplicate-name, count and transport errors from the response.
    pub fn discover_tools(&mut self) -> Result<Vec<ToolDef>, McpError> {
        self.require_initialized()?;
        let value = self.request("tools/list", Some(&json!({})), None)?;
        let object = value.as_object().ok_or(McpError::InvalidResult {
            reason: "tools/list result must be an object",
        })?;
        let list =
            object
                .get("tools")
                .and_then(Value::as_array)
                .ok_or(McpError::InvalidResult {
                    reason: "tools/list result must carry a tools array",
                })?;
        if list.len() > self.config.max_tools {
            return Err(McpError::TooManyTools {
                limit: self.config.max_tools,
            });
        }
        let mut discovered = BTreeMap::new();
        for item in list {
            let entry = item.as_object().ok_or(McpError::InvalidToolSchema {
                tool: "<unnamed>".to_owned(),
                reason: "tool entry must be an object",
            })?;
            let name =
                entry
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or(McpError::InvalidToolSchema {
                        tool: "<unnamed>".to_owned(),
                        reason: "tool must have a string name",
                    })?;
            validate_tool_name(name)?;
            if discovered.contains_key(name) {
                return Err(McpError::DuplicateToolName {
                    tool: name.to_owned(),
                });
            }
            let description = entry
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let schema =
                entry
                    .get("inputSchema")
                    .cloned()
                    .ok_or_else(|| McpError::InvalidToolSchema {
                        tool: name.to_owned(),
                        reason: "tool must have an inputSchema",
                    })?;
            let encoded = serde_json::to_vec(&schema).map_err(McpError::transport)?;
            if encoded.len() > self.config.max_tool_schema_bytes {
                return Err(McpError::InvalidToolSchema {
                    tool: name.to_owned(),
                    reason: "input schema exceeds the configured limit",
                });
            }
            let tool = ToolDef::new(name, description, schema)?;
            discovered.insert(name.to_owned(), tool);
        }
        self.tools = discovered;
        Ok(self.tools.values().cloned().collect())
    }

    /// Discovered tools, sorted by name.
    #[must_use]
    pub fn tools(&self) -> Vec<&ToolDef> {
        self.tools.values().collect()
    }

    /// Invoke a discovered tool that the caller-supplied scope allows.
    ///
    /// # Errors
    ///
    /// Fails closed for unknown, denied, malformed and oversized calls, and
    /// surfaces server errors and malformed results.
    pub fn call_tool(
        &mut self,
        scope: &ToolScope,
        name: &str,
        arguments: &Value,
    ) -> Result<ToolResult, McpError> {
        self.call_tool_with_cancel(scope, name, arguments, &CancelToken::new())
    }

    /// Like [`Client::call_tool`] but observes cooperative cancellation.
    ///
    /// # Errors
    ///
    /// As [`Client::call_tool`], plus [`McpError::Cancelled`].
    pub fn call_tool_with_cancel(
        &mut self,
        scope: &ToolScope,
        name: &str,
        arguments: &Value,
        cancel: &CancelToken,
    ) -> Result<ToolResult, McpError> {
        self.require_initialized()?;
        validate_tool_name(name)?;
        if !self.tools.contains_key(name) {
            return Err(McpError::UnknownTool);
        }
        if !scope.allows(name) {
            return Err(McpError::Denied {
                tool: name.to_owned(),
            });
        }
        if !arguments.is_object() {
            return Err(McpError::InvalidArguments {
                reason: "arguments must be an object",
            });
        }
        validate_json_bounds(arguments)?;
        let encoded = serde_json::to_vec(arguments).map_err(McpError::transport)?;
        if encoded.len() > self.config.max_arguments_bytes {
            return Err(McpError::ArgumentsTooLarge {
                limit: self.config.max_arguments_bytes,
            });
        }
        let params = json!({"name": name, "arguments": arguments});
        let value = self.request("tools/call", Some(&params), Some(cancel))?;
        parse_tool_result(
            &value,
            self.config.max_result_bytes,
            self.config.max_content_blocks,
        )
    }

    /// Ask the server to cancel an in-flight request (best effort).
    ///
    /// # Errors
    ///
    /// Returns a transport or framing error when the notification cannot be
    /// sent.
    pub fn cancel_request(&mut self, request_id: u64) -> Result<(), McpError> {
        let notification = encode_notification(
            "notifications/cancelled",
            Some(&json!({"requestId": request_id, "reason": "cancelled by caller"})),
        )?;
        self.transport.send_line(&notification)
    }

    fn require_initialized(&self) -> Result<(), McpError> {
        if self.initialized {
            Ok(())
        } else {
            Err(McpError::NotInitialized)
        }
    }

    fn request(
        &mut self,
        method: &str,
        params: Option<&Value>,
        cancel: Option<&CancelToken>,
    ) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or(McpError::IdExhausted)?;
        let frame = encode_request(id, method, params)?;
        self.transport.send_line(&frame)?;
        let deadline = Instant::now() + Duration::from_millis(self.config.request_timeout_ms);
        loop {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                let _ = self.cancel_request(id);
                return Err(McpError::Cancelled { request_id: id });
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(McpError::Timeout { request_id: id });
            }
            let remaining = deadline.saturating_duration_since(now);
            let slice = remaining.min(Duration::from_millis(self.config.poll_interval_ms));
            let line = match self.transport.recv_line_timeout(slice) {
                Ok(Some(line)) => line,
                Ok(None) => return Err(McpError::Closed),
                Err(McpError::TransportTimeout) => continue,
                Err(error) => return Err(error),
            };
            match parse_inbound(&line)? {
                crate::jsonrpc::Inbound::Response {
                    id: response_id,
                    outcome,
                } => {
                    if response_id != id {
                        if self.completed.contains(&response_id) {
                            return Err(McpError::DuplicateResponseId { id: response_id });
                        }
                        return Err(McpError::UnknownResponseId { id: response_id });
                    }
                    self.completed.insert(id);
                    return match outcome {
                        ResponseOutcome::Result(value) => Ok(value),
                        ResponseOutcome::Error { code, message } => {
                            Err(McpError::server(code, &message))
                        }
                    };
                }
                crate::jsonrpc::Inbound::Notification { .. } => continue,
                crate::jsonrpc::Inbound::ServerRequest { id: server_id, .. } => {
                    let reply = encode_error_response(server_id, -32601, "method not found")?;
                    self.transport.send_line(&reply)?;
                }
            }
        }
    }
}
