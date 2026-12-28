# Additive notes — atto-studio-mcp

Date: 2026-12-20. Branch: `additive-tests-docs-2026-12-20`.

## What was added

- `tests/additive_contracts.rs` — new integration tests using only the public
  API, covering cases not exercised by `tests/mcp.rs`:
  - JSON-RPC inbound classification (notifications, server requests,
    sanitized error messages) and rejection of both/neither result+error,
    wrong/missing version, non-integer ids, and over-long methods;
    request/notification frame parsers; encoding round-trips and the
    `MAX_MESSAGE_BYTES` refusal.
  - Tool-name and JSON depth/node boundaries (64/65 chars, 4096/4097 nodes,
    depth 16/17).
  - `ToolDef` schema-type rejection and char-boundary description
    truncation; `ToolScope` deduplication, sorting, and the 256/257 limit
    (including a duplicate at the limit).
  - `parse_tool_result` for empty content, `isError`, resource and opaque
    blocks, malformed shapes, cumulative byte limits, and block-count limits.
  - `ClientConfig` validation for every limit/timeout/version rule;
    `CancelToken` clone sharing.
  - Client preconditions, `Closed` on an empty transport, duplicate response
    ids, inbound notifications skipped during a request, initialize and
    `tools/list` shape errors, and `cancel_request` notifications.
  - Error sanitization/truncation, `MockTransport` boundaries, `UntrustedText`
    and `ToolResult::text` behaviour, endpoint length/count boundaries, and
    spawn failure for a nonexistent absolute program.

No existing file was modified and no dependency was added.

## Atto fixture

Skipped: this crate has no `fixtures/` directory and no `.atto` inputs in its
public API (it speaks JSON-RPC to an upstream MCP server, not Atto source).
The integration crate, which owns the `.atto` fixtures, gained the new
fixture instead.

## Remaining gaps

- Windows builds/tests are **NOT_EXECUTED** (no Windows runner configured);
  only macOS/Linux evidence exists.
- Licensing is pending: there is no `LICENSE` file and public visibility is
  not a license grant.
- `publish = false` in `Cargo.toml`: the crate is not published to crates.io.
- No real external MCP server, stdio subprocess, or network endpoint has
  been exercised; live interoperability is **NOT_EXECUTED**. Tests use only
  the scripted `MockTransport` and in-process `MockServer`.

## Future work

1. Exercise a real stdio MCP server subprocess end-to-end (handshake,
   discovery, scoped call) and record the outcome instead of relying only on
   mocks.
2. Add a Windows CI runner and qualify the stdio transport there before
   claiming Windows support.
3. Add timeout/cancellation coverage against a slow scripted server so the
   deadline path is tested with real elapsed time, not only pre-cancelled
   tokens.
