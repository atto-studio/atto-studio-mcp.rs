//! JSON-RPC 2.0 framing helpers.
//!
//! All inbound frames are parsed into a small, explicit enum. Framing rules are
//! enforced strictly and failures produce structured [`McpError`] values: a
//! malformed or surprising frame never panics and never falls back to a
//! permissive interpretation.

use serde_json::{json, Value};

use crate::error::McpError;
use crate::transport::MAX_MESSAGE_BYTES;

/// The only JSON-RPC version this crate speaks.
pub const JSONRPC_VERSION: &str = "2.0";

/// Maximum number of bytes retained from a peer-supplied method name.
const MAX_METHOD_BYTES: usize = 128;

/// Maximum number of bytes retained from a peer-supplied error message.
const MAX_RPC_ERROR_MESSAGE: usize = 512;

/// The outcome carried by a JSON-RPC response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseOutcome {
    /// A successful result value.
    Result(Value),
    /// A JSON-RPC error object.
    Error {
        /// Numeric error code.
        code: i64,
        /// Sanitized error message.
        message: String,
    },
}

/// A parsed inbound frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    /// A response to a client request.
    Response {
        /// Request id echoed by the server.
        id: u64,
        /// Result or error payload.
        outcome: ResponseOutcome,
    },
    /// A server-initiated notification (no id, no response expected).
    Notification {
        /// Method name (bounded).
        method: String,
    },
    /// A server-initiated request. This client does not implement server
    /// methods and answers with `-32601 Method not found`.
    ServerRequest {
        /// Request id.
        id: u64,
        /// Method name (bounded).
        method: String,
    },
}

/// A client request frame, as seen by a mock server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestFrame {
    /// Request id.
    pub id: u64,
    /// Method name.
    pub method: String,
    /// Optional params object.
    pub params: Option<Value>,
}

/// Parse a client request frame (used by the mock server and tests).
///
/// # Errors
///
/// Returns [`McpError::MalformedJson`] for invalid JSON and
/// [`McpError::Protocol`] when the frame is not a JSON-RPC 2.0 request with an
/// integer id.
pub fn parse_request_frame(raw: &str) -> Result<RequestFrame, McpError> {
    let value: Value = crate::strict_json::parse(raw).map_err(|_| McpError::MalformedJson)?;
    let object = value.as_object().ok_or(McpError::Protocol {
        reason: "frame is not an object",
    })?;
    require_version(object.get("jsonrpc"))?;
    let id = require_id(object.get("id"))?;
    let method = require_method(object.get("method"))?;
    if object.contains_key("result") || object.contains_key("error") {
        return Err(McpError::Protocol {
            reason: "request frame carries a result or error member",
        });
    }
    Ok(RequestFrame {
        id,
        method,
        params: object.get("params").cloned(),
    })
}

/// Parse a client notification frame (used by the mock server and tests).
///
/// # Errors
///
/// Returns [`McpError::MalformedJson`] for invalid JSON and
/// [`McpError::Protocol`] when the frame is not a notification.
pub fn parse_notification_frame(raw: &str) -> Result<(String, Option<Value>), McpError> {
    let value: Value = crate::strict_json::parse(raw).map_err(|_| McpError::MalformedJson)?;
    let object = value.as_object().ok_or(McpError::Protocol {
        reason: "frame is not an object",
    })?;
    require_version(object.get("jsonrpc"))?;
    if object.get("id").is_some_and(|id| !id.is_null()) {
        return Err(McpError::Protocol {
            reason: "notification frame carries an id",
        });
    }
    let method = require_method(object.get("method"))?;
    Ok((method, object.get("params").cloned()))
}

/// Parse any inbound frame.
///
/// # Errors
///
/// Returns a structured error for invalid JSON, a missing or wrong `jsonrpc`
/// member, a non-integer id, or a frame that is neither a response, a
/// notification nor a request.
pub fn parse_inbound(raw: &str) -> Result<Inbound, McpError> {
    let value: Value = crate::strict_json::parse(raw).map_err(|_| McpError::MalformedJson)?;
    let object = value.as_object().ok_or(McpError::Protocol {
        reason: "frame is not an object",
    })?;
    require_version(object.get("jsonrpc"))?;

    let id_member = object.get("id");
    let has_id = id_member.is_some_and(|id| !id.is_null());
    let method_member = object.get("method");

    match (has_id, method_member) {
        (true, Some(_)) => {
            let id = require_id(id_member)?;
            let method = require_method(method_member)?;
            Ok(Inbound::ServerRequest { id, method })
        }
        (true, None) => {
            let id = require_id(id_member)?;
            let has_result = object.contains_key("result");
            let has_error = object.contains_key("error");
            let outcome = match (has_result, has_error) {
                (true, false) => {
                    ResponseOutcome::Result(object.get("result").cloned().unwrap_or(Value::Null))
                }
                (false, true) => parse_error_object(object.get("error"))?,
                _ => {
                    return Err(McpError::Protocol {
                        reason: "response must carry exactly one of result or error",
                    })
                }
            };
            Ok(Inbound::Response { id, outcome })
        }
        (false, Some(_)) => {
            let method = require_method(method_member)?;
            Ok(Inbound::Notification { method })
        }
        (false, None) => Err(McpError::Protocol {
            reason: "frame is neither a response, notification nor request",
        }),
    }
}

/// Encode a request frame, enforcing the transport size bound.
///
/// # Errors
///
/// Returns [`McpError::MessageTooLarge`] if the encoded frame exceeds
/// [`MAX_MESSAGE_BYTES`].
pub fn encode_request(id: u64, method: &str, params: Option<&Value>) -> Result<String, McpError> {
    let mut frame = json!({"jsonrpc": JSONRPC_VERSION, "id": id, "method": method});
    if let (Some(map), Some(params)) = (frame.as_object_mut(), params) {
        map.insert("params".to_owned(), params.clone());
    }
    encode_bounded(&frame)
}

/// Encode a notification frame, enforcing the transport size bound.
///
/// # Errors
///
/// Returns [`McpError::MessageTooLarge`] if the encoded frame exceeds
/// [`MAX_MESSAGE_BYTES`].
pub fn encode_notification(method: &str, params: Option<&Value>) -> Result<String, McpError> {
    let mut frame = json!({"jsonrpc": JSONRPC_VERSION, "method": method});
    if let (Some(map), Some(params)) = (frame.as_object_mut(), params) {
        map.insert("params".to_owned(), params.clone());
    }
    encode_bounded(&frame)
}

/// Encode a success response (used by mock servers and tests).
///
/// # Errors
///
/// Returns [`McpError::MessageTooLarge`] if the encoded frame exceeds
/// [`MAX_MESSAGE_BYTES`].
pub fn encode_result_response(id: u64, result: &Value) -> Result<String, McpError> {
    encode_bounded(&json!({"jsonrpc": JSONRPC_VERSION, "id": id, "result": result}))
}

/// Encode an error response (used by mock servers and tests).
///
/// # Errors
///
/// Returns [`McpError::MessageTooLarge`] if the encoded frame exceeds
/// [`MAX_MESSAGE_BYTES`].
pub fn encode_error_response(id: u64, code: i64, message: &str) -> Result<String, McpError> {
    encode_bounded(&json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": {"code": code, "message": message}
    }))
}

fn encode_bounded(frame: &Value) -> Result<String, McpError> {
    let encoded = serde_json::to_string(frame).map_err(McpError::transport)?;
    if encoded.len() > MAX_MESSAGE_BYTES {
        return Err(McpError::MessageTooLarge {
            limit: MAX_MESSAGE_BYTES,
        });
    }
    Ok(encoded)
}

fn require_version(member: Option<&Value>) -> Result<(), McpError> {
    match member.and_then(Value::as_str) {
        Some(JSONRPC_VERSION) => Ok(()),
        Some(_) => Err(McpError::Protocol {
            reason: "unsupported jsonrpc version",
        }),
        None => Err(McpError::Protocol {
            reason: "missing jsonrpc member",
        }),
    }
}

fn require_id(member: Option<&Value>) -> Result<u64, McpError> {
    member.and_then(Value::as_u64).ok_or(McpError::Protocol {
        reason: "id must be a non-negative integer",
    })
}

fn require_method(member: Option<&Value>) -> Result<String, McpError> {
    let method = member.and_then(Value::as_str).ok_or(McpError::Protocol {
        reason: "method must be a string",
    })?;
    if method.is_empty() || method.len() > MAX_METHOD_BYTES {
        return Err(McpError::Protocol {
            reason: "method length out of range",
        });
    }
    Ok(method.to_owned())
}

fn parse_error_object(member: Option<&Value>) -> Result<ResponseOutcome, McpError> {
    let object = member
        .and_then(Value::as_object)
        .ok_or(McpError::Protocol {
            reason: "error member must be an object",
        })?;
    let code = object
        .get("code")
        .and_then(Value::as_i64)
        .ok_or(McpError::Protocol {
            reason: "error code must be an integer",
        })?;
    let raw_message = object
        .get("message")
        .and_then(Value::as_str)
        .ok_or(McpError::Protocol {
            reason: "error message must be a string",
        })?;
    let mut message = String::new();
    for ch in raw_message.chars() {
        if message.len() + ch.len_utf8() > MAX_RPC_ERROR_MESSAGE {
            break;
        }
        if ch.is_control() && ch != '\t' {
            message.push('?');
        } else {
            message.push(ch);
        }
    }
    Ok(ResponseOutcome::Error { code, message })
}

#[test]
fn rejects_ambiguous_frames_before_routing() {
    assert!(parse_inbound(r#"{"jsonrpc":"2.0","id":1,"\u0069d":2,"result":{}}"#).is_err());
    assert!(parse_request_frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"a","params":{"tool":"a","tool":"b"}}"#
    )
    .is_err());
    assert!(parse_notification_frame(
        r#"{"jsonrpc":"2.0","method":"a","method":"b"}"#
    )
    .is_err());
}
