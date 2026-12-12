# nsh-ui-sdk

Composable headless UI primitives, behaviors, contract testing, and a semantic runtime Agent Bridge (`nsh-agent/0.3`) for [Native Shell (NSH)](https://nsh.dev), inspired by [`vercel-labs/ui`](https://github.com/vercel-labs/ui).

**[Website & Live Web Demo →](https://realmorrisliu.github.io/nsh-ui-sdk/)** · **[Interactive Shipyard Demo →](https://realmorrisliu.github.io/nsh-ui-sdk/demo/)**

- **TSX-first package at the repo root (`v0.10.0`, `nsh >=0.9`)**: `nsh.json` only, **15 headless TSX primitives** on top of `nsh` / `nsh/base`, zero DOM globals, and zero Rust toolchain required for TSX users.
- **Native Rust workspace on crates.io (`v0.10.0`, `nsh-core 0.9.0`)**: 15 modular Headless Parts (`nsh-ui-nsh`), pure-Rust state machines (`nsh-ui-behaviors`), semantic Agent Bridge (`nsh-ui-agent`) with RFC 2104 HMAC-SHA256 single-use `confirmToken` + out-of-band host `approvalId` guardrails, release opt-in `0o600` IPC (`IpcExposurePolicy::DebugOrEnv`), and the universal `nsh-agent-mcp` server.

---

## Showcase & Live Demo

Real macOS screen recording & Retina captures of [`examples/showcase`](examples/showcase) (**Shipyard**) running natively via NSH (`nsh run`) — featuring **two live-switchable visual worlds** (`Editorial` Swiss blueprint & `macOS` native utility, Light & Dark) built on the exact same headless primitives and driven end-to-end across a **4-Act Agent Bridge (`nsh-agent/0.3`) workflow** (`SearchField` FocusRecovery, `Combobox`, custom `TagList` `PropSpec.from`, `SortableList`, `Menu`, cold-start `Dialog` & `Tabs` `offPage` auto-reveal, `[redacted]` secret scope, `hidden` debug isolation, fail-closed HMAC `confirmToken`, `expect` assertions, and live `observe()`):

<p align="center">
  <img src="docs/assets/showcase-demo.gif" alt="Recorded macOS walkthrough of nsh-ui-sdk Shipyard showcase: live 4-Act Agent Bridge execution, Combobox & Menu overlays, cold-start offPage Dialog & Security tab reveal, fail-closed HMAC confirmToken gate, and Editorial to macOS Dark live skin switch" width="100%" />
</p>

<p align="center">
  <a href="docs/assets/showcase-demo.mp4">Watch HD MP4 recording (1280×820)</a>
</p>

<p align="center">
  <img src="docs/assets/showcase-light.png" alt="NSH UI SDK Shipyard Showcase in Editorial Light skin showing Swiss blueprint styling, Cobalt active command trace, and auto-opened offPage Release Webhook Dialog on macOS" width="49%" />
  <img src="docs/assets/showcase-agent-act.png" alt="NSH UI SDK Shipyard Showcase in macOS Dark skin showing native utility layout, auto-revealed Security tab, redacted Signing API Key, confirmToken approval gate, and live observe() stream" width="49%" />
</p>

Launch the native macOS showcase, switch between **`Editorial`** and **`macOS`** skins in the top bar, and press **`Run Agent`** (interactive approval) or **`Auto Tour`** (hands-free ~22s 4-Act walkthrough):

```sh
cd examples/showcase && nsh run
```

---

## 30-Second Quickstart

### TSX (`nshm` — zero Rust toolchain required)

```sh
nsh add github:realmorrisliu/nsh-ui-sdk
```

```tsx
import { mount, signal, Text, View } from "nsh";
import { createParts } from "nsh-ui-sdk";
import { AgentScope } from "nsh-ui-sdk/agent";
import { tabs } from "nsh-ui-sdk/primitives";

const Tabs = createParts(tabs);

function App() {
  const activeTab = signal<string | null>("inbox");

  return (
    <AgentScope section="Workspace">
      <Tabs.Root
        accessibilityLabel="Workspace Tabs"
        value={activeTab()}
        onValueChange={(v) => activeTab.set(v)}
      >
        <Tabs.List class="flex-row gap-2">
          <Tabs.Tab value="inbox" label="Inbox">
            <Text>Inbox</Text>
          </Tabs.Tab>
          <Tabs.Tab value="settings" label="Settings">
            <Text>Settings</Text>
          </Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="inbox"><View /></Tabs.Panel>
        <Tabs.Panel value="settings"><View /></Tabs.Panel>
      </Tabs.Root>
    </AgentScope>
  );
}

mount(App);
```

Run the showcase & primitive contract suite:

```sh
cd examples/showcase && nsh test
```

> **AI coding agents:** Install or point your agent at [`skills/nsh-ui-sdk/SKILL.md`](skills/nsh-ui-sdk/SKILL.md) for hardened NSH TSX rules, headless primitives, and `nsh-agent/0.3` integration patterns.

### Rust (`nsh-core 0.9.0` + `nsh-agent-mcp`)

Install from [crates.io](https://crates.io/crates/nsh-ui-nsh):

```sh
cargo add nsh-ui-nsh
cargo install nsh-agent-mcp
```

Bind your UI + agent semantics in one controller:

```rust
use nsh_core::prelude::*;
use nsh_ui_agent::AgentItem;
use nsh_ui_nsh::{TabsParts, TabsPartsConfig, use_agent_root, use_part, use_tabs_parts};

fn workspace_shell() -> impl IntoElement {
    let _registry = use_agent_root();
    let active_tab = signal("inbox".to_string());

    let _tabs = use_tabs_parts(TabsPartsConfig::new(
        "workspace.tabs",
        "Workspace Tabs",
        vec![
            AgentItem::new("inbox", "Inbox"),
            AgentItem::new("settings", "Settings"),
        ],
        move || active_tab.get(),
        move |next| {
            active_tab.set(next.to_string());
            Ok(())
        },
    ));

    let tabs = use_part::<TabsParts>("workspace.tabs").expect("tabs mounted");
    tabs.bind_list(view()).children([
        tabs.bind_trigger(view(), "inbox", "Inbox"),
        tabs.bind_trigger(view(), "settings", "Settings"),
    ])
}
```

Run the headless Rust MCP demo and connect `nsh-agent-mcp`:

```sh
# Terminal 1: run the headless nsh-core demo (or pass --smoke for an automated self-check)
cargo run --manifest-path crates/Cargo.toml -p nsh-ui-nsh --example mcp_demo

# Terminal 2: attach the stdio MCP bridge
cargo run --manifest-path crates/Cargo.toml -p nsh-agent-mcp -- --socket /tmp/nsh-ui-sdk-demo.sock
```

---

## TSX Install & Exports

```sh
nsh add github:realmorrisliu/nsh-ui-sdk
```

- `nsh-ui-sdk`: `definePrimitive`, `defineFeature`, `createParts`, `usePrimitive`, `createController`, `createChange`, `createCommit`, `selects`, `subscribePart`, `withSource`, `isDismissal`
- `nsh-ui-sdk/behaviors`: `createSelection`, `createRovingFocus`, `createTypeahead`, `createFocusRecovery`, `createPopup`, `createLayerStack`, `defaultLayerStack`, `createReorder`, `computeDragDelta`, `arrayMove`, `fuzzyScore`, `fuzzyFilter`, `spatialMove`, `nearestInDirection`, `createListbox`
- `nsh-ui-sdk/agent`: `createAgent`, `AgentScope`, `WithAgent`, `useAgentBinding`, `REDACTED`
- `nsh-ui-sdk/observe`: `observe`
- `nsh-ui-sdk/primitives` (15 headless primitives): `searchField`, `tabs`, `combobox`, `sortableList`, `menu`, `dialog`, `switchControl` (also exported as `switch`), `select`, `disclosure`, `status`, `slider`, `numberField`, `accordion`, `tree`, `commandPalette`
- `nsh-ui-sdk/testing`: `checkPattern`, `assertPattern`, `checkRovingFocus`, `checkEscapeDismissal`, `checkSelectsIsolation`, `createMockViewRef`, `createKeyEvent`, `createPanEvent`

---

## Rust Crates (`crates/`) — `v0.10.0`

The repository root stays a pure TSX `nshm` (`nsh.json` only, no root `Cargo.toml`) so TSX users need no Rust toolchain. Native Rust `nsh-core 0.9.0` apps can install directly from crates.io (`cargo add nsh-ui-nsh`, `cargo install nsh-agent-mcp`) or depend on the Cargo workspace under `crates/Cargo.toml`:

- `nsh-ui-agent` (`crates/nsh-ui-agent`): Pure-Rust `nsh-agent/0.3` semantic Agent Bridge (`AgentRegistry`, `ActionContext`, cancellable `act`/`allow`, multi-listener RAII `on_settle` -> `SettleGuard`, `offPage`/`reveals` + `query({ closed: true })` fail-closed probing, first-class `pending`/`error` state keys, incremental redacted `act` `changes`, RFC 2104 HMAC-SHA256 single-use `confirmToken` + out-of-band host `approvalId` guardrails, anti-side-channel `[redacted]` masking, `0o600` Unix socket `ipc-unix` NDJSON `IpcServer`/`IpcClient`/`IpcSession` + generic `discover_sockets_in`, optional `mcp` tool schemas) with zero `nsh-core`/UI dependencies.
- `nsh-ui-behaviors` (`crates/nsh-ui-behaviors`): Pure-Rust headless UI state machines (`SelectionModel`, `Typeahead`, `Reorder`, `PopupState`/`LayerStack`, `UndoStack`, `fuzzy_score`, `spatial_move`, `ListboxEngine`) with zero `nsh-core`/UI dependencies.
- `nsh-ui-nsh` (`crates/nsh-ui-nsh`): `nsh-core 0.9.0` integration providing root bootstrap (`use_agent_root`), IPC safety helpers (`host_approval_confirm_policy`, `fail_closed_confirm_policy`, `dispatch_ipc_request`, release opt-in `spawn_agent_ipc_if_enabled` / `IpcExposurePolicy::DebugOrEnv`), **15 modular Headless Parts** under `crates/nsh-ui-nsh/src/parts/` (`use_tabs_parts`, `use_select_parts`, `use_switch_parts`, `use_dialog_parts`, `use_list_parts`, `use_input_parts` including `bind_text_input`, `use_button_parts`, `use_disclosure_parts`, `use_combobox_parts`, `use_status_parts`, `use_slider_parts`, `use_number_field_parts`, `use_accordion_parts`, `use_tree_parts`, `use_command_palette_parts` — aligned with native `nsh-core 0.9.0` `AccessibilityRole` variants, opt-in `bind_*_with_test_id` / `.with_test_id(...)`, and `pending_fn`/`error_fn`), ambient lookup (`use_part`, `use_part_in`) with automatic lazy scope flushing (`revealed.rs` + `parts_store.rs`), declarative `offPage` child mounting (`use_revealed_scope` / `use_revealed_scope_unit`), and bespoke domain control escape hatch (`register_control`).
- `nsh-agent-mcp` (`crates/nsh-agent-mcp`): Auto-reconnecting MCP stdio-to-Unix-socket server (`nsh_ping`, `nsh_snapshot`, `nsh_query`, `nsh_act`, `nsh_wait`) with generic socket discovery (`--list`, `--app <name>`, `--socket-dir`) for `nsh-agent/0.3` desktop and mobile apps.

```sh
cargo test --manifest-path crates/Cargo.toml --all-features
```

---

## Security & Guardrails Threat Model

`nsh-ui-sdk` separates **two-step intent confirmation** from **out-of-band human approval** and enforces **release opt-in IPC exposure**:

- **Two-step intent confirmation (`confirmToken` / `fail_closed_confirm_policy`)**: Mints a single-use RFC 2104 HMAC-SHA256 token (`ct2.<expiry>.<nonce>.<hmac>`) with a CSPRNG process key and anti-replay nonce tracking, returning it to the caller on `"confirmation-required"`. This prevents accidental one-shot calls and lets an MCP client intercept the prompt to ask a human, but is **not** cryptographic isolation against a prompt-injected or untrusted caller that can read the tool response and retry.
- **Out-of-band host human approval (`approvalId` / `host_approval_confirm_policy`)**: When an untrusted or remote agent must not be able to self-approve, use `AllowDecision::RequireHostApproval` (`"require-host-approval"` in TSX). The runtime returns `"pending-approval"` with an opaque `approvalId` and **no** executable token, notifies the host via `set_host_approval_hook` / `onHostApprovalRequest`, and rejects retries until the host explicitly approves in-process via `approve_request(approvalId)` (single-use; there is intentionally no IPC method to approve an `approvalId`).
- **Debug vs. Release IPC exposure (`IpcExposurePolicy::DebugOrEnv`)**: The in-memory `AgentRegistry` is safe to run in both debug and release builds, while out-of-process `0o600` same-UID Unix socket IPC (`spawn_agent_ipc_if_enabled`) defaults to `DebugOrEnv` — enabled automatically in debug builds, and disabled in packaged release builds unless opted in via `NSH_AGENT_IPC=1` or gated behind an explicit user preference with `IpcExposurePolicy::Always`.

## Dual-Track Workflow (`nsh-ui-sdk` + `nsh test --attach`)

`nsh-ui-sdk` is a **semantic runtime bridge** (structured state, `secret`/`hidden` redaction, single-use `confirmToken` + out-of-band host `approvalId`) and intentionally does **not** synthesize OS pointer/keyboard events or capture screenshots/video.

- **Dev / QA visual & input verification:** Rust `use_*_parts` provides opt-in `bind_*_with_test_id` / `.with_test_id(...)` (attaching `<testId>` and derived `<testId>.<value>` on items via `nsh-core` and publishing `AgentComponent.testId` while mounted); TSX `createParts` forwards root `testID` to derived `<testID>.<value>` / `<testID>.panel.<value>` slots. Agents can inspect semantic state via `nsh-ui-sdk` and hand `id:<testId>` directly to `nsh test --attach` when real hit-testing or screenshots are needed.
- **Production / runtime agent control:** Run `nsh-ui-sdk` standalone with in-memory `AgentRegistry` + opt-in release IPC (`IpcExposurePolicy::DebugOrEnv`, enabled via `NSH_AGENT_IPC=1` or explicit user preference) and `host_approval_confirm_policy()`.

## Specs & Notes

- [`spec/agent-protocol.md`](spec/agent-protocol.md) & [`spec/fixtures/`](spec/fixtures/): Unified `nsh-agent/0.3` protocol contract and shared TSX/Rust golden fixtures.
- [`docs/upstream-gaps.md`](docs/upstream-gaps.md): Verified `nsh 0.9.0` / `nsh-core 0.9.0` platform findings (TSX vs Rust).
- [`docs/dogfood-report.md`](docs/dogfood-report.md): `v0.9.0` production macOS dogfooding across Project M3 (`a622dc6`), Slowpage (`8e3e638`), and live `nsh-agent-mcp 0.9.0` E2E verification.
- [`docs/discussion-3236-reply.md`](docs/discussion-3236-reply.md): Draft community update for `longbridge/nsh` Discussion #3236.

## License

Apache-2.0
