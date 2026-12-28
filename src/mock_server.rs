//! Deterministic in-process MCP server for tests.
//!
//! [`MockServer`] implements [`Transport`], so a [`crate::client::Client`] can
//! drive it exactly like a stdio child without spawning a process. It models
//! discovery, invocation, JSON-RPC errors and malformed results.

use std::collections::VecDeque;

use serde_json::{json, Value};

use crate::error::McpError;
use crate::jsonrpc::{
    encode_error_response, encode_result_response, parse_notification_frame, parse_request_frame,
    RequestFrame,
};
use crate::transport::{Transport, MAX_MESSAGE_BYTES};

/// How a mock tool responds to `tools/call`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockBehavior {
    /// Return `echo: <arguments JSON>` as a text block.
    Echo,
    /// Return a fixed text block.
    Text(String),
    /// Return a JSON-RPC error.
    Error {
        /// Error code.
        code: i64,
        /// Error message.
        message: String,
    },
    /// Return a result whose `content` member is not an array.
    MalformedResult,
    /// Return a text block of `bytes` bytes.
    OversizedResult {
        /// Size of the text payload.
        bytes: usize,
    },
}

/// One tool served by the mock server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockTool {
    /// Advertised name.
    pub name: String,
    /// Advertised description (untrusted text).
    pub description: String,
    /// Advertised input schema.
    pub schema: Value,
    /// Call behavior.
    pub behavior: MockBehavior,
}

impl MockTool {
    /// Create an echoing tool with a permissive object schema.
    #[must_use]
    pub fn echo(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: "echoes arguments".to_owned(),
            schema: json!({"type": "object", "additionalProperties": true}),
            behavior: MockBehavior::Echo,
        }
    }

    /// Create a tool with an explicit behavior.
    #[must_use]
    pub fn new(name: impl Into<String>, behavior: MockBehavior) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            schema: json!({"type": "object"}),
            behavior,
        }
    }

    /// Replace the description.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Replace the schema.
    #[must_use]
    pub fn with_schema(mut self, schema: Value) -> Self {
        self.schema = schema;
        self
    }
}

/// In-process mock MCP server implementing [`Transport`].
#[derive(Debug)]
pub struct MockServer {
    outbound: VecDeque<String>,
    tools: Vec<MockTool>,
    calls: Vec<(String, Value)>,
    notifications: Vec<String>,
}

impl MockServer {
    /// Create a server advertising `tools`.
    #[must_use]
    pub fn new(tools: Vec<MockTool>) -> Self {
        Self {
            outbound: VecDeque::new(),
            tools,
            calls: Vec::new(),
            notifications: Vec::new(),
        }
    }

    /// Calls received so far as `(tool name, arguments)`.
    #[must_use]
    pub fn calls(&self) -> &[(String, Value)] {
        &self.calls
    }

    /// Notification methods received so far.
    #[must_use]
    pub fn notifications(&self) -> &[String] {
        &self.notifications
    }

    /// Number of queued response frames.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.outbound.len()
    }

    fn dispatch(&mut self, frame: RequestFrame) -> Result<(), McpError> {
        let response = match frame.method.as_str() {
            "initialize" => encode_result_response(
                frame.id,
                &json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "atto-mock", "version": "0.1.0"},
                }),
            )?,
            "tools/list" => {
                let tools: Vec<Value> = self
                    .tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool.name,
                            "description": tool.description,
                            "inputSchema": tool.schema,
                        })
                    })
                    .collect();
                encode_result_response(frame.id, &json!({"tools": tools}))?
            }
            "tools/call" => self.call(frame.id, frame.params.as_ref())?,
            "ping" => encode_result_response(frame.id, &json!({}))?,
            other => {
                let safe: String = other.chars().filter(|c| !c.is_control()).take(64).collect();
                encode_error_response(frame.id, -32601, &format!("method not found: {safe}"))?
            }
        };
        self.outbound.push_back(response);
        Ok(())
    }

    fn call(&mut self, id: u64, params: Option<&Value>) -> Result<String, McpError> {
        let params = params.and_then(Value::as_object);
        let name = params
            .and_then(|params| params.get("name"))
            .and_then(Value::as_str)
            .ok_or(McpError::Protocol {
                reason: "tools/call requires a string name",
            })?;
        let arguments = params
            .and_then(|params| params.get("arguments"))
            .cloned()
            .unwrap_or(Value::Null);
        let Some(tool) = self.tools.iter().find(|tool| tool.name == name).cloned() else {
            return encode_error_response(id, -32602, "unknown tool");
        };
        self.calls.push((name.to_owned(), arguments));
        match tool.behavior {
            MockBehavior::Echo => encode_result_response(
                id,
                &json!({
                    "content": [{"type": "text", "text": format!("echo: {}", self.calls.last().map(|(_, args)| args).cloned().unwrap_or(Value::Null))}],
                    "isError": false,
                }),
            ),
            MockBehavior::Text(text) => encode_result_response(
                id,
                &json!({"content": [{"type": "text", "text": text}], "isError": false}),
            ),
            MockBehavior::Error { code, message } => encode_error_response(id, code, &message),
            MockBehavior::MalformedResult => {
                encode_result_response(id, &json!({"content": "not-an-array"}))
            }
            MockBehavior::OversizedResult { bytes } => encode_result_response(
                id,
                &json!({"content": [{"type": "text", "text": "x".repeat(bytes)}]}),
            ),
        }
    }
}

impl Transport for MockServer {
    fn send_line(&mut self, line: &str) -> Result<(), McpError> {
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(McpError::MessageTooLarge {
                limit: MAX_MESSAGE_BYTES,
            });
        }
        if let Ok(frame) = parse_request_frame(line) {
            return self.dispatch(frame);
        }
        match parse_notification_frame(line) {
            Ok((method, _params)) => {
                self.notifications.push(method);
                Ok(())
            }
            Err(_) => {
                self.outbound.push_back("not json".to_owned());
                Ok(())
            }
        }
    }

    fn recv_line(&mut self) -> Result<Option<String>, McpError> {
        match self.outbound.pop_front() {
            Some(line) => Ok(Some(line)),
            None => Ok(None),
        }
    }

    fn recv_line_timeout(
        &mut self,
        _timeout: std::time::Duration,
    ) -> Result<Option<String>, McpError> {
        self.recv_line()
    }
}
