# Dogfooding Report — `nsh-ui-sdk v0.9.0` on Production macOS Apps

This report captures concrete results and architectural lessons from dogfooding `nsh-ui-sdk` (`nsh-agent/0.3`, `nsh-core 0.8.0`) across two production macOS desktop applications — **Project M3** (`thinksmart-systems/m3`) and **Slowpage** (`thinksmart-systems/slowpage`) — alongside live end-to-end verification through `nsh-agent-mcp 0.9.0`.

---

## 1. Production Adoption Summary (`nsh-core 0.8.0` on macOS)

| App | Repo & Verified Commit | Integration Footprint | Semantic Coverage | Verification |
| --- | --- | --- | --- | --- |
| **Project M3** (`m3-nsh`) | `thinksmart-systems/m3` (`main` `a622dc6`) | `agent_bridge.rs` shrunk from **~1,000+ lines → 59 lines** | **22/22 controls** using Headless Parts + `use_part` + `use_revealed_scope_unit`; zero `revealed.sync()`, zero custom `PartsContext` / `SyncFn`, zero legacy `inline.rs` calls | **61/61** `m3-nsh` tests + live `nsh-agent-mcp 0.9.0` E2E passed |
| **Slowpage** | `thinksmart-systems/slowpage` (`main` `8e3e638`) | `agent_bridge.rs`: **220 production lines** | **15 snapshot components** using Parts (`TabsParts`, `SelectParts`, `SwitchParts`, `InputParts::bind_text_input`, `ButtonParts`, `StatusParts`) + **3 domain-specific reader controls** (`reader-navigation`, `reader-notes`, `library-books`) via `register_control`; zero legacy `inline.rs` calls | **9/9** CI tests + live `nsh-agent-mcp 0.9.0` E2E passed |

---

## 2. Project M3 (`thinksmart-systems/m3`, `main` `a622dc6`)

### Before (`v0.2.0` shadow-RPC integration) vs. After (`v0.9.0` Headless Parts)

- **Boilerplate reduction:** During the initial `v0.2.0` (`c58c57a`) integration on `nsh-core 0.7.2`, M3 carried a ~1,000+ line `agent_bridge.rs` duplicating control registration, manual `state_fn` / `emit_change` closures, custom `PartsContext` / `SyncFn` plumbing, and manual `revealed.sync()` calls alongside the real UI views.
- **After upgrading to `v0.9.0` (`a622dc6` on `nsh-core 0.8.0`):**
  - `agent_bridge.rs` shrunk to **59 lines**.
  - **22/22 controls** across M3's sections (`Workspace`, `Company`, `Alan`, `Preferences`, `Governance`) bind directly via `use_*_parts` controllers, ambient `use_part` lookup, and `use_revealed_scope_unit` for conditional/overlay subtrees.
  - Zero `revealed.sync()`, zero custom `PartsContext` / `SyncFn`, and zero legacy `inline.rs` calls remain.
  - **Safety & Four Iron Rules:** Governance transitions remain `confirm`-gated and fail-closed over IPC (`fail_closed_confirm_policy` + two-phase HMAC `confirmToken`), and `.secret(true)` redacts credentials to `"[redacted]"` in both `snapshot()` and `observe()` streams.
  - **Verification:** **61/61** `m3-nsh` tests and live `nsh-agent-mcp 0.9.0` E2E passed on macOS.

---

## 3. Slowpage (`thinksmart-systems/slowpage`, `main` `8e3e638`)

- **Scope:** Second independent production `nsh-core 0.8.0` macOS app adopting `nsh-ui-sdk v0.9.0` (`agent_bridge.rs`: **220 production lines**).
- **Hybrid Parts + Domain Escape Hatch pattern:**
  - **15 snapshot components** built directly on `nsh-ui-nsh::parts` (`TabsParts`, `SelectParts`, `SwitchParts`, `InputParts::bind_text_input`, `ButtonParts`, `StatusParts`) with zero legacy `inline.rs` calls.
  - **3 bespoke domain-specific reader controls** (`reader-navigation`, `reader-notes`, `library-books`) registered cleanly through the `register_control` escape hatch under `with_agent_scope`.
  - Demonstrates that standard controls stay zero-boilerplate via Headless Parts while rich domain widgets (`reader-*`, `library-books`) keep custom actions/state without fighting the abstraction.
- **Verification:** **9/9** CI checks and live `nsh-agent-mcp 0.9.0` E2E passed on macOS.

---

## 4. Evolution Folded Back into `nsh-ui-sdk v0.9.0`

Dogfooding across M3 and Slowpage drove the `v0.2.0` → `v0.9.0` architecture in `crates/nsh-ui-nsh`:

1. **10 Modular Headless Parts (`crates/nsh-ui-nsh/src/parts/`):**
   - `use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`, `use_list_parts`, `use_input_parts` (with `bind_text_input`), `use_button_parts`, `use_disclosure_parts`, `use_combobox_parts`, and `use_status_parts`.
   - Each hook creates a single controller uniting `AgentRegistry` registration (`auto_observe: true`), accessibility metadata, native `RovingFocus` / `FocusScopeHandle`, and `ChangeSource::Pointer` user-event emission.
   - Legacy overlapping helpers in `crates/nsh-ui-nsh/src/inline.rs` are marked `#[deprecated(since = "0.9.0")]`.

2. **Ambient Parts Store + Lazy Scope Flush (`parts_store.rs` + `revealed.rs`):**
   - Each `use_*_parts` call publishes its controller into the thread-local ambient store keyed by `(registry.instance_id(), TypeId::of::<T>(), id)` with generation-guarded `cleanup`.
   - Child views retrieve controllers with `use_part` / `use_part_in` — eliminating custom `PartsContext` / `SyncFn` structs.
   - If a part is requested before a dynamic `use_revealed_scope` / `use_revealed_scope_unit` effect has mounted it, `use_part_in` automatically flushes pending revealed scopes for that registry, eliminating manual `revealed.sync()` calls.

3. **One-Line Root Bootstrap & Fail-Closed Two-Phase IPC (`agent.rs` + `ipc.rs`):**
   - `use_agent_root()` initializes and provides the root `AgentRegistry`.
   - `fail_closed_confirm_policy` + `dispatch_ipc_request` enforce two-phase HMAC `confirmToken` verification over `0o600` Unix sockets while preserving custom domain request multiplexing via `IpcSession`.
   - `register_control` remains the clean escape hatch for bespoke domain widgets (`reader-navigation`, `reader-notes`, `library-books`).

4. **End-to-End `nsh-agent-mcp 0.9.0` Verification:**
   - Verified live stdio-to-Unix-socket MCP round-trips (`nsh_snapshot`, `nsh_query`, `nsh_act`) against both M3 and Slowpage on macOS, covering `offPage` auto-reveal, `[redacted]` secret masking, and fail-closed `confirmToken` retry flows.
