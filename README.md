# nsh-ui-sdk

Composable headless UI behaviors, `definePrimitive` / `createParts` composition, headless contract testing, and a semantic runtime Agent Bridge for [Native Shell (NSH)](https://nsh.dev), inspired by [`vercel-labs/ui`](https://github.com/vercel-labs/ui).

## Install

```sh
nsh add github:realmorrisliu/nsh-ui-sdk
```

## Exports

- `nsh-ui-sdk`: `definePrimitive`, `defineFeature`, `createParts`, `usePrimitive`, `createController`, `createChange`, `createCommit`, `selects`, `subscribePart`, `withSource`, `isDismissal`
- `nsh-ui-sdk/behaviors`: `createSelection`, `createRovingFocus`, `createTypeahead`, `createFocusRecovery`, `createPopup`, `createLayerStack`, `defaultLayerStack`, `createReorder`, `computeDragDelta`, `arrayMove`
- `nsh-ui-sdk/agent`: `createAgent`, `AgentScope`, `WithAgent`, `useAgentBinding`, `REDACTED`
- `nsh-ui-sdk/observe`: `observe`
- `nsh-ui-sdk/primitives`: `searchField`, `tabs`, `combobox`, `sortableList`
- `nsh-ui-sdk/testing`: `checkPattern`, `assertPattern`, `checkRovingFocus`, `checkEscapeDismissal`, `checkSelectsIsolation`, `createMockViewRef`, `createKeyEvent`, `createPanEvent`

## Rust Crates (`crates/`) — `v0.9.0`

The repository root stays a pure TSX `nshm` (`nsh.json` only, no root `Cargo.toml`) so TSX users need no Rust toolchain. Native Rust NSH apps can depend on the Cargo workspace under `crates/Cargo.toml`:

- `crates/nsh-ui-agent`: Pure-Rust `nsh-agent/0.3` semantic Agent Bridge (`AgentRegistry`, `ActionContext`, multi-listener RAII `on_settle` -> `SettleGuard`, `offPage`/`reveals`, two-phase HMAC `confirmToken` guardrails, `[redacted]` masking, `0o600` Unix socket `ipc-unix` NDJSON `IpcServer` / `IpcClient` / `IpcSession`, optional `mcp` tool schemas) with zero `nsh-core`/UI dependencies.
- `crates/nsh-ui-behaviors`: Pure-Rust headless UI state machines (`SelectionModel`, `Typeahead`, `Reorder`, `PopupState`/`LayerStack`, `UndoStack`) with zero `nsh-core`/UI dependencies.
- `crates/nsh-ui-nsh`: `nsh-core 0.8.0` integration providing root bootstrap (`use_agent_root`), fail-closed IPC helpers (`fail_closed_confirm_policy`, `dispatch_ipc_request`), **10 composable Headless Parts** (`use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`, `use_list_parts`, `use_input_parts` including `bind_text_input`, `use_button_parts`, `use_disclosure_parts`, `use_combobox_parts`, `use_status_parts`), ambient lookup (`use_part`, `use_part_in`) with lazy scope flushing, declarative `offPage` child mounting (`use_revealed_scope` / `use_revealed_scope_unit`), and bespoke domain control escape hatch (`register_control`). Legacy `inline.rs` helpers (`use_agent_select`, `use_agent_toggle`, `use_agent_status`, etc.) are deprecated in `0.9.0` in favor of `use_*_parts`.
- `crates/nsh-agent-mcp`: Auto-reconnecting MCP stdio-to-Unix-socket server (`nsh_snapshot`, `nsh_query`, `nsh_act`) for `nsh-agent/0.3` desktop and mobile apps.

```sh
cargo test --manifest-path crates/Cargo.toml --all-features
```

## Specs & Notes

- [`spec/agent-protocol.md`](spec/agent-protocol.md) & [`spec/fixtures/`](spec/fixtures/): Unified `nsh-agent/0.3` protocol contract and shared TSX/Rust golden fixtures.
- [`docs/upstream-gaps.md`](docs/upstream-gaps.md): Concrete `nsh 0.7.2` platform findings (TSX vs Rust `nsh-core 0.7.2`).
- [`docs/dogfood-report.md`](docs/dogfood-report.md): Project M3 (`apps/m3-nsh`) dogfooding summary and folded-back API improvements.

## License

Apache-2.0
