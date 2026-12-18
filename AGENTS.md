# AGENTS.md — `nsh-ui-sdk`

> Concise Layer-7 contributor guide. Mechanical invariants (formatting, Clippy panic/unsafe lints, crate DAG, TSX DOM/props guardrails, `cargo-deny`, fuzz compilation, and test suites) are enforced by `just check`, `just test-tsx`, and CI.

## Workspace Layout

- **Repo root** is a pure NSH TSX package (`nsh.json`, `src/`). Do not add a root `Cargo.toml` or Node/npm runtime dependencies.
- **Rust workspace** lives under `crates/` (`nsh-ui-behaviors`, `nsh-ui-agent`, `nsh-ui-sdk`, `nsh-agent-mcp`).
- **Fuzz targets** live in standalone `fuzz/` (`ipc_wire`, `confirm_token`).

## Judgment Invariants (Not Enforced by Tools)

1. **TSX / Rust protocol parity**: Changes to `nsh-agent/0.3` semantics or core behaviors must keep TSX (`src/`) and Rust (`crates/nsh-ui-agent`, `crates/nsh-ui-behaviors`) aligned against `spec/agent-protocol.md` and shared golden fixtures in `spec/fixtures/`.
2. **Fail-closed security boundaries**:
   - Preserve separation between two-step intent confirmation (`confirmToken`) and out-of-band host human approval (`approvalId`). Never expose an IPC method to approve an `approvalId`.
   - Preserve `secret` non-interference and `hidden` suppression across `snapshot`, `query`, `act`, `observe`, error messages, and `offPage` retention.
   - Keep `nsh-ui-sdk` as a semantic runtime bridge; do not synthesize OS pointer/keyboard events or capture screenshots.
3. **Unstyled headless primitives**: Headless parts (`parts/*`) own state machines, focus/overlay choreography, ARIA roles, and agent metadata only; visual styling belongs in host apps. Opt-in co-use presentation helpers (such as `AgentPresenceOverlay`) must remain strictly click-through (`PointerEvents::None`, non-focusable) and expose token configuration plus custom render slots so host apps own their visual language.
4. **PR discipline**: Work on a dedicated branch/worktree (never commit directly to `main`), keep PRs small and behavior-tested, and include checked commands, residual risk, and an explicit `Operated runtime:` line in every PR summary.

## Verification

Discover recipes via `just --list`. Standard local gates:

```sh
just check       # fmt-check + arch-check + tsx-guardrails + clippy + test + fuzz-check + deny
just test-tsx    # cd examples/showcase && nsh check && nsh test
```
