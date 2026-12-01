# Observed Upstream Gaps in `nsh 0.7.2`

Concrete platform findings gathered while implementing `nsh-ui-sdk` v0.1.0–v0.2.0 against `nsh 0.7.2` (`longbridge/nsh` Discussion #3236):

1. **TSX access to `nsh_core::element::watch_order`**
   - Rust `nsh-base` uses `nsh_core::element::watch_order` so `roving.rs` tracks dynamic items in true layout/tree order across conditional mounts and moves.
   - On the TSX side (`nsh` / QuickJS), `watch_order` is not exposed, so `nsh-ui-sdk` falls back to mount registration sequence + optional `order` props (`src/nsh/order.ts`). Reordering items inside `<Each>` or dynamically inserting earlier siblings without an `order` prop cannot automatically reflect tree order.

2. **Focus owner introspection for `createFocusRecovery`**
   - `ViewRef` exposes `.focus()` and `.blur()`, and elements receive `onFocus` / `onBlur`, `onFocusIn` / `onFocusOut`, but there is no platform-agnostic way to query whether a `ViewRef` currently holds focus at unmount time (equivalent to `document.activeElement`) when a sibling or imperative action unmounts it without a prior focus event.
   - `createFocusRecovery` works around this via explicit `noteFocus` tracking and press-triggered recovery.

3. **`ViewRef` programmatic accessibility & testing introspection**
   - `nsh-testing` inspects `AccessibilityNode` from the headless/native tree, while in-app TSX code has no read API over a subtree's live `AccessibilityNode` or label text.
   - `nsh-ui-sdk` bridges this cleanly with `<AgentScope>` (NSH `context()`) and explicit `accessibilityLabel` / `label` props, which is deterministic across iOS/Android/macOS/Windows/Linux/TUI/Web, though bridging `nsh/base` components currently requires a thin `<WithAgent>` wrapper unless `nsh/base` components optionally emit semantic registrations.

4. **Conditional subtree unmounting (`<If>`) vs `offPage` agent discovery**
   - Unlike browser DOM `display: none` or `hidden` attributes that keep inactive panels inspectable in the tree, NSH `<If>` completely unmounts inactive panels (such as inactive `Tabs.Panel` subtrees).
   - `nsh-ui-sdk` v0.2.0 addresses this with `<AgentScope revealBy={...} revealValue={...}>` (and automatic reveal scoping on `reveals: true` primitives in `createParts`): once visited, unmounted controls inside a still-mounted revealer are retained as lightweight `offPage: true` snapshot stubs and automatically re-mounted by `agent.act()`, reclaiming their original `ref` on mount. Unvisited panels remain discoverable via the parent's `reveals: true` flag.

5. **Nested `<Overlay>` dismissal stack**
   - NSH `<Overlay>` delivers `onCancel` (Escape) and `onPressOutside` per overlay instance without a TSX-readable global layer stack order.
   - `nsh-ui-sdk` v0.2.0 adds an explicit shared popup layer stack in `src/behaviors/popup.ts` so nested overlays (e.g., a `Combobox` inside a `Dialog` or `Popover`) dismiss strictly top-most first.

6. **Out-of-process `ipc-unix` server transport in Hardened QuickJS**
   - Hardened QuickJS TSX apps do not expose a Unix domain socket listener API to JS userland.
   - To keep TSX and Rust apps interoperable, `spec/agent-protocol.md` (`nsh-agent/0.2`) freezes a single JSON protocol and `ipc-unix` NDJSON wire envelope backed by shared golden fixtures (`spec/fixtures/*.json`), enabling in-process TSX usage today and native `ipc-unix` socket hosting in Rust (`crates/nsh-ui-agent`) without protocol divergence.
