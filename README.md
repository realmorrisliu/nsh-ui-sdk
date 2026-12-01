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

## Rust Crates (`crates/`)

The repository root stays a pure TSX `nshm` (`nsh.json` only, no root `Cargo.toml`) so TSX users need no Rust toolchain. Native Rust NSH apps can depend on the Cargo workspace under `crates/Cargo.toml`:

- `crates/nsh-ui-agent`: Pure-Rust `nsh-agent/0.2` semantic Agent Bridge (`AgentRegistry`, `ActionContext`, RAII `RegistrationGuard`, `offPage`/`reveals`, guardrails, `0o600` Unix socket `ipc-unix` NDJSON `IpcServer` / `IpcClient` / reusable `IpcSession`, optional `mcp` tool schemas) with zero `nsh-core`/UI dependencies.
- `crates/nsh-ui-behaviors`: Pure-Rust headless UI state machines (`SelectionModel`, `Typeahead`, `Reorder`, `PopupState`/`LayerStack`, `UndoStack`) with zero `nsh-core`/UI dependencies.
- `crates/nsh-ui-nsh`: `nsh-core 0.7.2` integration providing ambient `AgentRegistry` / nested `AgentScope` (`provide_agent_registry`, `with_agent_scope`, `provide_agent_scope`), `Owner`-bound `register_control` / `register_signal_control` / `register_mapped_signal_control` (`MappedSignalControl` for non-serde domain enums & custom store setters), and `watch_order`-backed `RovingFocus`.

```sh
cargo test --manifest-path crates/Cargo.toml --all-features
```

## Specs & Notes

- [`spec/agent-protocol.md`](spec/agent-protocol.md) & [`spec/fixtures/`](spec/fixtures/): Unified `nsh-agent/0.2` protocol contract and shared TSX/Rust golden fixtures.
- [`docs/upstream-gaps.md`](docs/upstream-gaps.md): Concrete `nsh 0.7.2` platform findings (TSX vs Rust `nsh-core 0.7.2`).
- [`docs/dogfood-report.md`](docs/dogfood-report.md): Project M3 (`apps/m3-nsh`) dogfooding summary and folded-back API improvements.

## License

Apache-2.0
