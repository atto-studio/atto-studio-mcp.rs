//! Additive contract tests: boundaries and negative cases not covered by
//! `tests/mcp.rs`. Public API only.

use atto_studio_mcp::client::SUPPORTED_VERSIONS;
use atto_studio_mcp::jsonrpc::{
    encode_error_response, encode_notification, encode_request, encode_result_response,
    parse_inbound, parse_notification_frame, parse_request_frame, Inbound, ResponseOutcome,
};
use atto_studio_mcp::tools::{validate_json_bounds, validate_tool_name};
use atto_studio_mcp::transport::{validate_endpoint, Transport, MAX_ARGS, MAX_ARG_BYTES};
use atto_studio_mcp::untrusted::{parse_tool_result, ContentBlock, ToolResult, UntrustedText};
use atto_studio_mcp::{
    CancelToken, Client, ClientConfig, McpError, MockServer, MockTool, MockTransport,
    StdioTransport, ToolDef, ToolScope, MAX_MESSAGE_BYTES,
};
use serde_json::json;

fn config() -> ClientConfig {
    ClientConfig::default()
}

/// An absolute program path that exists on the host platform.
fn absolute_program() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        std::path::PathBuf::from(r"C:\Windows\System32\cmd.exe")
    }
    #[cfg(not(windows))]
    {
        std::path::PathBuf::from("/bin/true")
    }
}

/// An absolute program path that does not exist on the host platform.
fn missing_program() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        std::path::PathBuf::from(r"C:\definitely\not\a\real\program.exe")
    }
    #[cfg(not(windows))]
    {
        std::path::PathBuf::from("/definitely/not/a/real/program")
    }
}

fn initialized_client(tools: Vec<MockTool>) -> Client<MockServer> {
    let mut client = Client::new(MockServer::new(tools), config()).expect("client");
    client.initialize().expect("initialize");
    client.discover_tools().expect("discover");
    client
}

#[test]
fn jsonrpc_inbound_classification_and_sanitization() {
    // Notification and server-request frames.
    assert_eq!(
        parse_inbound(r#"{"jsonrpc":"2.0","method":"notifications/message"}"#).expect("notif"),
        Inbound::Notification {
            method: "notifications/message".to_owned()
        }
    );
    assert_eq!(
        parse_inbound(r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#).expect("request"),
        Inbound::ServerRequest {
            id: 7,
            method: "ping".to_owned()
        }
    );
    // Error responses are sanitized: control characters become '?'.
    match parse_inbound(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-1,"message":"bad\nnews"}}"#)
        .expect("error response")
    {
        Inbound::Response {
            outcome: ResponseOutcome::Error { code, message },
            ..
        } => {
            assert_eq!(code, -1);
            assert_eq!(message, "bad?news");
        }
        other => panic!("expected error response, got {other:?}"),
    }
    // Both result and error, or neither, is a protocol violation.
    for raw in [
        r#"{"jsonrpc":"2.0","id":1,"result":{},"error":{"code":1,"message":"x"}}"#,
        r#"{"jsonrpc":"2.0","id":1}"#,
        r#"{"jsonrpc":"2.0"}"#,
        r#"{"jsonrpc":"1.0","id":1,"result":{}}"#,
        r#"{"id":1,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":"1","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":-1,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":1.5,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":"x","message":"m"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":"nope"}"#,
        r#"[]"#,
        r#"{"jsonrpc":"2.0","id":1,"method":""}"#,
    ] {
        assert_eq!(
            parse_inbound(raw).expect_err("protocol violation").code(),
            "protocol",
            "{raw}"
        );
    }
    // Method names are bounded at 128 bytes.
    let long_method = "m".repeat(129);
    assert_eq!(
        parse_inbound(&format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"{long_method}"}}"#
        ))
        .expect_err("long method")
        .code(),
        "protocol"
    );
    // Request / notification frame parsers reject the wrong shape.
    assert_eq!(
        parse_request_frame(r#"{"jsonrpc":"2.0","id":1,"method":"ping","result":{}}"#)
            .expect_err("request with result")
            .code(),
        "protocol"
    );
    assert_eq!(
        parse_notification_frame(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
            .expect_err("notification with id")
            .code(),
        "protocol"
    );
    // A null id is not an id for notification purposes.
    let (method, params) =
        parse_notification_frame(r#"{"jsonrpc":"2.0","id":null,"method":"ping","params":{"a":1}}"#)
            .expect("null-id notification");
    assert_eq!(method, "ping");
    assert_eq!(params, Some(json!({"a": 1})));
}

#[test]
fn jsonrpc_encoding_round_trips_and_enforces_size() {
    let request = encode_request(3, "tools/list", Some(&json!({}))).expect("encode request");
    let parsed = parse_request_frame(&request).expect("parse request");
    assert_eq!(parsed.id, 3);
    assert_eq!(parsed.method, "tools/list");
    assert_eq!(parsed.params, Some(json!({})));
    let bare = encode_request(1, "ping", None).expect("bare request");
    assert!(!bare.contains("params"));
    let notification = encode_notification("notifications/initialized", None).expect("notif");
    assert_eq!(
        parse_notification_frame(&notification)
            .expect("parse notif")
            .0,
        "notifications/initialized"
    );
    let result = encode_result_response(9, &json!({"ok": true})).expect("result");
    assert!(result.contains("\"result\""));
    let error = encode_error_response(9, -32601, "method not found").expect("error");
    assert!(error.contains("\"code\":-32601"));
    // Oversized payloads are refused, not truncated.
    let huge = json!({"text": "x".repeat(MAX_MESSAGE_BYTES)});
    assert_eq!(
        encode_request(1, "tools/call", Some(&huge))
            .expect_err("oversized")
            .code(),
        "message_too_large"
    );
    assert_eq!(
        encode_result_response(1, &huge)
            .expect_err("oversized result")
            .code(),
        "message_too_large"
    );
}

#[test]
fn tool_name_and_json_bounds_boundaries() {
    validate_tool_name(&"a".repeat(64)).expect("64-char name");
    assert_eq!(
        validate_tool_name(&"a".repeat(65))
            .expect_err("65-char name")
            .code(),
        "invalid_tool_name"
    );
    for bad in ["", "a/b", "a\\b", "a b", "é", "a\tb"] {
        assert_eq!(
            validate_tool_name(bad).expect_err("bad name").code(),
            "invalid_tool_name",
            "{bad:?}"
        );
    }
    validate_tool_name("a.b:c-d_e").expect("punctuation allowed");

    // Node budget: root + 4095 scalars = 4096 nodes (ok); one more fails.
    let at_limit = json!(vec![0; 4095]);
    validate_json_bounds(&at_limit).expect("4096 nodes");
    let over_limit = json!(vec![0; 4096]);
    assert_eq!(
        validate_json_bounds(&over_limit)
            .expect_err("4097 nodes")
            .code(),
        "invalid_arguments"
    );
    // Depth: 16 nested arrays around a scalar is within the budget.
    let mut deep = json!(0);
    for _ in 0..16 {
        deep = json!([deep]);
    }
    validate_json_bounds(&deep).expect("depth 16");
    let mut too_deep = json!(0);
    for _ in 0..17 {
        too_deep = json!([too_deep]);
    }
    assert_eq!(
        validate_json_bounds(&too_deep)
            .expect_err("depth 17")
            .code(),
        "invalid_arguments"
    );
}

#[test]
fn tool_def_and_scope_boundaries() {
    // Schema without a `type` member is accepted; a non-object type is not.
    ToolDef::new("ok", "desc", json!({})).expect("typeless schema");
    assert_eq!(
        ToolDef::new("bad", "desc", json!({"type": "string"}))
            .expect_err("string schema")
            .code(),
        "invalid_tool_schema"
    );
    assert_eq!(
        ToolDef::new("bad", "desc", json!("not an object"))
            .expect_err("non-object schema")
            .code(),
        "invalid_tool_schema"
    );
    // Descriptions are truncated on a char boundary, never split a UTF-8 char.
    let tool = ToolDef::new("ok", "é".repeat(5000), json!({"type": "object"})).expect("tool");
    assert!(tool.description().len() <= 8192);
    assert!(tool.description().chars().all(|c| c == 'é'));

    // Scope deduplicates, sorts, and allows exactly MAX_TOOLS distinct names.
    let scope = ToolScope::new(["b", "a", "b"]).expect("dedup scope");
    assert_eq!(scope.len(), 2);
    assert!(!scope.is_empty());
    assert_eq!(scope.names().collect::<Vec<_>>(), vec!["a", "b"]);
    assert!(scope.allows("a") && !scope.allows("c"));
    let many: Vec<String> = (0..256).map(|i| format!("tool-{i}")).collect();
    let scope = ToolScope::new(many.clone()).expect("256 names");
    assert_eq!(scope.len(), 256);
    // A duplicate of an existing name at the limit is still accepted.
    let mut with_dup = many.clone();
    with_dup.push("tool-0".to_owned());
    ToolScope::new(with_dup).expect("duplicate at limit");
    let mut over = many;
    over.push("tool-256".to_owned());
    assert_eq!(
        ToolScope::new(over).expect_err("257 distinct").code(),
        "too_many_tools"
    );
    assert!(ToolScope::default().is_empty());
}

#[test]
fn parse_tool_result_handles_all_block_kinds_and_limits() {
    // Empty content is a valid, non-error result.
    let result = parse_tool_result(&json!({"content": []}), 1024, 4).expect("empty");
    assert!(result.blocks().is_empty());
    assert!(!result.is_error());
    assert_eq!(result.text(), "");
    // isError is preserved; resource blocks are not text.
    let result = parse_tool_result(
        &json!({"content": [
            {"type": "text", "text": "hello"},
            {"type": "resource", "resource": {"uri": "file:///a.txt", "text": "inline"}},
            {"type": "image", "data": "abc"}
        ], "isError": true}),
        1024,
        4,
    )
    .expect("mixed");
    assert!(result.is_error());
    assert_eq!(result.blocks().len(), 3);
    assert_eq!(result.text(), "hello");
    assert!(result.blocks()[1].as_text().is_none());
    assert!(result.blocks()[2].as_text().is_none());
    // Unknown block kinds are retained as opaque, sanitized data.
    match &result.blocks()[2] {
        ContentBlock::Other { kind, .. } => assert_eq!(kind, "image"),
        other => panic!("expected Other, got {other:?}"),
    }
    // Malformed shapes fail closed.
    for bad in [
        json!("not an object"),
        json!({}),
        json!({"content": "nope"}),
        json!({"content": [42]}),
        json!({"content": [{"text": "x"}]}),
        json!({"content": [{"type": "text"}]}),
        json!({"content": [{"type": "resource", "resource": {}}]}),
    ] {
        assert_eq!(
            parse_tool_result(&bad, 1024, 4)
                .expect_err("malformed result")
                .code(),
            "invalid_result",
            "{bad:?}"
        );
    }
    // Byte budget is cumulative across blocks; exactly at the limit is ok.
    parse_tool_result(
        &json!({"content": [{"type": "text", "text": "12345"}]}),
        5,
        4,
    )
    .expect("exactly at byte limit");
    assert_eq!(
        parse_tool_result(
            &json!({"content": [
                {"type": "text", "text": "123"},
                {"type": "text", "text": "456"}
            ]}),
            5,
            4
        )
        .expect_err("cumulative over limit")
        .code(),
        "result_too_large"
    );
    // Block-count limit is enforced.
    assert_eq!(
        parse_tool_result(
            &json!({"content": [
                {"type": "text", "text": "a"},
                {"type": "text", "text": "b"}
            ]}),
            1024,
            1
        )
        .expect_err("too many blocks")
        .code(),
        "result_too_large"
    );
}

#[test]
fn client_config_validation_and_cancel_token_sharing() {
    config().validate().expect("default config");
    assert_eq!(SUPPORTED_VERSIONS, &["2025-06-18", "2024-11-05"]);
    // Client does not implement Debug, so match instead of expect_err.
    let assert_invalid =
        |bad: ClientConfig, label: &str| match Client::new(MockTransport::default(), bad) {
            Ok(_) => panic!("{label} must be rejected"),
            Err(error) => assert_eq!(error.code(), "invalid_endpoint", "{label}"),
        };
    let mut bad = config();
    bad.max_tools = 0;
    assert_invalid(bad, "zero max_tools");
    let mut bad = config();
    bad.max_tools = 257;
    assert_invalid(bad, "max_tools over");
    let mut bad = config();
    bad.request_timeout_ms = 0;
    assert_invalid(bad, "zero timeout");
    let mut bad = config();
    bad.poll_interval_ms = 0;
    assert_invalid(bad, "zero poll");
    let mut bad = config();
    bad.protocol_version = "1999-01-01".to_owned();
    assert_invalid(bad, "unsupported requested");
    let mut bad = config();
    bad.supported_versions.clear();
    assert_invalid(bad, "no supported");

    // CancelToken clones share the same cancellation state.
    let token = CancelToken::new();
    assert!(!token.is_cancelled());
    let clone = token.clone();
    token.cancel();
    token.cancel();
    assert!(clone.is_cancelled());
}

#[test]
fn client_preconditions_duplicate_ids_and_closed_transport() {
    // Calls before initialize fail closed without touching the transport.
    let mut client =
        Client::new(MockServer::new(vec![MockTool::echo("echo")]), config()).expect("client");
    let scope = ToolScope::new(["echo"]).expect("scope");
    assert_eq!(
        client
            .call_tool(&scope, "echo", &json!({}))
            .expect_err("pre-init")
            .code(),
        "not_initialized"
    );
    assert!(client.transport().calls().is_empty());

    // An empty scripted transport reports Closed on initialize.
    let mut client = Client::new(MockTransport::default(), config()).expect("client");
    assert_eq!(client.initialize().expect_err("closed").code(), "closed");

    // A duplicate response id (already completed) is rejected distinctly.
    let mut transport = MockTransport::default();
    transport.push_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"s","version":"1"}}}"#,
    );
    transport.push_line(
        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo","description":"","inputSchema":{"type":"object"}}]}}"#,
    );
    transport.push_line(r#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#);
    let mut client = Client::new(transport, config()).expect("client");
    client.initialize().expect("init");
    client.discover_tools().expect("discover");
    let scope = ToolScope::new(["echo"]).expect("scope");
    assert_eq!(
        client
            .call_tool(&scope, "echo", &json!({}))
            .expect_err("duplicate id")
            .code(),
        "duplicate_response_id"
    );

    // Inbound notifications are skipped while waiting for a response.
    let mut transport = MockTransport::default();
    transport.push_line(r#"{"jsonrpc":"2.0","method":"notifications/progress"}"#);
    transport.push_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{}}}"#,
    );
    let mut client = Client::new(transport, config()).expect("client");
    let initialized = client.initialize().expect("init with notification");
    assert_eq!(initialized.protocol_version, "2024-11-05");
    assert_eq!(initialized.server_name, "");
    assert_eq!(initialized.capabilities, json!({}));
}

#[test]
fn client_discovery_and_initialize_shape_errors() {
    // Initialize result without a protocol version.
    let mut transport = MockTransport::default();
    transport.push_line(r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}"#);
    let mut client = Client::new(transport, config()).expect("client");
    assert_eq!(
        client.initialize().expect_err("no version").code(),
        "invalid_result"
    );
    // Initialize result that is not an object.
    let mut transport = MockTransport::default();
    transport.push_line(r#"{"jsonrpc":"2.0","id":1,"result":[]}"#);
    let mut client = Client::new(transport, config()).expect("client");
    assert_eq!(
        client.initialize().expect_err("array result").code(),
        "invalid_result"
    );

    // tools/list without a tools array, and with a non-object entry.
    let mut transport = MockTransport::default();
    transport.push_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    transport.push_line(r#"{"jsonrpc":"2.0","id":2,"result":{}}"#);
    let mut client = Client::new(transport, config()).expect("client");
    client.initialize().expect("init");
    assert_eq!(
        client.discover_tools().expect_err("no tools").code(),
        "invalid_result"
    );

    let mut transport = MockTransport::default();
    transport.push_line(
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    transport.push_line(r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[42]}}"#);
    let mut client = Client::new(transport, config()).expect("client");
    client.initialize().expect("init");
    assert_eq!(
        client.discover_tools().expect_err("bad entry").code(),
        "invalid_tool_schema"
    );

    // An empty tools list is valid; a tool without inputSchema is not.
    let client = initialized_client(Vec::new());
    assert!(client.tools().is_empty());
    let mut client = Client::new(
        MockServer::new(vec![
            MockTool::echo("x").with_schema(json!({"type": "object"}))
        ]),
        config(),
    )
    .expect("client");
    client.initialize().expect("init");
    assert_eq!(client.discover_tools().expect("discover").len(), 1);
}

#[test]
fn client_cancel_request_and_uninitialised_cancelled_call() {
    let mut client = initialized_client(vec![MockTool::echo("echo")]);
    client.cancel_request(42).expect("cancel request");
    // MockServer records notification methods, not raw frames.
    assert!(client
        .transport()
        .notifications()
        .iter()
        .any(|method| method == "notifications/cancelled"));
    // A non-cancelled token lets the call proceed.
    let scope = ToolScope::new(["echo"]).expect("scope");
    let token = CancelToken::new();
    let result = client
        .call_tool_with_cancel(&scope, "echo", &json!({}), &token)
        .expect("call with live token");
    assert!(!result.is_error());
}

#[test]
fn error_sanitization_and_mock_transport_boundaries() {
    // Server errors truncate at 512 bytes and replace control characters.
    let error = McpError::server(-32000, &format!("bad\n{}", "x".repeat(600)));
    match &error {
        McpError::ServerError { message, .. } => {
            assert!(message.len() <= 512);
            assert!(message.starts_with("bad?"));
        }
        other => panic!("expected server error, got {other:?}"),
    }
    let transport_error = McpError::transport("oops\r\nsecret");
    assert!(transport_error.to_string().contains("oops?"));
    assert_eq!(McpError::Closed.code(), "closed");
    assert_eq!(McpError::IdExhausted.code(), "id_exhausted");
    assert_eq!(McpError::TransportTimeout.code(), "transport_timeout");

    // MockTransport: oversized outbound frames are refused; queued errors
    // propagate; last_request on an empty transport is Closed.
    let mut transport = MockTransport::default();
    assert_eq!(
        transport.last_request().expect_err("no frames").code(),
        "closed"
    );
    assert_eq!(
        transport
            .send_line(&"x".repeat(MAX_MESSAGE_BYTES + 1))
            .expect_err("oversized send")
            .code(),
        "message_too_large"
    );
    transport.push_error(McpError::Closed);
    assert_eq!(
        transport.recv_line().expect_err("queued error").code(),
        "closed"
    );
    assert_eq!(transport.queued(), 0);

    // UntrustedText: Debug hides the payload, Display shows it, len is bytes.
    let text = UntrustedText::new("héllo");
    assert_eq!(text.len(), "héllo".len());
    assert!(!text.is_empty());
    assert_eq!(text.to_string(), "héllo");
    assert_eq!(format!("{text:?}"), "UntrustedText(6 bytes)");
    assert!(UntrustedText::new("").is_empty());

    // ToolResult::text joins only text blocks, in order.
    let result = ToolResult::new(
        vec![
            ContentBlock::Text(UntrustedText::new("one")),
            ContentBlock::Resource {
                uri: UntrustedText::new("file:///x"),
                text: None,
            },
            ContentBlock::Text(UntrustedText::new("two")),
        ],
        false,
    );
    assert_eq!(result.text(), "one\ntwo");
}

#[test]
fn endpoint_validation_boundaries_and_spawn_failure() {
    validate_endpoint(&absolute_program(), &[]).expect("empty args ok");
    validate_endpoint(&absolute_program(), &vec!["x".to_owned(); MAX_ARGS]).expect("64 args ok");
    assert_eq!(
        validate_endpoint(&absolute_program(), &vec!["x".to_owned(); MAX_ARGS + 1])
            .expect_err("65 args")
            .code(),
        "invalid_endpoint"
    );
    validate_endpoint(&absolute_program(), &["x".repeat(MAX_ARG_BYTES)]).expect("4096-byte arg ok");
    assert_eq!(
        validate_endpoint(&absolute_program(), &["x".repeat(MAX_ARG_BYTES + 1)],)
            .expect_err("4097-byte arg")
            .code(),
        "invalid_endpoint"
    );
    assert_eq!(
        validate_endpoint(std::path::Path::new(""), &[])
            .expect_err("empty program")
            .code(),
        "invalid_endpoint"
    );
    // Spawning a nonexistent absolute program is a transport error, not a panic.
    assert_eq!(
        StdioTransport::new(&missing_program(), &[])
            .expect_err("spawn failure")
            .code(),
        "transport"
    );
}
