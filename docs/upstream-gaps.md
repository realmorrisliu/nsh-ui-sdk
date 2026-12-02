# Observed Upstream Gaps in `nsh 0.7.2`

Concrete platform findings gathered while implementing `nsh-ui-sdk` v0.1.0–v0.3.0 across both TSX (`nshm` / Hardened QuickJS) and native Rust (`nsh-core 0.7.2`), and dogfooding the Rust crates in real desktop apps (`longbridge/nsh` Discussion #3236).

## TSX vs Rust (`nsh-core 0.7.2`) Summary

| Capability | TSX (`nsh` / QuickJS) | Rust (`nsh-core 0.7.2`) | Current SDK Workaround |
| --- | --- | --- | --- |
| Live tree-order tracking (`watch_order`) | Not exposed | **Native** (`nsh_core::element::watch_order`) | TSX falls back to mount order + optional `order` props (`src/nsh/order.ts`); Rust `crates/nsh-ui-nsh/src/roving.rs` uses `watch_order` directly. |
| Focus-owner introspection & focus restoration | `.focus()` / `.blur()`, `onFocus` / `onBlur`, `onFocusIn` / `onFocusOut`; no sync `isFocused()` | **Native** `ElementRef::focus_back` + `on_focus_in` / `on_focus_out`; no sync `is_focused()` query | `createFocusRecovery` tracks explicit `onFocus` / `noteFocus` events in TSX; Rust can pair `on_focus_in` / `focus_back` when returning focus to prior responders. |
| IME composition state on key events | `KeyEvent` does not yet standardize `isComposing` across all hosts | Window/input layer handles IME pre-edit separately | `isComposingKeyEvent` guards `isComposing === true \|\| key === "Process" \|\| keyCode === 229` in `typeahead`, `roving-focus`, `combobox`, and `sortable-list`. |
| Programmatic `AccessibilityNode` inspection | `nsh-testing` only | Not exposed in-app | `<AgentScope>` / `with_agent_scope` (`section`, `row`, `confirm`, `secret`) + explicit `accessibilityLabel` / `label` props. |
| Conditional subtree retention (`<If>` unmounts) | Unmounts inactive panels | Unmounts inactive `Owner` subtrees | `offPage: true` retention + `revealBy` auto-expansion in `nsh-agent/0.3`. |
| Nested `<Overlay>` dismissal ordering | Per-overlay `onCancel` / `onPressOutside` | Per-overlay handlers | Shared `LayerStack` in `src/behaviors/popup.ts` and `crates/nsh-ui-behaviors/src/popup.rs`. |
| Out-of-process `ipc-unix` server transport | No Unix socket listener in Hardened QuickJS | **Native** (`0o600` Unix socket + `IpcServer` / `IpcSession` / `spawn_agent_ipc`) | Unified `nsh-agent/0.3` JSON contract + shared `spec/fixtures/*.json` golden vectors across both stacks. |

---

## Detailed Findings

1. **TSX access to `nsh_core::element::watch_order`**
   - **Rust (`nsh-core 0.7.2`)**: `nsh_core::element::watch_order` is natively available and works cleanly. `crates/nsh-ui-nsh/src/roving.rs` subscribes to `watch_order` directly so `RovingFocus` keeps registered items sorted in live shadow-tree order even across nested groups and dynamic keyed reorders (verified in `crates/nsh-ui-nsh/tests/roving_focus.rs`).
   - **TSX (`nsh` / QuickJS)**: `watch_order` is not exposed to JS userland, so `nsh-ui-sdk` falls back to mount registration sequence + optional `order` props (`src/nsh/order.ts`). Reordering items inside `<Each>` or dynamically inserting earlier siblings without an explicit `order` prop cannot automatically reflect shadow-tree order.
   - **Upstream ask**: Expose a lightweight tree-order subscription (mirroring `watch_order`) for `ViewRef[]` in TSX so JS/TSX roving focus achieves full parity with Rust `nsh-base` / `nsh-ui-nsh`.

2. **Focus owner introspection & `KeyEvent.isComposing`**
   - In Rust (`nsh-core 0.7.2`), `ElementRef::focus_back` (currently `#[doc(hidden)]`) and `on_focus_in` / `on_focus_out` already exist for restoring focus and tracking subtree focus transitions. Across both TSX (`ViewRef`) and Rust (`ElementRef`), however, there is still no platform-agnostic synchronous `isFocused()` / `hasFocusWithin()` query at unmount time, and JS `KeyEvent` does not guarantee an `isComposing` boolean across all IME hosts.
   - `nsh-ui-sdk` v0.3.0 guards `isComposing === true || key === "Process" || keyCode === 229` via `isComposingKeyEvent` while keeping explicit `noteFocus` bookkeeping for unmount-time focus recovery.
   - **Upstream ask**: Expose a synchronous `isFocused()` / `hasFocusWithin()` query on `ViewRef` / `ElementRef`, stabilize `ElementRef::focus_back` publicly, and expose `KeyEvent.isComposing` in TSX.

3. **`ViewRef` programmatic accessibility & `nsh/base` semantic metadata**
   - `nsh-testing` can inspect `AccessibilityNode` from the headless/native tree, while in-app TSX and Rust code have no read API over a subtree's live `AccessibilityNode` or computed accessible label.
   - `nsh-ui-sdk` v0.3.0 bridges this deterministically across platforms via `<AgentScope>` / `with_agent_scope` (`section`, `row`, `confirm`, `secret`), view-local `use_agent_*` hooks, and optional `nsh-base` wrappers (`feature = "base"`).

4. **Conditional subtree unmounting (`<If>`) vs `offPage` agent discovery**
   - Unlike browser DOM `display: none` or `hidden` attributes that keep inactive panels inspectable in the tree, NSH `<If>` completely unmounts inactive panels (and disposes their reactive `Owner` in Rust).
   - `nsh-ui-sdk` v0.3.0 addresses this identically in TSX and Rust via `revealBy` / `AgentScope::reveal_by` on `reveals: true` parents: once visited, unmounted controls whose enclosing revealer is still alive transition to `offPage: true` snapshots, are automatically re-mounted by `act()` (after guardrails & two-phase `confirmToken` checks pass), and reclaim their original `ref` on mount.

5. **Nested `<Overlay>` dismissal stack**
   - NSH `<Overlay>` delivers `onCancel` (Escape) and `onPressOutside` per overlay instance without a framework-readable global layer stack order.
   - `nsh-ui-sdk` implements an explicit shared `LayerStack` (`src/behaviors/popup.ts` and `crates/nsh-ui-behaviors/src/popup.rs`) with `PopupPresence` (`closed` / `open` / `exiting`) exit coordination so nested overlays dismiss strictly top-most first.

6. **Out-of-process `ipc-unix` server transport in Hardened QuickJS**
   - **Rust (`crates/nsh-ui-agent` & `crates/nsh-ui-nsh`)**: Delivers a full `0o600` Unix domain socket NDJSON server (`IpcServer`), persistent client (`IpcClient`), reusable `IpcSession`, and cancellation-aware `spawn_agent_ipc` / `AgentIpcQueue` over `nsh_core::prelude::spawn`.
   - **TSX (Hardened QuickJS)**: QuickJS userland has no Unix domain socket listener API, so TSX apps currently run `nsh-agent/0.3` in-process against the same frozen `spec/agent-protocol.md` contract and `spec/fixtures/*.json` golden vectors.
