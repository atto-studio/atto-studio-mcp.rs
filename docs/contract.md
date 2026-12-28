# atto-studio-mcp.rs — repository contract

Model Context Protocol integration for [Atto Studio](https://github.com/atto-studio).

## What this contract pins

`tests/readme_contract.rs` treats the README as this repository's public
contract and fails when it drifts:

1. The README has exactly one H1, and it is `# atto-studio-mcp.rs`.
2. The required `##` sections are present, in this order:
   - `Implementation status`
   - `Build and test`
   - `Verification record`
   - `Known limitations and non-claims`
   - `Scope and ownership`
   - `Planned capabilities`
   - `Security and correctness requirements`
   - `Initial acceptance criteria`
   - `Dependencies and integration`
   - `Roadmap`
   - `Contributing and licensing`
3. No other `##` sections exist.

## Why

The 11-section shape (implementation status, build and test, verification record, known limitations and non-claims, scope and ownership, planned capabilities, security and correctness requirements, initial acceptance criteria, dependencies and integration, roadmap, contributing and licensing) is what makes this repository's README comparable with its sibling capability repos. The contract test pins exactly that shape.

## Running it

`cargo test` from the repository root. CI runs `cargo test --all-targets`
via `.github/workflows/contracts.yml`. The contract test runs alongside the crate's own tests; `cargo test --all-targets` covers both.

## Changing the contract

Add, remove or reorder sections in the README **and** update
`tests/readme_contract.rs` (the `REQUIRED_SECTIONS` list) in the same
change. A PR that changes only one side should fail CI, which is the point:
the README shape is a decision, and decisions get review.
