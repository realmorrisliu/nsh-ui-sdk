---
name: nsh-ui-sdk
description: Compose headless cross-platform NSH UI primitives (`nsh-ui-sdk/primitives`), behaviors (`nsh-ui-sdk/behaviors`), `definePrimitive`/`createParts` components, `nsh-ui-sdk/testing` contract checks, and unified `nsh-agent/0.3` Agent Bridge controls (`AgentScope`, `WithAgent`, `createAgent`, `observe`).
---

# Using `nsh-ui-sdk` (v0.9.0)

`nsh-ui-sdk` is a **TSX-first** headless UI toolkit and semantic runtime Agent Bridge (`nsh-agent/0.3`) built natively for [Native Shell (NSH)](https://nsh.dev) on top of `nsh` / `nsh/base` — zero browser DOM globals, zero npm runtime dependencies, and zero Rust toolchain required for TSX apps.

Install in any NSH TSX app:

```sh
nsh add github:realmorrisliu/nsh-ui-sdk
```

## Core Rules (Hardened NSH TSX)

1. **Never destructure component `props`.** Always read `props.x` inside JSX expressions or `effect()`, or use `split(props, [...])`.
2. **Never put bare text inside `<View>`.** Always wrap strings/numbers in `<Text>`.
3. **Zero DOM globals.** Never reference `window`, `document`, `HTMLElement`, `localStorage`, or `eval`.
4. **Keep primitives unstyled.** Visual styling belongs to the app (`class`, `style`, Tailwind state variants like `selected:`, `checked:`, `expanded:`, `disabled:`).

## Built-in TSX Primitives (`nsh-ui-sdk/primitives`) — 10 Primitives

Project any primitive into typed NSH TSX slot components with `createParts(primitive, slotTargets?)`:

| Export | Agent `component` | Slots | Highlights |
| --- | --- | --- | --- |
| `searchField` | `"search-field"` | `root`, `input`, `clear` | `createFocusRecovery` returns focus to `input` when `clear` unmounts |
| `tabs` | `"tabs"` | `root`, `list`, `tab`, `panel` | Roving focus, O(1) `selects`, `closed: true`, `reveals: true` |
| `combobox` | `"combobox"` | `root`, `trigger`, `input`, `clear`, `content`, `item` | `<Overlay>` popup, typeahead, IME-safe filtering, `closed: true` |
| `sortableList` | `"sortable-list"` | `root`, `item` | Keyboard `Space`/`Alt+Arrow` + pan/drag reorder + agent `reorder` |
| `menu` | `"menu"` | `root`, `trigger`, `content`, `item` | `<Overlay>` popup, roving focus, typeahead, `selectItem` |
| `dialog` | `"dialog"` | `root`, `trigger`, `backdrop`, `content`, `close` | `LayerStack` Esc dismissal, focus recovery, cold-start `offPage` |
| `switchControl` (alias `switch`) | `"switch"` | `root`, `thumb` | `role: "switch"`, `checked` ARIA state, Space/Enter toggle, `setChecked`/`toggle` |
| `select` | `"select"` | `root`, `trigger`, `value`, `group`, `content`, `option` | Supports both inline `radiogroup` and popup `listbox` (`<Overlay>`), roving focus, typeahead, O(1) `selects`, `closed: true` |
| `disclosure` | `"disclosure"` | `root`, `trigger`, `content` | Inline collapsible region, `expanded` + `accessibilityControls`, cold-start `offPage`, `reveals: true` |
| `status` | `"status"` | `root`, `message` | Read-only live status region (`role: "summary"` on `nsh 0.9.0` until a post-`0.9.0` release ships `"status"` from `longbridge/nsh#5101`), `accessibilityLiveRegion`, `actions: []` |

> **Note on `switch`:** Because `switch` is a JavaScript reserved word, prefer `import { switchControl } from "nsh-ui-sdk/primitives"` (or `import { switch as switchPrimitive } from "nsh-ui-sdk/primitives"`). Its primitive and Agent Bridge component name is `"switch"`.

## Workflow

### 1. Compose behaviors in `definePrimitive`

- Use `createChange` / `createCommit` for controlled + uncontrolled props and cancelable `on<Key>Change`.
- Combine orthogonal behaviors from `nsh-ui-sdk/behaviors`:
  - `createSelection` (single/multi/range selection)
  - `createRovingFocus` (arrow/Home/End navigation via `ViewRef.focus()` & `reveal()`, RTL-aware)
  - `createTypeahead` (keyboard prefix matching, IME-safe via `isComposingKeyEvent`)
  - `createFocusRecovery` (restore focus when a control unmounts)
  - `createPopup` (open/dismiss state machine mapped to `<Overlay>` with nested `LayerStack` dismissal)
  - `createReorder` (keyboard `Space`/`Alt+Arrow`, pan/drag gesture, and agent item reordering)
- Use `selects(...)` on list/tab/option slots so highlight/selection changes notify only affected items in O(1).
- Use `Feature` extensions (`defineFeature` / `instance.use(feature)`) for modular optional behavior/slot capabilities, and `PropSpec.from` for parent-slot prop inheritance (e.g. `{ kind: "string", from: "item" }`).

### 2. Project to NSH TSX with `createParts`

- Map slots to built-in host targets (`"view"`, `"input"`, `"overlay"`, `"scroll"`) or delegate directly to a custom / `nsh/base` component function `(props) => JSX.Element`.
- For popup primitives (`combobox`, `menu`, `select`), pass `{ content: "overlay" }` to `createParts(...)` so the popup slot renders inside NSH `<Overlay>`.
- Event wrappers are allocated once per slot instance with fine-grained signal prop bindings.

### 3. Wire semantic Agent Bridge metadata (`nsh-agent/0.3`)

- Declare `agent: { actions, closed, reveals, secret, shown, items, label, text }` on `definePrimitive`.
- Wrap semantic boundaries with `<AgentScope>`:
  - `section="Workspace"` (nested scopes join with `" > "`)
  - `row="row-id"` (disambiguates repeated controls in lists/tables)
  - `secret` (redacts `value`/`values`/`query`/`checked`/`pressed`/`text` and `observe()` payloads as `"[redacted]"`)
  - `hidden` (omits from `snapshot()`, `query()`, `act()`, `observe()`, and `offPage` retention)
  - `confirm="Approve billing change"` (fail-closed in `act()` unless `allow` or a verified HMAC `confirmToken` approves; returns `"confirmation-denied"` before any UI mutation)
  - `revealBy={tabsInstance | "Main Tabs"} revealValue="security" revealAction?="setValue"` (enables `offPage: true` retention on unmount and automatic revealer expansion + `ref` reclamation in `act()`; `createParts` wires this automatically for `reveals: true` conditional slots like `Tabs.Panel`, `Dialog.Content`, and `Disclosure.Content`)
- Use `declareOffPage(...)` (or the `offPage` option on `dialog`, `disclosure`, `select`) for cold-start controls that have never been mounted yet.
- Wrap existing `nsh/base` controls (`Switch`, `Button`, `Input`) with `<WithAgent>` (or `useAgentBinding`) so `createAgent().snapshot()` / `snapshotPage()` / `query()` / `act()` / `observe()` see the whole screen uniformly.
- `agent.act(steps, { allow })` supports:
  - Target resolution by `ref`, `"Section > Label"`, case-insensitive `label`, optional `row`, or exact `id` fallback (reporting `"ambiguous"` when multiple controls match).
  - Canonical action synonyms: `open`/`show` → `setOpen(true)`, `close`/`hide` → `setOpen(false)`, `toggle` → `setOpen`/`setChecked`/`setPressed`, `select` → `setValue`, `click`/`press` → `press`.
  - Post-action settle & verification: waits for reactive effects to settle and reports `"did-not-take"` if a controlled parent silently ignored a state change (while allowing idempotent no-ops and unmounting targets to succeed cleanly).
  - Canonical error codes: `"not-found"`, `"ambiguous"`, `"disabled"`, `"unsupported-action"`, `"invalid-option:<val>"`, `"confirmation-denied"`, `"denied"`, `"canceled"`, `"did-not-take"`.
- `observe(listener, { ref?, component?, section? })` subscribes to live `ObservedChange` events with automatic redaction and `hidden` suppression.

### 4. Verify contracts & protocol conformance

- Use `checkPattern` / `assertPattern` from `nsh-ui-sdk/testing` to validate roving focus single tab-stop, disabled item skip, Escape / `onCancel` dismissal, and `selects` O(1) notification isolation.
- Run `cd examples/showcase && nsh check && nsh test` to verify TSX compilation and contract tests.
- Keep TSX and Rust (`crates/nsh-ui-agent`) implementations aligned against `spec/agent-protocol.md` and the golden JSON vectors in `spec/fixtures/`.

## Rust Crates (`crates/` — Native `nsh-core 0.9.0`)

Pure-Rust NSH apps (`nsh-core 0.9.0`) use the isolated workspace at `crates/Cargo.toml` (the repo root stays pure TSX `nshm` with no root `Cargo.toml`):

- **`nsh-ui-agent`** (UI-free): `nsh-agent/0.3` wire types, `AgentRegistry`, `ActionContext`, RAII `RegistrationGuard` (`offPage`/`reveals`, ref reclamation, fail-closed HMAC `confirmToken`, synonyms, `observe()`), `ipc-unix` (`0o600` NDJSON Unix socket), and optional `mcp` tool schemas.
- **`nsh-ui-behaviors`** (UI-free): composable `SelectionModel`, `Typeahead`, `Reorder`, `PopupState`/`LayerStack`, and `UndoStack` state machines.
- **`nsh-ui-nsh`** (`nsh-core 0.9.0` integration): `use_agent_root`, **10 modular Headless Parts** (`use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`, `use_list_parts`, `use_input_parts`, `use_button_parts`, `use_disclosure_parts`, `use_combobox_parts`, `use_status_parts`), ambient `use_part` / `use_part_in` lookup with lazy scope flushing, and `use_revealed_scope` for declarative `offPage` child mounting.
- **`nsh-agent-mcp`**: Auto-reconnecting MCP stdio-to-Unix-socket server (`nsh_snapshot`, `nsh_query`, `nsh_act`).
