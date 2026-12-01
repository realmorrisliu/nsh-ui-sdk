<!-- Draft reply for longbridge/nsh Discussion #3236 — FOR USER REVIEW BEFORE POSTING -->

# Draft Reply — `longbridge/nsh` Discussion #3236

Quick update on the headless UI + semantic agent-bridge exploration we've been building against `nsh 0.7.2` (`nsh-ui-sdk` v0.2.0):

### What we built and validated

We kept the repository root as a pure TSX `nshm` (`nsh.json` only, zero DOM globals, no Rust toolchain required for TSX apps) while validating the same design across both NSH runtimes:

1. **TSX `nshm` SDK (`nsh-ui-sdk` v0.2.0)**
   - Headless primitive composition (`definePrimitive`, `defineFeature`, `createParts`, O(1) `selects` part subscriptions, `PropSpec.from` parent-slot inheritance, `nsh-ui-sdk/testing` contract checks).
   - Composable behaviors (`createSelection`, `createRovingFocus`, `createTypeahead`, `createFocusRecovery`, `createPopup` + shared nested `LayerStack`, `createReorder` with pan gesture support).
   - Semantic runtime Agent Bridge (`nsh-agent/0.2`): `snapshot()`, `query()` (with 25-item cap + uncapped `within` search), `act()` (action synonyms, `offPage`/`reveals` retention + auto-expansion + ref reclamation, post-action settle verification, `secret` redaction, `hidden`, `closed`, and fail-closed `confirm` guardrails), and `observe()`.

2. **Dual-stack Rust crates (`crates/` on `nsh-core 0.7.2`) + real app dogfooding**
   - `nsh-ui-agent` (pure Rust `nsh-agent/0.2` registry + `0o600` Unix domain socket NDJSON `IpcServer` / `IpcClient` / `IpcSession` + optional MCP tool schemas), `nsh-ui-behaviors`, and `nsh-ui-nsh` (`Owner`-bound control registration, `SignalControl` / `MappedSignalControl`, and `watch_order`-backed `RovingFocus`).
   - Both TSX and Rust run against the same frozen `spec/agent-protocol.md` contract and shared golden JSON test fixtures (`spec/fixtures/*.json`).
   - Dogfooded the Rust crates inside a real `nsh-core 0.7.2` desktop app (22 semantic controls across 5 `AgentScope` sections multiplexed onto an existing `0o600` control Unix socket, with `confirm`-gated fail-closed governance actions and `.secret(true)` API key redaction). That dogfood pass directly surfaced and resolved real integration ergonomics (`MappedSignalControl` for non-serde domain enums + custom store setters, `ActionContext`, reusable `IpcSession` with streaming timeout survival, and `ref` → `label` → `id` target resolution parity).

### Concrete upstream gaps observed in `nsh 0.7.2`

Comparing our TSX implementation side-by-side with `nsh-core 0.7.2` in Rust highlighted two small platform primitives that would remove the main workarounds cleanly:

1. **Exposing `watch_order` to TSX**
   - In Rust, `nsh_core::element::watch_order` works great — our Rust `RovingFocus` uses it directly to keep items sorted in real shadow-tree order across nested groups and dynamic keyed reorders.
   - In TSX (QuickJS), `watch_order` isn't exposed yet, so JS/TSX roving focus has to fall back to mount order + explicit `order` props. Exposing a `ViewRef[]` order subscription to TSX would close this gap completely.

2. **Focus-owner introspection on `ViewRef` / `ElementRef`**
   - Both TSX and Rust have `.focus()` / `.blur()` and `onFocus` / `onBlur` events, but neither exposes a synchronous `isFocused()` (or `hasFocusWithin()`) query. That makes unmount-time focus recovery (e.g. clearing a search field or deleting a focused row) rely on manual `noteFocus` tracking rather than querying actual focus ownership.

(Two lower-priority nice-to-haves we worked around cleanly in userland: a shared overlay layer order for nested `<Overlay>` Escape/outside-press dismissal, and an optional controlled host IPC hook if TSX apps ever want out-of-process `ipc-unix` agent access without a Rust wrapper.)

Happy to share any of the protocol fixtures or `nsh-core` integration details if helpful for future `nsh` / `nsh-base` work.
