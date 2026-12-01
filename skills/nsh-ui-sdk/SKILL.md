---
name: nsh-ui-sdk
description: Compose headless cross-platform NSH UI behaviors (`nsh-ui-sdk`), `definePrimitive`/`createParts` components, `nsh-ui-sdk/testing` contract checks, and unified v0.2.0 Agent Bridge controls (`AgentScope`, `WithAgent`, `createAgent`, `observe`).
---

# Using `nsh-ui-sdk` (v0.2.0)

`nsh-ui-sdk` brings `vercel-labs/ui`'s composable behavior architecture and the unified `nsh-agent/0.2` semantic runtime Agent Bridge natively to Native Shell (NSH) TSX apps—without browser DOM APIs or npm runtime dependencies.

## Core Rules (Hardened NSH TSX)

1. **Never destructure component `props`.** Always read `props.x` inside JSX expressions or `effect()`, or use `split(props, [...])`.
2. **Never put bare text inside `<View>`.** Always wrap strings/numbers in `<Text>`.
3. **Zero DOM globals.** Never reference `window`, `document`, `HTMLElement`, `localStorage`, or `eval`.
4. **Keep primitives unstyled.** Visual styling belongs to the app (`class`, `style`, Tailwind state variants like `selected:`, `checked:`, `expanded:`, `disabled:`).

## Workflow

### 1. Compose behaviors in `definePrimitive`

- Use `createChange` / `createCommit` for controlled + uncontrolled props and cancelable `on<Key>Change`.
- Combine orthogonal behaviors from `nsh-ui-sdk/behaviors`:
  - `createSelection` (single/multi/range selection)
  - `createRovingFocus` (arrow/Home/End navigation via `ViewRef.focus()` & `reveal()`)
  - `createTypeahead` (keyboard prefix matching)
  - `createFocusRecovery` (restore focus when a control unmounts)
  - `createPopup` (open/dismiss state machine mapped to `<Overlay>` with nested overlay layer-stack dismissal)
  - `createReorder` (keyboard `Space`/`Alt+Arrow`, pan/drag gesture, and agent item reordering)
- Use `selects(...)` on list/tab/option slots so highlight/selection changes notify only affected items in O(1).
- Use `Feature` extensions (`defineFeature` / `instance.use(feature)`) for modular optional behavior/slot capabilities, and `PropSpec.from` for parent-slot prop inheritance (e.g. `{ kind: "string", from: "item" }`).

### 2. Project to NSH TSX with `createParts`

- Map slots to built-in host targets (`"view"`, `"input"`, `"overlay"`, `"scroll"`) or delegate directly to a custom / `nsh/base` component function `(props) => JSX.Element`.
- Event wrappers are allocated once per slot instance with fine-grained signal prop bindings.

### 3. Wire semantic Agent Bridge metadata (`nsh-agent/0.2`)

- Declare `agent: { actions, closed, reveals, secret, shown, items, label, text }` on `definePrimitive`.
- Wrap semantic boundaries with `<AgentScope>`:
  - `section="Workspace"` (nested scopes join with `" > "`)
  - `secret` (redacts `value`/`values`/`query`/`checked`/`pressed`/`text` and `observe()` payloads as `"[redacted]"`)
  - `hidden` (omits from `snapshot()`, `query()`, `act()`, `observe()`, and `offPage` retention)
  - `confirm="Approve billing change"` (fail-closed in `act()` unless `allow` approves; returns `"confirmation-denied"` before any UI mutation)
  - `revealBy={tabsInstance | "Main Tabs"} revealValue="security" revealAction?="setValue"` (enables `offPage: true` retention on unmount and automatic revealer expansion + `ref` reclamation in `act()`; `createParts` wires this automatically for `reveals: true` conditional slots like `Tabs.Panel`)
- Wrap existing `nsh/base` controls (`Switch`, `Button`, `Input`) with `<WithAgent>` (or `useAgentBinding`) so `createAgent().snapshot()` / `query()` / `act()` / `observe()` see the whole screen uniformly.
- `agent.act(steps, { allow })` supports:
  - Canonical action synonyms: `open`/`show` → `setOpen(true)`, `close`/`hide` → `setOpen(false)`, `toggle` → `setOpen`/`setChecked`/`setPressed`, `select` → `setValue`.
  - Post-action settle & verification: waits for reactive effects to settle and reports `"did-not-take"` if a controlled parent silently ignored a state change (while allowing idempotent no-ops and unmounting targets to succeed cleanly).
  - Canonical error codes: `"not-found"`, `"disabled"`, `"unsupported-action"`, `"invalid-option:<val>"`, `"confirmation-denied"`, `"denied"`, `"canceled"`, `"did-not-take"`.
- `observe(listener, { ref?, component?, section? })` subscribes to live `ObservedChange` events with automatic redaction and `hidden` suppression.

### 4. Verify contracts & protocol conformance

- Use `checkPattern` from `nsh-ui-sdk/testing` to validate roving focus single tab-stop, disabled item skip, Escape dismissal, and `selects` O(1) notification isolation.
- Keep TSX and Rust (`crates/nsh-ui-agent`) implementations aligned against `spec/agent-protocol.md` and the golden JSON vectors in `spec/fixtures/`.

## Rust Crates (`crates/` — Dual-Stack Native NSH)

Pure-Rust NSH apps (`nsh-core 0.7.2`) use the isolated workspace at `crates/Cargo.toml` (the repo root stays pure TSX `nshm` with no root `Cargo.toml`):

- **`nsh-ui-agent`** (UI-free): `nsh-agent/0.2` wire types, `AgentRegistry`, RAII `RegistrationGuard` (`offPage`/`reveals`, ref reclamation, fail-closed `confirm`, synonyms, `observe()`), `ipc-unix` (`0o600` NDJSON Unix socket), and optional `mcp` tool schemas.
- **`nsh-ui-behaviors`** (UI-free): composable `SelectionModel`, `Typeahead`, `Reorder`, `PopupState`/`LayerStack`, and `UndoStack` state machines.
- **`nsh-ui-nsh`** (`nsh-core 0.7.2` integration):
  - Ambient context: `provide_agent_registry(registry)` / `use_agent_registry()`, `provide_agent_scope(scope)` / `with_agent_scope(AgentScope::section("..."), || ...)` (joining nested sections with `" > "` and inheriting `secret`/`hidden`/`confirm`/`reveal`).
  - Zero-teardown registration: `register_control(descriptor)` and `register_signal_control(SignalControl::new(kind, key, sig))` bind `RegistrationGuard` to `nsh-core` `Owner` `cleanup` and automatically emit `ObservedChange` on signal updates.
  - Native `RovingFocus`: uses `nsh_core::element::watch_order` and `ElementRef::focus()` to track real shadow-tree order across nested/reordered children with single tab-stop, disabled skip, looping, RTL, and automatic/manual activation.
