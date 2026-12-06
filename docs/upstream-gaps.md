# Observed Upstream Gaps in `nsh 0.8.0`

Concrete platform findings gathered while building `nsh-ui-sdk v0.9.0` (`nsh-agent/0.3`) across both TSX (`nshm` / Hardened QuickJS) and native Rust (`nsh-core 0.8.0`), and dogfooding the Rust crates in production desktop apps on macOS (Project M3 `a622dc6`, Slowpage `8e3e638`, and `longbridge/nsh` Discussion #3236).

## TSX vs Rust (`nsh-core 0.8.0`) Summary

| Capability | TSX (`nsh` / QuickJS) | Rust (`nsh-core 0.8.0`) | Current SDK Workaround |
| --- | --- | --- | --- |
| Live tree-order tracking (`watch_order`) | Not exposed | **Native** (`nsh_core::element::watch_order`) | TSX falls back to mount order + optional `order` props (`src/nsh/order.ts`); Rust `crates/nsh-ui-nsh/src/roving.rs` uses `watch_order` directly. |
| Focus-owner introspection & focus restoration | `.focus()` / `.blur()`, `onFocus` / `onBlur`, `onFocusIn` / `onFocusOut`; no sync `isFocused()` / `hasFocusWithin()` | `ElementRef::focus_back` & `focus_back_origin` exist (`#[doc(hidden)]`); `has_focus_within` is `pub(super)` in `core/classes.rs` | `createFocusRecovery` (TSX) and `FocusScopeHandle` (Rust) track focus events explicitly for unmount-time focus recovery. |
| IME composition state on key events | `KeyEvent` lacks standardized `isComposing` across all IME hosts | Window/input layer handles IME pre-edit separately | `isComposingKeyEvent` guards `isComposing === true \|\| key === "Process" \|\| keyCode === 229` in `typeahead`, `roving-focus`, `combobox`, and `sortable-list`. |
| `Status` accessibility role | `"summary"` / `"alert"` supported | `AccessibilityRole` in `props.rs` has `Summary` and `Alert`, not `Status` | `StatusParts` (`crates/nsh-ui-nsh/src/parts/status.rs`) maps to `AccessibilityRole::Summary`. |
| Programmatic `AccessibilityNode` inspection | `nsh-testing` only | Not exposed in-app | `<AgentScope>` / `with_agent_scope`, 10 `use_*_parts` controllers + ambient `use_part` / `use_part_in`, and `register_control`. |
| Conditional subtree retention (`<If>` / reactive disposal) | Unmounts inactive panels | Disposes inactive `Owner` subtrees | `offPage: true` retention + `revealBy` / `use_revealed_scope` (`use_revealed_scope_unit`) with lazy scope flush (`revealed.rs` + `parts_store.rs`). |
| Nested `<Overlay>` dismissal ordering | Per-overlay `onCancel` / `onPressOutside` | Per-overlay handlers | Shared `LayerStack` in `src/behaviors/popup.ts` and `AgentLayerStack` in `crates/nsh-ui-nsh/src/behaviors.rs`. |
| Out-of-process `ipc-unix` server transport | No Unix socket listener in Hardened QuickJS | **Native** (`0o600` Unix socket + `IpcServer` / `IpcClient` / `IpcSession` + `fail_closed_confirm_policy` / `dispatch_ipc_request`) | Unified `nsh-agent/0.3` JSON contract + shared `spec/fixtures/*.json` golden vectors across both stacks, plus `nsh-agent-mcp 0.9.0`. |

---

## Detailed Findings

1. **TSX access to `nsh_core::element::watch_order`**
   - **Rust (`nsh-core 0.8.0`)**: `nsh_core::element::watch_order` is natively available and works cleanly. `crates/nsh-ui-nsh/src/roving.rs` subscribes to `watch_order` directly so `RovingFocus` keeps registered items sorted in live shadow-tree order even across nested groups and dynamic keyed reorders (verified in `crates/nsh-ui-nsh/tests/roving_focus.rs`).
   - **TSX (`nsh` / QuickJS)**: `watch_order` is not exposed to JS userland, so `nsh-ui-sdk` falls back to mount registration sequence + optional `order` props (`src/nsh/order.ts`). Reordering items inside `<Each>` or dynamically inserting earlier siblings without an explicit `order` prop cannot automatically reflect shadow-tree order.
   - **Minimal upstream gap**: Expose a lightweight tree-order subscription (mirroring `watch_order`) for `ViewRef[]` in TSX so JS/TSX roving focus reaches parity with Rust.

2. **Public `ElementRef::focus_back` / `focus_back_origin` & synchronous focus query (`has_focus_within` / `isFocused`)**
   - **Verified in `nsh-core 0.8.0`**:
     - `ElementRef::focus_back` (`element_ref.rs:265`) and `ElementRef::focus_back_origin` (`element_ref.rs:276`) exist and handle pointer vs. keyboard popup focus restoration, but both are `#[doc(hidden)]`.
     - `has_focus_within` exists internally in `core/classes.rs:715` as `pub(super)`, so neither Rust `ElementRef` nor TSX `ViewRef` exposes a public synchronous focus query at unmount time.
   - **Current SDK workaround**: `createFocusRecovery` in TSX and `FocusScopeHandle` in Rust maintain explicit focus tracking via `onFocus` / `on_focus_in` hooks.
   - **Minimal upstream gap**: Un-hide/stabilize `ElementRef::focus_back` & `focus_back_origin`, and expose a synchronous `has_focus_within()` / `isFocused()` check on `ElementRef` and `ViewRef`.

3. **Standardized `KeyEvent.isComposing` in TSX**
   - TSX `KeyEvent` does not yet guarantee a standardized `isComposing` boolean across all IME hosts.
   - `nsh-ui-sdk v0.9.0` guards `isComposing === true || key === "Process" || keyCode === 229` via `isComposingKeyEvent` in keyboard navigation and typeahead handlers.
   - **Minimal upstream gap**: Standardize `KeyEvent.isComposing` across TSX IME hosts so CJK composition handling requires no heuristic key checks.

4. **Optional `AccessibilityRole::Status`**
   - In `nsh-core 0.8.0` (`props.rs`), `AccessibilityRole` includes `Summary` and `Alert`, but not `Status`.
   - `StatusParts` (`crates/nsh-ui-nsh/src/parts/status.rs`) maps read-only status/summary widgets to `AccessibilityRole::Summary`.
   - **Minimal upstream gap**: Optionally add `AccessibilityRole::Status` (for non-urgent live status regions distinct from `Alert` and `Summary`).

5. **Conditional subtree unmounting (`<If>`) vs. `offPage` agent discovery (solved in SDK)**
   - Unlike browser DOM `display: none` or `hidden` attributes that keep inactive panels inspectable in the tree, NSH `<If>` unmounts inactive panels (and disposes their reactive `Owner` in Rust).
   - `nsh-ui-sdk v0.9.0` handles this cleanly in userland via `revealBy` / `offPage: true` retention, `use_revealed_scope` / `use_revealed_scope_unit` (`crates/nsh-ui-nsh/src/revealed.rs`), and automatic lazy scope flushes on `use_part` / `use_part_in` (`crates/nsh-ui-nsh/src/parts_store.rs`).

6. **Nested `<Overlay>` dismissal & out-of-process `ipc-unix` (solved in SDK)**
   - Nested `<Overlay>` dismissal order is coordinated in userland via `LayerStack` / `AgentLayerStack` with `PopupPresence` exit coordination.
   - Out-of-process `0o600` Unix domain socket NDJSON IPC (`IpcServer`, `IpcClient`, `IpcSession`, `fail_closed_confirm_policy`, `dispatch_ipc_request`) and `nsh-agent-mcp 0.9.0` run cleanly in native Rust while sharing the frozen `spec/agent-protocol.md` (`nsh-agent/0.3`) contract and `spec/fixtures/*.json` golden vectors with Hardened QuickJS TSX apps.
