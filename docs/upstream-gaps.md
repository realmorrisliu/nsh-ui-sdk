# Observed Upstream Gaps in `nsh 0.7.2`

Concrete platform findings gathered while implementing `nsh-ui-sdk` v0.1.0–v0.2.0 across both TSX (`nshm` / Hardened QuickJS) and native Rust (`nsh-core 0.7.2`), and dogfooding the Rust crates in real desktop apps (`longbridge/nsh` Discussion #3236).

## TSX vs Rust (`nsh-core 0.7.2`) Summary

| Capability | TSX (`nsh` / QuickJS) | Rust (`nsh-core 0.7.2`) | Current SDK Workaround |
| --- | --- | --- | --- |
| Live tree-order tracking (`watch_order`) | Not exposed | **Native** (`nsh_core::element::watch_order`) | TSX falls back to mount order + optional `order` props (`src/nsh/order.ts`); Rust `crates/nsh-ui-nsh/src/roving.rs` uses `watch_order` directly. |
| Focus-owner introspection (`activeElement` equivalent) | Not exposed on `ViewRef` | Not exposed on `ElementRef` | `createFocusRecovery` tracks explicit `onFocus` / `noteFocus` events. |
| Programmatic `AccessibilityNode` inspection | `nsh-testing` only | Not exposed in-app | `<AgentScope>` / `with_agent_scope` + explicit `accessibilityLabel` / `label` props. |
| Conditional subtree retention (`<If>` unmounts) | Unmounts inactive panels | Unmounts inactive `Owner` subtrees | `offPage: true` retention + `revealBy` auto-expansion in `nsh-agent/0.2`. |
| Nested `<Overlay>` dismissal ordering | Per-overlay `onCancel` / `onPressOutside` | Per-overlay handlers | Shared `LayerStack` in `src/behaviors/popup.ts` and `crates/nsh-ui-behaviors/src/popup.rs`. |
| Out-of-process `ipc-unix` server transport | No Unix socket listener in Hardened QuickJS | **Native** (`0o600` Unix socket + `IpcServer` / `IpcSession`) | Unified `nsh-agent/0.2` JSON contract + shared `spec/fixtures/*.json` golden vectors across both stacks. |

---

## Detailed Findings

1. **TSX access to `nsh_core::element::watch_order`**
   - **Rust (`nsh-core 0.7.2`)**: `nsh_core::element::watch_order` is natively available and works cleanly. `crates/nsh-ui-nsh/src/roving.rs` subscribes to `watch_order` directly so `RovingFocus` keeps registered items sorted in live shadow-tree order even across nested groups and dynamic keyed reorders (verified in `crates/nsh-ui-nsh/tests/roving_focus.rs`).
   - **TSX (`nsh` / QuickJS)**: `watch_order` is not exposed to JS userland, so `nsh-ui-sdk` falls back to mount registration sequence + optional `order` props (`src/nsh/order.ts`). Reordering items inside `<Each>` or dynamically inserting earlier siblings without an explicit `order` prop cannot automatically reflect shadow-tree order.
   - **Upstream ask**: Expose a lightweight tree-order subscription (mirroring `watch_order`) for `ViewRef[]` in TSX so JS/TSX roving focus achieves full parity with Rust `nsh-base` / `nsh-ui-nsh`.

2. **Focus owner introspection for focus recovery**
   - Across both TSX (`ViewRef`) and Rust (`ElementRef`), elements expose `.focus()` / `.blur()` and receive `onFocus` / `onBlur`, `onFocusIn` / `onFocusOut`, but there is no platform-agnostic read API to query whether a node currently holds focus at unmount time (equivalent to `document.activeElement` / `node.contains(activeElement)`).
   - When an imperative action or parent state update unmounts a focused control (for example clearing a search field or deleting a list row) without a prior tracked focus event, `createFocusRecovery` must fall back to explicit `noteFocus` bookkeeping and press-triggered recovery.
   - **Upstream ask**: Add a synchronous `isFocused()` (or `hasFocusWithin()`) query on `ViewRef` / `ElementRef`.

3. **`ViewRef` programmatic accessibility & `nsh/base` semantic metadata**
   - `nsh-testing` can inspect `AccessibilityNode` from the headless/native tree, while in-app TSX and Rust code have no read API over a subtree's live `AccessibilityNode` or computed accessible label.
   - `nsh-ui-sdk` bridges this deterministically across platforms via `<AgentScope>` / `with_agent_scope` and explicit `label` / `accessibilityLabel` props. However, standard `nsh/base` controls (`Button`, `Switch`, `Input`, etc.) currently require a thin `<WithAgent>` / `SignalControl` / `MappedSignalControl` wrapper unless `nsh/base` optionally emits semantic registrations.

4. **Conditional subtree unmounting (`<If>`) vs `offPage` agent discovery**
   - Unlike browser DOM `display: none` or `hidden` attributes that keep inactive panels inspectable in the tree, NSH `<If>` completely unmounts inactive panels (and disposes their reactive `Owner` in Rust).
   - `nsh-ui-sdk` v0.2.0 addresses this identically in TSX and Rust via `revealBy` / `AgentScope::reveal_by` on `reveals: true` parents: once visited, unmounted controls whose enclosing revealer is still alive transition to `offPage: true` snapshots, are automatically re-mounted by `act()` (after guardrails pass), and reclaim their original `ref` on mount. Unvisited panels remain discoverable via the parent's `reveals: true` flag.

5. **Nested `<Overlay>` dismissal stack**
   - NSH `<Overlay>` delivers `onCancel` (Escape) and `onPressOutside` per overlay instance without a framework-readable global layer stack order.
   - `nsh-ui-sdk` v0.2.0 implements an explicit shared `LayerStack` (`src/behaviors/popup.ts` and `crates/nsh-ui-behaviors/src/popup.rs`) so nested overlays (e.g., a `Combobox` inside a `Dialog` or `Popover`) dismiss strictly top-most first.

6. **Out-of-process `ipc-unix` server transport in Hardened QuickJS**
   - **Rust (`crates/nsh-ui-agent`)**: Phase 2–3 delivered a full `0o600` Unix domain socket NDJSON server (`IpcServer`), persistent client (`IpcClient`), and reusable per-connection session helper (`IpcSession`) supporting engine-thread marshaling, streaming `observe`/`unobserve`, and multiplexing onto existing app control sockets.
   - **TSX (Hardened QuickJS)**: QuickJS userland has no Unix domain socket listener API, so TSX apps currently run `nsh-agent/0.2` in-process. Freezing the shared JSON protocol (`spec/agent-protocol.md`) and golden fixtures (`spec/fixtures/*.json`) keeps both runtimes 100% wire-compatible if NSH later adds a controlled host IPC bridge for TSX apps.
