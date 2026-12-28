# atto-studio-mcp.rs

Model Context Protocol integration for [Atto Studio](https://github.com/atto-studio).

> Status: local hardened scaffold of a Model Context Protocol client adapter, verified with a scripted mock transport and mock server. Nothing is published; Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.

## Implementation status

- Client/adapter for newline-delimited JSON-RPC 2.0 MCP messages with an argv-only stdio transport and deterministic scripted mock transport.
- Tool descriptions and results are handled as untrusted data and never parsed as permissions or configuration.
- Explicit caller-supplied `ToolScope` allowlist authorizes invocation; advertised server text cannot expand it.
- Bounded frames, argument objects and result payloads; over-limit input is rejected.

## Build and test

Use a current stable Rust toolchain (verified with rustc/cargo 1.98.0):

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

## Verification record

- Date: 2026-12-20
- Platform: macOS 26.6.2 arm64 (Apple Silicon)
- Toolchain: rustc 1.98.0 (88d9e12ae 2026-08-18), cargo 1.98.0 (797e8a9bc 2026-08-05)
- Implementation revision: `e6b53e568716f2558fe312e3bff83c061e882037` (this README status update is the following documentation-only commit)
- Source audit: no `LICENSE` file added (licensing pending); `#![forbid(unsafe_code)]`; crate lints deny `clippy::all` and `missing_docs`; shell-interpolation greps clean; `src` has no `unwrap`/`expect` (test code uses `expect` only in tests).
- Evidence labels: `VERIFIED` = command executed locally with the stated outcome; `FAILED` = executed and failed (none at final verification); `NOT_EXECUTED` = not run or not available.

| Check | Outcome |
| --- | --- |
| Formatting: `cargo fmt --all -- --check` | VERIFIED (pass) |
| Lints: `cargo clippy --all-targets --all-features -- -D warnings` | VERIFIED (pass) |
| Tests: `cargo test --all-targets --all-features` | VERIFIED (19 passed, 0 failed) |
| GitHub Actions CI on `ubuntu-latest` | VERIFIED (run 50699892435 passed for revision `5a168635aa196121a73a50f70b247a5047d89680`) |
| Windows builds/tests | NOT_EXECUTED (no Windows runner configured) |

## Known limitations and non-claims

- This crate does not implement an MCP server and does not duplicate upstream server behavior.
- No real external MCP server, stdio subprocess or network endpoint has been exercised; live interoperability is NOT_EXECUTED.
- Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.


## Scope and ownership

Studio client/adapters consume upstream Atto MCP server; do not duplicate it.

## Planned capabilities

- Discovery, schema validation, transport negotiation and cancellation.
- Scoped invocation and untrusted result handling.

## Security and correctness requirements

Tool descriptions cannot grant permissions; validate endpoints and arguments; redact credentials. Fail closed on invalid input or missing authorization. Record actionable errors without secrets.

## Initial acceptance criteria

Mock server discovery/invocation; deny unauthorized calls and reject malformed results. Record exact source revisions, commands, platform and actual outcomes; distinguish VERIFIED, FAILED and NOT_EXECUTED.

## Dependencies and integration

- [Desktop IDE](https://github.com/atto-studio/atto-studio.rs)
- [Harness](https://github.com/atto-studio/atto-harness.rs)
- [Agent runtime](https://github.com/atto-studio/atto-agent.rs)
- [Internal protocol](https://github.com/atto-studio/atto-studio-protocol.rs)
- [Atto language and tooling](https://github.com/atto-lang): canonical syntax and upstream compiler services.

Links identify integration boundaries, not released dependencies. Pin compatible revisions once interfaces exist.

## Roadmap

1. Define architecture, interfaces and threat model.
2. Create minimal buildable scaffolding and deterministic fixtures.
3. Implement acceptance criteria and negative tests.
4. Qualify applicable macOS, Linux and Windows targets, including ARM64 and x86-64, before claiming support.

## Contributing and licensing

Use focused pull requests with reproducible evidence. Do not commit secrets or private source. Report suspected vulnerabilities privately to maintainers rather than publishing exploit details. License selection and a dedicated disclosure channel remain pending; public visibility is not a license grant.
