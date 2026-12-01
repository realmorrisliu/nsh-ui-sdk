# Dogfooding Report — Project M3 (`apps/m3-nsh`) Integration

This report captures concrete findings from dogfooding `nsh-ui-agent` and `nsh-ui-nsh` (`v0.2.0`) inside a production Rust `nsh-core 0.7.2` desktop application (Project M3, `apps/m3-nsh`, local commit `c58c57a`) and documents the ergonomics folded back into `nsh-ui-sdk`.

---

## 1. Integration Scope & Results

- **Target app:** `apps/m3-nsh` (`nsh-core 0.7.2` desktop app with an existing `0o600` local control Unix domain socket).
- **Zero core impact:** `m3-core` remained untouched; all integration lived in `apps/m3-nsh/src/agent_bridge.rs` and `apps/m3-nsh/src/control_ipc.rs`.
- **Semantic surface:** **22 interactive controls** registered across **5 `AgentScope` sections**:
  - `Workspace` (7 controls: primary tabs with `reveals: true`, navigation sidebar disclosure, command palette query, universe query/preset, inbox/basket filters)
  - `Company` (3 controls: company view tabs, active ticker, accounting basis)
  - `Alan` (5 controls: stage mode, canvas tab, scope, pin toggle, prompt)
  - `Preferences` (4 controls: settings drawer, settings tab, language, `.secret(true)` API key)
  - `Governance` (3 controls: `Move Company Circle Tier`, `Confirm Direct WATCH -> IN Graduation`, `Remove Company From Circle`)
- **Lifecycle:** All registrations were bound to `nsh-core`'s reactive `Owner` cleanup via `provide_agent_registry`, `with_agent_scope`, `register_control`, and `register_signal_control`.
- **Safety & Four Iron Rules verification:**
  - Human Sovereignty governance transitions (`Governance` section) were `confirm`-gated and remained **fail-closed** over IPC (`allow = None`), rejecting unauthorized IPC writes with `"confirmation-denied"` before touching store state.
  - `Alan Provider API Key` was marked `.secret(true)`, redacting both `snapshot()` values and streaming `observe()` `value`/`previous` payloads to `"[redacted]"`.
  - **Multiplexed Unix socket:** `control_ipc.rs` preserved 100% backward compatibility with legacy externally tagged `AppControlRequest` / `AppControlResponse` payloads alongside `nsh-agent/0.2` NDJSON frames (identified by `"method"`) on the same `0o600` Unix socket, marshaled onto the NSH engine thread.
- **Verification:** `cargo test -p m3-nsh` passed **59/59** tests (including end-to-end Unix socket `ping`, `snapshot`, `query`, `act`, `observe` → `act` → `read_event` → `unobserve`), `cargo clippy --all-targets -- -D warnings` passed with zero warnings, and `nsh check` passed in 660 ms.

---

## 2. Friction Points Discovered & Improvements Folded Back

Dogfooding exposed four concrete ergonomic gaps in the initial v0.2.0 Rust API. All four have been folded back into `nsh-ui-sdk` while keeping 100% backward compatibility with existing call sites:

### Lesson 1: Non-serde Domain Enums & Side-Effecting Store Setters

- **What happened in M3:** Real NSH store signals frequently hold domain enums (`WorkspaceTab`, `CompanyViewTab`, `AlanStageMode`, `InboxFilter`, `UniversePreset`, `SettingsTab`) that intentionally skip `serde::Serialize` / `Deserialize`, and mutations must go through domain methods with side effects (e.g., `store.open_tab(tab)` + `animate_shell_spring()`) rather than raw `signal.set(next)`. Because `SignalControl<T>` required `T: Serialize + DeserializeOwned` and always wrote directly to `signal.try_set`, M3 had to hand-write `ComponentDescriptor` + manual `state_fn` + manual `emit_change` boilerplate for most controls.
- **Folded back (`crates/nsh-ui-nsh`):**
  - Added `MappedSignalControl<T>` (`register_mapped_signal_control` / `register_mapped_signal_control_in`) requiring only `T: Clone + 'static` with explicit `to_json` / `from_json` mappers and an optional `.on_set(...)` domain callback.
  - Added additive `.on_set(...)` and `.action_with_context(...)` hooks to existing `SignalControl<T>` as well.
  - Preserved exact single-emission `observe()` deduplication across both `act()` (`ChangeSource::Agent`) and reactive programmatic writes (`ChangeSource::Programmatic`).

### Lesson 2: Repetitive `id` Pinning & `AgentRegistry` Cloning Inside Action Closures

- **What happened in M3:** Every manual `ComponentDescriptor::action` closure that wanted to emit `ObservedChange` or `emit_commit` had to pin an explicit `.id(ids::...)`, clone `AgentRegistry` into the closure, and manually pass `id` + `current_change_source()`.
- **Folded back (`crates/nsh-ui-agent`):**
  - Added `ActionContext` (`id()`, `ref_id()`, `registry()`, `emit_change(...)`, `emit_change_with_source(...)`, `emit_commit()`) and `ComponentDescriptor::action_with_context(name, handler)` (also wired through `offPage` revealer expansion), while keeping existing `ComponentDescriptor::action(...)` 100% unchanged.

### Lesson 3: Streaming `observe` & Read-Timeout Pitfalls on Multiplexed Unix Sockets

- **What happened in M3:** `dispatch_request` handled `ping`/`snapshot`/`query`/`act`, but `observe`/`unobserve` subscription bookkeeping lived privately inside `IpcServer`. When M3 multiplexed `nsh-agent/0.2` onto its existing control socket, it had to reimplement subscription tracking — and initially hit a subtle bug where the socket's 10-second idle `read_timeout` closed active `observe` connections (`WouldBlock`/`TimedOut`) instead of staying open while subscriptions were active.
- **Folded back (`crates/nsh-ui-agent::ipc`):**
  - Extracted and exported `ipc::IpcSession` (`new`, `with_allow`, `with_dispatcher`, `with_registry_and_dispatcher`, `handle_request`, `handle_value`, `handle_line`, `run_connection`, `has_subscriptions`, `subscription_count`, `should_continue_on_read_error`).
  - `IpcServer` now delegates its own connection loop to `IpcSession`, and multiplexed sockets can reuse `handle_value` / `handle_line` / `should_continue_on_read_error` directly without duplicating subscription maps or read-timeout logic.

### Lesson 4: Target Resolution Clarity & `id` Fallback Parity

- **What happened in M3:** Integrators naturally defined stable semantic IDs (`m3.workspace.tabs`, `m3.alan.stage_mode`) on descriptors, but `find_live_entry` only matched `ref` and case-insensitive `label`. Without an explicit fallback or documented order, callers risked assuming explicit `id`s were directly addressable in `act()` and `query({ within })`.
- **Folded back (`spec/agent-protocol.md`, `crates/nsh-ui-agent`, `src/agent/registry.ts`):**
  - Standardized and implemented a strict 3-tier target resolution order across both Rust and TSX:
    1. Exact runtime `ref` (e.g., `"c1"`)
    2. Case-insensitive trimmed `label`
    3. Exact instance `id` fallback (skipping `hidden` entries)
  - Live visible entries take precedence over `offPage` entries in both stacks, covered by matching unit tests in Rust and TSX.
