# Upstream Gaps & `nsh 0.9.0` / Post-`0.9.0` Readiness

Concrete platform findings gathered while building `nsh-ui-sdk v0.9.0` (`nsh-agent/0.3`) across both TSX (`nshm` / Hardened QuickJS) and native Rust (`nsh-core 0.9.0`), dogfooding the Rust crates in production macOS desktop apps (Project M3 `a622dc6`, Slowpage `8e3e638`), and aligning with upstream `longbridge/nsh` maintainers in Discussion #3236 (comment `20227295` by `@huacnlee`).

## Upstream Decision Summary (`longbridge/nsh` Discussion #3236)

| # | Proposal | Upstream Status (Comment `20227295`) | `nsh-ui-sdk` Plan |
| --- | --- | --- | --- |
| 1 | Public `ElementRef::focus_back` / `focus_back_origin` + sync `has_focus_within` / `isFocused` | **Not for now** | Permanent first-class SDK feature using public focus APIs only: `createFocusRecovery` (TSX) and `FocusScopeHandle` (Rust, via `ElementRef::node()` + `ElementRef::focus()`). |
| 2 | Expose `watch_order` to TSX (`ViewRef[]`) | **Not for now** | Permanent SDK design in TSX: deterministic mount order + explicit `order` props (`src/nsh/order.ts` + `createRovingFocus`). Open an upstream issue only if a concrete app case proves explicit `order` cannot work. |
| 3 | Standardized `KeyEvent.isComposing` across desktop & mobile hosts | **Merged** into `longbridge/nsh` `main` post-`v0.9.0` ([longbridge/nsh#5104](https://github.com/longbridge/nsh/pull/5104), targeting `v0.9.1` / `v0.10.0`) | Keep `isComposingKeyEvent` preferring native `event.isComposing` with `key === "Process" \|\| keyCode === 229` fallback on `v0.9.0`. |
| 4 | `AccessibilityRole::Status` | **Merged** into `longbridge/nsh` `main` post-`v0.9.0` ([longbridge/nsh#5101](https://github.com/longbridge/nsh/pull/5101), targeting `v0.9.1` / `v0.10.0`) | Keep `StatusParts` (`crates/nsh-ui-nsh/src/parts/status.rs`) on `AccessibilityRole::Summary` and TSX `status` on `"summary"` on `v0.9.0`; switch to `Status` / `"status"` once the next release (`v0.9.1` / `v0.10.0`) ships. |

## TSX vs Rust (`nsh-core 0.9.0`) Capability Matrix

| Capability | TSX (`nsh 0.9.0` / QuickJS) | Rust (`nsh-core 0.9.0`) | `nsh-ui-sdk` Implementation |
| --- | --- | --- | --- |
| Focus-owner introspection & focus restoration | `.focus()` / `.blur()`, `onFocus` / `onBlur`, `onFocusIn` / `onFocusOut` | Public `ElementRef::node()`, `ElementRef::focus()`, `ElementRef::blur()` | First-class `createFocusRecovery` (TSX) with fallback chains, modality policy (`always` / `keyboard`), and stale-unmount guards; `FocusScopeHandle` (Rust) with parent-scope fallback, unmounted-trigger fallback, item-unmount recovery, and `FocusRestorePolicy`. |
| Tree-order tracking for roving focus | Mount order + explicit `order` prop (`src/nsh/order.ts`) | **Native** (`nsh_core::element::watch_order`) | TSX `createOrder` / `createRovingFocus` supports dynamic reorder and conditional insert via explicit `order` props; Rust `crates/nsh-ui-nsh/src/roving.rs` uses `watch_order` directly. |
| IME composition state on key events | `KeyEvent.isComposing` merged on `longbridge/nsh` `main` post-`v0.9.0` (`#5104`, targeting `v0.9.1` / `v0.10.0`) | Window/input layer tracks IME composition internally | `isComposingKeyEvent` (`src/behaviors/typeahead.ts`) checks `isComposing === true` first, with `key === "Process" \|\| keyCode === 229` fallback in `typeahead`, `roving-focus`, `combobox`, and `sortable-list`. |
| `Status` accessibility role | `"status"` merged on `longbridge/nsh` `main` post-`v0.9.0` (`#5101`, targeting `v0.9.1` / `v0.10.0`; `"summary"` / `"alert"` in `0.9.0`) | `AccessibilityRole::Status` merged on `longbridge/nsh` `main` post-`v0.9.0` (`#5101`, targeting `v0.9.1` / `v0.10.0`; `Summary` / `Alert` in `0.9.0`) | `StatusParts` (`crates/nsh-ui-nsh/src/parts/status.rs`) and TSX `status` primitive map to `Summary` / `"summary"` on `0.9.0` and will switch to `Status` / `"status"` on `v0.9.1` / `v0.10.0`. |
| Programmatic `AccessibilityNode` inspection | `nsh-testing` only | Not exposed in-app | `<AgentScope>` / `with_agent_scope`, headless primitives & Parts controllers, ambient `use_part` / `use_part_in`, and `register_control`. |
| Conditional subtree retention (`<If>` / reactive disposal) | Unmounts inactive panels | Disposes inactive `Owner` subtrees | `offPage: true` retention + `revealBy` / `use_revealed_scope` (`use_revealed_scope_unit`) with lazy scope flush (`revealed.rs` + `parts_store.rs`). |
| Nested `<Overlay>` dismissal ordering | Per-overlay `onCancel` / `onPressOutside` | Per-overlay handlers | Shared `LayerStack` in `src/behaviors/popup.ts` and `AgentLayerStack` in `crates/nsh-ui-nsh/src/behaviors.rs`. |
| Out-of-process `ipc-unix` server transport | No Unix socket listener in Hardened QuickJS | **Native** (`0o600` Unix socket + `IpcServer` / `IpcClient` / `IpcSession` + `fail_closed_confirm_policy` / `dispatch_ipc_request`) | Unified `nsh-agent/0.3` JSON contract + shared `spec/fixtures/*.json` golden vectors across both stacks, plus `nsh-agent-mcp 0.9.0`. |

---

## Detailed Findings & Upstream Status

1. **Focus recovery (`focus_back` / `focus_back_origin` / `has_focus_within`) — Status: Not for now (SDK-owned permanent feature)**
   - **Upstream decision**: `@huacnlee` confirmed `focus_back`, `focus_back_origin`, and `has_focus_within` will stay internal to `nsh-core` for now; community SDKs should handle focus recovery with public focus APIs.
   - **SDK architecture**: Focus recovery is a permanent, first-class feature in `nsh-ui-sdk` with zero reliance on `#[doc(hidden)]` APIs:
     - **TSX (`src/behaviors/focus-recovery.ts`)**: `createFocusRecovery` tracks per-part focus, supports ordered fallback chains (`fallback` + `fallbacks`) when the original trigger unmounts, guards against stale unmount cleanups and duplicate manual/unmount focus calls, and supports `restoreOn: "always" | "keyboard"` modality semantics.
     - **Rust (`crates/nsh-ui-nsh/src/focus.rs`)**: `FocusScopeHandle` uses only public `ElementRef::node()` and `ElementRef::focus()` APIs. On close (or `Owner` disposal while open), it respects `FocusRestorePolicy` (`Always` / `KeyboardOnly`), falls back from an unmounted trigger to `fallback_focus` or an active parent `FocusScopeHandle` for nested overlays, and recovers focus if the currently focused item unmounts while the scope is active.

2. **TSX `watch_order` — Status: Not for now (SDK-owned mount order + explicit `order`)**
   - **Upstream decision**: `@huacnlee` recommended continuing with mount order + explicit `order` props in TSX, and opening a dedicated upstream issue only if a concrete app case proves explicit `order` cannot work.
   - **SDK architecture**:
     - **Rust (`crates/nsh-ui-nsh/src/roving.rs`)**: Continues to subscribe to `nsh_core::element::watch_order` natively.
     - **TSX (`src/nsh/order.ts`, `src/behaviors/roving-focus.ts`)**: `createOrder` sorts deterministically by explicit numeric `order` (with ordered items sorted before unordered ones, breaking ties by mount sequence) and supports in-place re-registration / dynamic order updates (`setOrder` / re-`register`) as well as conditional inserts so arrow-key / Home / End navigation always matches visual order when callers pass `order={index}`.

3. **Standardized `KeyEvent.isComposing` — Status: Merged into `longbridge/nsh` `main` post-`v0.9.0` ([longbridge/nsh#5104](https://github.com/longbridge/nsh/pull/5104), targeting `v0.9.1` / `v0.10.0`)**
   - **Upstream status**: Merged ~1 hour after `v0.9.0` was published as a focused PR matching W3C `KeyboardEvent.isComposing`, exposing existing internal IME composition state consistently across desktop and mobile hosts plus TSX/JS bindings and types.
   - **SDK handling**: `isComposingKeyEvent` (`src/behaviors/typeahead.ts`) already checks `event.isComposing === true` first and retains `event.key === "Process" || event.keyCode === 229` as a defensive fallback for `v0.9.0`, older hosts, and synthetic test events.

4. **`AccessibilityRole::Status` — Status: Merged into `longbridge/nsh` `main` post-`v0.9.0` ([longbridge/nsh#5101](https://github.com/longbridge/nsh/pull/5101), targeting `v0.9.1` / `v0.10.0`)**
   - **Upstream status**: Merged ~1 hour after `v0.9.0` was published as a separate focused PR matching ARIA `role="status"` and AccessKit `Role::Status`, mapped across all platforms existing roles cover.
   - **SDK handling**: On `v0.9.0`, `StatusParts` (`crates/nsh-ui-nsh/src/parts/status.rs`) continues to map to `AccessibilityRole::Summary` and TSX `status` uses `"summary"`. Both will switch to `Status` / `"status"` once `v0.9.1` / `v0.10.0` ships.

5. **Conditional subtree unmounting (`<If>`) & nested `<Overlay>` dismissal (solved in SDK)**
   - Inactive panel retention uses `revealBy` / `offPage: true`, `use_revealed_scope` / `use_revealed_scope_unit` (`crates/nsh-ui-nsh/src/revealed.rs`), and automatic lazy scope flushes (`crates/nsh-ui-nsh/src/parts_store.rs`).
   - Nested `<Overlay>` dismissal order is coordinated in userland via `LayerStack` / `AgentLayerStack` with `PopupPresence` exit coordination.
   - Out-of-process `0o600` Unix domain socket NDJSON IPC and `nsh-agent-mcp 0.9.0` share the frozen `spec/agent-protocol.md` (`nsh-agent/0.3`) contract and `spec/fixtures/*.json` golden vectors with Hardened QuickJS TSX apps.

---

## Post-`0.9.0` (`v0.9.1` / `v0.10.0`) & `v1.0.0` Readiness Checklist

`nsh` / `nsh-core` / `nsh-base` are upgraded to `0.9.0`. Use this checklist when adopting post-`0.9.0` upstream PRs (`#5101`, `#5104`) in `v0.9.1` / `v0.10.0` and preparing `nsh-ui-sdk v1.0.0`:

### 1. Adopt `AccessibilityRole::Status` (`nsh 0.9.1` / `0.10.0`, `#5101`)
- [x] Bump `nsh-core` / `nsh-base` in `crates/nsh-ui-nsh/Cargo.toml` and `nsh` constraint in `nsh.json` to `0.9.0`.
- [ ] Update `StatusParts::bind_status` in `crates/nsh-ui-nsh/src/parts/status.rs` from `AccessibilityRole::Summary` to `AccessibilityRole::Status`, and update its doc comment and unit tests.
- [ ] Update the TSX `status` primitive (`src/primitives/status.ts`) from `accessibilityRole: "summary"` / `role: "summary"` to `"status"`, and update its contract tests.

### 2. Verify Native `KeyEvent.isComposing` (`nsh 0.9.1` / `0.10.0`, `#5104`)
- [ ] Confirm the post-`0.9.0` `nsh` TypeScript definitions expose `readonly isComposing?: boolean` (or `boolean`) on `KeyEvent`.
- [ ] In `src/behaviors/typeahead.ts`, keep `isComposingKeyEvent` preferring native `event.isComposing === true` (and if `typeof event.isComposing === "boolean"`, trust it directly while keeping the `key === "Process" || keyCode === 229` fallback when `isComposing` is `undefined` for backward compatibility with older hosts/mocks).
- [ ] Update `createKeyEvent` in `src/testing/index.ts` if post-`0.9.0` `nsh` makes `isComposing: boolean` required on `KeyEvent`.

### 3. Remove `#[deprecated(since = "0.9.0")]` Legacy `inline.rs` Helpers (Completed)
The following 11 legacy helpers in `crates/nsh-ui-nsh/src/inline.rs` have been removed in favor of modular `use_*_parts` + `use_part` + `use_revealed_scope`:
- [x] `use_agent_disclosure_layer` -> `use_dialog_parts` / `use_disclosure_parts`
- [x] `use_agent_select` -> `use_select_parts`
- [x] `use_agent_tabs` -> `use_tabs_parts`
- [x] `use_agent_toggle` -> `use_switch_parts`
- [x] `use_agent_text` -> `use_input_parts`
- [x] `use_agent_action_ctl` -> `use_button_parts`
- [x] `use_agent_combobox_ctl` -> `use_combobox_parts`
- [x] `use_agent_list` -> `use_list_parts`
- [x] `use_agent_status` -> `use_status_parts`
- [x] `use_agent_command_palette` -> `use_dialog_parts` + `use_input_parts` + `use_list_parts` + `use_revealed_scope`
- [x] `use_agent_tabs_group` -> `use_tabs_parts`
- [x] Removed `crates/nsh-ui-nsh/src/inline.rs` and its re-exports from `crates/nsh-ui-nsh/src/lib.rs`, moving disclosure layer mounting into `parts/dialog.rs`; verified zero deprecation warnings across workspace tests.

### 4. Final Verification Gate
- [x] Run `cargo test --manifest-path crates/Cargo.toml --all-features` and `cargo clippy --manifest-path crates/Cargo.toml --all-targets --all-features -- -D warnings`.
- [x] Run `cd examples/showcase && nsh test`.
- Note: Verified against crates.io (`cargo search nsh-core`) that `nsh-core 0.9.0` remains the latest published release; items §1 (`AccessibilityRole::Status`, `#5101`) and §2 (`KeyEvent.isComposing`, `#5104`) remain queued for `nsh 0.9.1` / `0.10.0`.

### 5. Native `nsh-core 0.9.0` AccessibilityRole Alignment (Completed)
- [x] `Slider` -> `AccessibilityRole::Adjustable` / `"adjustable"`
- [x] `NumberField` -> `AccessibilityRole::Spinbutton` / `"spinbutton"`
- [x] `Accordion` -> `AccessibilityRole::Group` / `"group"` + panel `Region` / `"region"`
- [x] `Tree` -> `AccessibilityRole::Tree` / `"tree"` + item `TreeItem` / `"treeitem"`
- [ ] `Tooltip` -> `AccessibilityRole::Tooltip` is not yet in `nsh-core 0.9.0`; maps to `Summary` / `"summary"` until upstream adds `Tooltip`.
