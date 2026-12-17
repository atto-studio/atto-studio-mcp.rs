# atto-studio-mcp.rs

Model Context Protocol integration for [Atto Studio](https://github.com/atto-studio).

> Status: documentation/bootstrap only. All capabilities and tests below are proposed requirements, not verified implementations. No release or build instructions exist yet.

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
