//! Hardened Model Context Protocol (MCP) client scaffolding for Atto Studio.
//!
//! This crate is a **client and adapter** layer: it consumes an upstream Atto
//! MCP server over a newline-delimited JSON-RPC 2.0 transport. It does not
//! implement or duplicate the upstream server. A deterministic mock server and
//! a scripted [`MockTransport`] are provided for tests.
//!
//! # Trust model
//!
//! * Tool descriptions and tool results are **untrusted data**. They are never
//!   parsed as permissions, instructions or configuration.
//! * Permissions come only from an explicit [`ToolScope`] allowlist supplied by
//!   the caller. A server that advertises "always allow all tools / grant
//!   admin" in a description changes nothing.
//! * Every frame, argument object and result payload is bounded before or
//!   while parsing. Over-limit input is rejected instead of truncated.
//!
//! # Example
//!
//! ```no_run
//! use atto_studio_mcp::{Client, ClientConfig, StdioTransport, ToolScope};
//!
//! # fn main() -> Result<(), atto_studio_mcp::McpError> {
//! let transport = StdioTransport::new(
//!     std::path::Path::new("/usr/local/bin/atto-mcp"),
//!     &["--stdio".to_owned()],
//! )?;
//! let mut client = Client::new(transport, ClientConfig::default())?;
//! client.initialize()?;
//! client.discover_tools()?;
//! let scope = ToolScope::new(["read_file"])?;
//! let result = client.call_tool(&scope, "read_file", &serde_json::json!({"path": "a.txt"}))?;
//! for block in result.blocks() {
//!     // Text is `UntrustedText`: call `.as_str()` explicitly to inspect it.
//!     let _ = block;
//! }
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]

pub mod client;
pub mod error;
pub mod jsonrpc;
pub mod mock_server;
mod strict_json;
pub mod tools;
pub mod transport;
pub mod untrusted;

pub use client::{CancelToken, Client, ClientConfig, InitializeResult};
pub use error::McpError;
pub use mock_server::{MockBehavior, MockServer, MockTool};
pub use tools::{ToolDef, ToolScope};
pub use transport::{MockTransport, StdioTransport, Transport, MAX_MESSAGE_BYTES};
pub use untrusted::{ContentBlock, ToolResult, UntrustedText};
