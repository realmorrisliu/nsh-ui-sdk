<!-- Draft reply for longbridge/nsh Discussion #3236 — FOR USER REVIEW BEFORE POSTING -->

# Draft Reply — `longbridge/nsh` Discussion #3236

@huacnlee Thanks again for your guidance on November 28! We followed every part of it directly:

- `nsh-ui-sdk` stays a **TSX-first community package** (`nsh.json` at the repo root, zero DOM globals, zero Rust toolchain required for TSX users via `nsh add github:realmorrisliu/nsh-ui-sdk`).
- The Rust workspace under `crates/` has **zero dependency on `nsh-base` crate-private internals**.
- We are **not** asking to merge the agent bridge or MCP layer into `nsh-core` — keeping it as an external community package works cleanly on top of `nsh-core 0.8.0`.

Quick update on where `nsh-ui-sdk v0.9.0` (`nsh-agent/0.3` on `nsh 0.8.0` / `nsh-core 0.8.0`) landed and a few tiny upstream API gaps we noticed along the way:

### What's working in `v0.9.0`

1. **TSX `nshm` SDK (`nsh add github:realmorrisliu/nsh-ui-sdk`)**
   - Headless primitive composition (`definePrimitive`, `defineFeature`, `createParts`, `selects`, `PropSpec.from`, `nsh-ui-sdk/testing`), accessible behaviors (`behaviors`), and in-process `nsh-agent/0.3` runtime (`snapshot`, `query`, fail-fast `act`, `observe`, `offPage`/`revealBy`, two-phase `confirmToken`, `[redacted]` masking).
   - `examples/showcase` passes **30/30** tests via `nsh test`.

2. **Rust crates (`crates/`, targeting `nsh-core 0.8.0`) + production macOS dogfooding**
   - `nsh-ui-nsh v0.9.0` ships **10 modular Headless Parts** (`use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`, `use_list_parts`, `use_input_parts` with `bind_text_input`, `use_button_parts`, `use_disclosure_parts`, `use_combobox_parts`, `use_status_parts`), ambient `use_part` / `use_part_in` with automatic lazy scope flush (`use_revealed_scope` / `use_revealed_scope_unit`), `use_agent_root()`, fail-closed two-phase HMAC `confirmToken` IPC (`fail_closed_confirm_policy`, `dispatch_ipc_request`), and a `register_control` escape hatch for bespoke domain widgets.
   - `nsh-agent-mcp 0.9.0` provides an auto-reconnecting stdio-to-Unix-socket MCP server (`nsh_snapshot`, `nsh_query`, `nsh_act`) that works out of the box with desktop apps.
   - Dogfooded on two production `nsh-core 0.8.0` macOS apps:
     - **Project M3 (`m3-nsh`, `a622dc6`)**: `agent_bridge.rs` shrunk from ~1,000+ lines down to **59 lines**; 22/22 controls use Parts + `use_part` + `use_revealed_scope_unit` (zero custom `PartsContext` / `SyncFn`, zero manual `revealed.sync()`); **61/61** `m3-nsh` tests + live `nsh-agent-mcp 0.9.0` E2E passed.
     - **Slowpage (`8e3e638`)**: `agent_bridge.rs` is **220 production lines** covering 15 snapshot components via Parts + 3 domain-specific reader controls (`reader-navigation`, `reader-notes`, `library-books`) via `register_control`; **9/9** CI tests + live `nsh-agent-mcp 0.9.0` E2E passed.

### 4 minimal upstream `nsh-core` / TSX API gaps we noticed

None of these block `nsh-ui-sdk`, and all four are small surface additions rather than architectural changes:

1. **Public `ElementRef::focus_back` / `focus_back_origin` + synchronous `has_focus_within` / `isFocused`**
   - In `nsh-core 0.8.0`, `ElementRef::focus_back` and `focus_back_origin` (`src/element/element_ref.rs:265,276`) are `#[doc(hidden)]`, and `has_focus_within` (`src/core/classes.rs:715`) is `pub(super)`. Neither Rust `ElementRef` nor TSX `ViewRef` exposes a public synchronous focus query at unmount time for focus recovery.

2. **Exposing `watch_order` to TSX**
   - `nsh_core::element::watch_order` works natively and cleanly in Rust (`crates/nsh-ui-nsh/src/roving.rs`), but isn't exposed to TSX `ViewRef[]` yet — so TSX roving focus currently falls back to mount order + optional `order` props.

3. **Standardized `KeyEvent.isComposing` in TSX**
   - `KeyEvent.isComposing` isn't standardized across all TSX IME hosts yet, so `nsh-ui-sdk` currently falls back to `isComposing === true || key === "Process" || keyCode === 229`.

4. **Optional `AccessibilityRole::Status`**
   - `nsh-core 0.8.0` (`src/props.rs`) includes `Summary` and `Alert`, but not `Status` (our `StatusParts` currently maps to `AccessibilityRole::Summary`).

If you think any of these 4 small additions make sense for upstream `nsh`, I'd be happy to open small, focused PRs with tests for whichever ones you'd like!
