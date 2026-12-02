<!-- Draft reply for longbridge/nsh Discussion #3236 — FOR USER REVIEW BEFORE POSTING -->

# Draft Reply — `longbridge/nsh` Discussion #3236

Quick update on the headless UI + semantic agent-bridge exploration we've been building against `nsh 0.7.2` (`nsh-ui-sdk` v0.3.0):

### What we built and validated

We kept the repository root as a pure TSX `nshm` (`nsh.json` only, zero DOM globals, no Rust toolchain required for TSX apps) while validating the same design across both NSH runtimes:

1. **TSX `nshm` SDK (`nsh-ui-sdk` v0.3.0)**
   - Headless primitive composition (`definePrimitive`, `defineFeature`, `createParts`, O(1) `selects` part subscriptions, `PropSpec.from` parent-slot inheritance, `asleep` lazy primitives, `nsh-ui-sdk/testing` contract checks).
   - Composable behaviors (`createSelection`, `createRovingFocus` with RTL & `isComposingKeyEvent` IME guards, `createTypeahead`, `createFocusRecovery`, `createPopup` + shared nested `LayerStack` + `animatedExit`, `createReorder` + variable-size `dropIndex` pan gesture support).
   - Semantic runtime Agent Bridge (`nsh-agent/0.3`): 100-cap `snapshotPage()`, uncapped `query({ within })`, fail-fast `actBatch()` / `act()` (`expect` assertions, `"Section > Label"` + `row` + `ambiguous` targeting, stateless two-phase `confirmToken`, redacted post-action `state`, `offPage`/`reveals` retention + auto-expansion), and `observe()`.

2. **Dual-stack Rust crates (`crates/` on `nsh-core 0.7.2`) + real app dogfooding**
   - `nsh-ui-agent` (`nsh-agent/0.3` registry + `AgentChoice`/`agent_choice!` + `0o600` Unix domain socket NDJSON `IpcServer`/`IpcClient`/`IpcSession` + annotated MCP tool schemas), `nsh-ui-behaviors` (`PopupPresence`, `drop_index`), and `nsh-ui-nsh` (`Owner`-bound view-local hooks `use_agent_*`, cancellation-aware `spawn_agent_ipc`, optional `nsh-base` wrappers behind `feature = "base"`, and `watch_order`-backed `RovingFocus`).
   - Both TSX and Rust run against the same frozen `spec/agent-protocol.md` contract and shared golden JSON test fixtures (`spec/fixtures/*.json`).

### Concrete upstream gaps observed in `nsh 0.7.2`

Comparing our TSX implementation side-by-side with `nsh-core 0.7.2` in Rust (`ElementRef::focus_back`, `on_focus_in`/`on_focus_out`, and `watch_order` all already work natively in Rust!) highlighted three small additions that would make TSX and Rust achieve complete parity:

1. **Exposing `watch_order` to TSX**
   - In Rust, `nsh_core::element::watch_order` works great — our Rust `RovingFocus` uses it directly to keep items sorted in real shadow-tree order across nested groups and dynamic keyed reorders.
   - In TSX (QuickJS), `watch_order` isn't exposed yet, so JS/TSX roving focus has to fall back to mount order + explicit `order` props. Exposing a `ViewRef[]` order subscription to TSX would close this gap completely.

2. **Synchronous focus-owner query (`isFocused` / `hasFocusWithin`) & public `ElementRef::focus_back`**
   - Rust already provides `ElementRef::focus_back` (currently `#[doc(hidden)]`) and `on_focus_in` / `on_focus_out`, and TSX exposes `.focus()` / `.blur()` and `onFocus` / `onFocusIn`, but neither runtime exposes a synchronous `isFocused()` query at unmount time for focus recovery.

3. **`KeyEvent.isComposing` in TSX**
   - Exposing standard `isComposing` on TSX `KeyEvent` avoids heuristics (`key === "Process"` / `keyCode === 229`) during CJK IME composition in `typeahead` / `roving-focus` / `combobox`.

(Two lower-priority nice-to-haves we worked around cleanly in userland: a shared overlay layer order for nested `<Overlay>` Escape/outside-press dismissal, and an optional controlled host IPC hook if TSX apps ever want out-of-process `ipc-unix` agent access without a Rust wrapper.)

Happy to share any of the protocol fixtures or `nsh-core` integration details if helpful for future `nsh` / `nsh-base` work.
