//! Tool discovery, schema validation and caller-supplied scopes.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::error::McpError;

/// Maximum tools accepted from one `tools/list` response.
pub const MAX_TOOLS: usize = 256;
/// Maximum byte length of a tool name.
pub const MAX_TOOL_NAME: usize = 64;
/// Maximum byte length of a tool description retained.
pub const MAX_DESCRIPTION_BYTES: usize = 8_192;
/// Maximum serialized size of one input schema.
pub const MAX_SCHEMA_BYTES: usize = 65_536;
/// Maximum JSON nesting depth accepted in schemas and arguments.
pub const MAX_JSON_DEPTH: usize = 16;
/// Maximum JSON nodes accepted in schemas and arguments.
pub const MAX_JSON_NODES: usize = 4_096;

/// A discovered tool. Descriptions are untrusted data, never policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDef {
    name: String,
    description: String,
    input_schema: Value,
}

impl ToolDef {
    /// Validate and construct a tool definition.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::InvalidToolName`] for an invalid name,
    /// [`McpError::InvalidToolSchema`] for a non-object or oversized schema,
    /// and [`McpError::InvalidArguments`] when the schema exceeds the JSON
    /// depth or node budget.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
    ) -> Result<Self, McpError> {
        let name = name.into();
        validate_tool_name(&name)?;
        let description = description.into();
        let description = truncate_chars(&description, MAX_DESCRIPTION_BYTES);
        if !input_schema.is_object() {
            return Err(McpError::InvalidToolSchema {
                tool: name,
                reason: "input schema must be an object",
            });
        }
        if let Some(kind) = input_schema.get("type") {
            if kind.as_str() != Some("object") {
                return Err(McpError::InvalidToolSchema {
                    tool: name,
                    reason: "input schema type must be 'object'",
                });
            }
        }
        let encoded = serde_json::to_vec(&input_schema).map_err(McpError::transport)?;
        if encoded.len() > MAX_SCHEMA_BYTES {
            return Err(McpError::InvalidToolSchema {
                tool: name,
                reason: "input schema exceeds the size limit",
            });
        }
        validate_json_bounds(&input_schema)?;
        Ok(Self {
            name,
            description,
            input_schema,
        })
    }

    /// Tool name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Untrusted description supplied by the server.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// JSON Schema for the arguments object.
    #[must_use]
    pub fn input_schema(&self) -> &Value {
        &self.input_schema
    }
}

/// Caller-supplied allowlist of tools that may be invoked.
///
/// A scope is independent of anything the server advertises: a tool
/// description cannot add names to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolScope {
    allowed: BTreeSet<String>,
}

impl ToolScope {
    /// Build a scope from tool names.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::InvalidToolName`] if any name is invalid, and
    /// [`McpError::TooManyTools`] when more than [`MAX_TOOLS`] names are given.
    pub fn new<I, S>(tools: I) -> Result<Self, McpError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut allowed = BTreeSet::new();
        for tool in tools {
            let tool = tool.into();
            validate_tool_name(&tool)?;
            if allowed.len() >= MAX_TOOLS && !allowed.contains(&tool) {
                return Err(McpError::TooManyTools { limit: MAX_TOOLS });
            }
            allowed.insert(tool);
        }
        Ok(Self { allowed })
    }

    /// Whether `name` is in the scope.
    #[must_use]
    pub fn allows(&self, name: &str) -> bool {
        self.allowed.contains(name)
    }

    /// Names in the scope.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.allowed.iter().map(String::as_str)
    }

    /// Number of names in the scope.
    #[must_use]
    pub fn len(&self) -> usize {
        self.allowed.len()
    }

    /// Whether the scope is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.allowed.is_empty()
    }
}

/// Validate a tool name: bounded, no control characters, no path separators.
///
/// # Errors
///
/// Returns [`McpError::InvalidToolName`] when the name is empty, too long or
/// contains a character outside `[A-Za-z0-9_.:-]`.
pub fn validate_tool_name(name: &str) -> Result<(), McpError> {
    if name.is_empty()
        || name.len() > MAX_TOOL_NAME
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    {
        return Err(McpError::InvalidToolName);
    }
    Ok(())
}

/// Enforce JSON nesting-depth and node-count bounds.
///
/// # Errors
///
/// Returns [`McpError::InvalidArguments`] when the value is too deep or has
/// too many nodes.
pub fn validate_json_bounds(value: &Value) -> Result<(), McpError> {
    fn walk(value: &Value, depth: usize, nodes: &mut usize) -> Result<(), McpError> {
        if depth > MAX_JSON_DEPTH {
            return Err(McpError::InvalidArguments {
                reason: "json nesting depth exceeded",
            });
        }
        *nodes = nodes.saturating_add(1);
        if *nodes > MAX_JSON_NODES {
            return Err(McpError::InvalidArguments {
                reason: "json node budget exceeded",
            });
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    walk(item, depth + 1, nodes)?;
                }
            }
            Value::Object(map) => {
                for item in map.values() {
                    walk(item, depth + 1, nodes)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(value, 0, &mut 0)
}

fn truncate_chars(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}
