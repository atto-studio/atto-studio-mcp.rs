//! Explicit wrappers for untrusted tool output.
//!
//! Tool results are data produced by an external process. They are never
//! interpreted as instructions, permissions or configuration. The wrappers
//! force callers to reach for [`UntrustedText::as_str`] so that the trust
//! boundary stays visible in review.

use std::fmt;

use serde_json::Value;

use crate::error::McpError;

/// Maximum number of content blocks retained from one result.
pub const MAX_CONTENT_BLOCKS: usize = 256;
/// Maximum byte length of one retained text block.
pub const MAX_BLOCK_BYTES: usize = 1_048_576;

/// Text that came from a server and must be treated as data.
#[derive(Clone, PartialEq, Eq)]
pub struct UntrustedText(String);

impl UntrustedText {
    /// Wrap a string. Control characters are preserved; callers must not print
    /// it into a terminal without their own escaping.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Explicitly borrow the underlying text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Byte length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the text is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for UntrustedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UntrustedText({} bytes)", self.0.len())
    }
}

impl fmt::Display for UntrustedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One content block from a tool result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    /// Plain text.
    Text(UntrustedText),
    /// A resource reference with optional text.
    Resource {
        /// Resource URI.
        uri: UntrustedText,
        /// Optional inline text.
        text: Option<UntrustedText>,
    },
    /// A block type this client does not model; the serialized payload is
    /// retained as opaque untrusted data.
    Other {
        /// Block type label (bounded, sanitized).
        kind: String,
        /// Serialized payload.
        payload: UntrustedText,
    },
}

impl ContentBlock {
    /// Text when this is a text block.
    #[must_use]
    pub fn as_text(&self) -> Option<&UntrustedText> {
        match self {
            Self::Text(text) => Some(text),
            Self::Resource { .. } | Self::Other { .. } => None,
        }
    }
}

/// A validated tool result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    blocks: Vec<ContentBlock>,
    is_error: bool,
}

impl ToolResult {
    /// Construct a result. `blocks` must already be bounded by the client.
    #[must_use]
    pub fn new(blocks: Vec<ContentBlock>, is_error: bool) -> Self {
        Self { blocks, is_error }
    }

    /// Content blocks in server order.
    #[must_use]
    pub fn blocks(&self) -> &[ContentBlock] {
        &self.blocks
    }

    /// Whether the server marked the call as failed.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.is_error
    }

    /// Concatenate all text blocks for display. The result remains untrusted.
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        for block in &self.blocks {
            if let ContentBlock::Text(text) = block {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text.as_str());
            }
        }
        out
    }
}

/// Parse and bound a `tools/call` result object.
///
/// # Errors
///
/// Returns [`McpError::InvalidResult`] when the payload is not an object with a
/// `content` array, when a block is malformed, and
/// [`McpError::ResultTooLarge`] when the configured byte or block budget is
/// exceeded.
pub fn parse_tool_result(
    value: &Value,
    max_result_bytes: usize,
    max_blocks: usize,
) -> Result<ToolResult, McpError> {
    let object = value.as_object().ok_or(McpError::InvalidResult {
        reason: "result must be an object",
    })?;
    let content =
        object
            .get("content")
            .and_then(Value::as_array)
            .ok_or(McpError::InvalidResult {
                reason: "result must carry a content array",
            })?;
    if content.len() > max_blocks {
        return Err(McpError::ResultTooLarge {
            limit: max_result_bytes,
        });
    }
    let is_error = object
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut total = 0usize;
    let mut blocks = Vec::with_capacity(content.len());
    for item in content {
        let block = item.as_object().ok_or(McpError::InvalidResult {
            reason: "content block must be an object",
        })?;
        let kind = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or(McpError::InvalidResult {
                reason: "content block must have a string type",
            })?;
        match kind {
            "text" => {
                let text =
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or(McpError::InvalidResult {
                            reason: "text block must have a string text member",
                        })?;
                total = total.saturating_add(text.len());
                if total > max_result_bytes {
                    return Err(McpError::ResultTooLarge {
                        limit: max_result_bytes,
                    });
                }
                blocks.push(ContentBlock::Text(UntrustedText::new(text)));
            }
            "resource" => {
                let resource = block.get("resource").and_then(Value::as_object).ok_or(
                    McpError::InvalidResult {
                        reason: "resource block must carry a resource object",
                    },
                )?;
                let uri =
                    resource
                        .get("uri")
                        .and_then(Value::as_str)
                        .ok_or(McpError::InvalidResult {
                            reason: "resource must have a string uri",
                        })?;
                let text = resource.get("text").and_then(Value::as_str);
                total = total
                    .saturating_add(uri.len())
                    .saturating_add(text.map_or(0, str::len));
                if total > max_result_bytes {
                    return Err(McpError::ResultTooLarge {
                        limit: max_result_bytes,
                    });
                }
                blocks.push(ContentBlock::Resource {
                    uri: UntrustedText::new(uri),
                    text: text.map(UntrustedText::new),
                });
            }
            other => {
                let kind = sanitize_label(other);
                let encoded = serde_json::to_string(item).map_err(|_| McpError::InvalidResult {
                    reason: "opaque block could not be serialized",
                })?;
                total = total.saturating_add(encoded.len());
                if total > max_result_bytes {
                    return Err(McpError::ResultTooLarge {
                        limit: max_result_bytes,
                    });
                }
                blocks.push(ContentBlock::Other {
                    kind,
                    payload: UntrustedText::new(encoded),
                });
            }
        }
    }
    Ok(ToolResult { blocks, is_error })
}

fn sanitize_label(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).take(64).collect()
}
