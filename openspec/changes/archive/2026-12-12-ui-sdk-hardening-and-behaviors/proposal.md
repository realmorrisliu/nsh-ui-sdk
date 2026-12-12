# Proposal: UI SDK Hardening & Core Desktop Behaviors (`ui-sdk-hardening-and-behaviors`)

## Why

Following the 4-PR `nsh-agent/0.3` baseline hardening (PRs #2–#5) and a head-to-head review against `vercel-labs/ui` (`ui-sdk.dev`), three concrete, high-ROI gaps remain in `nsh-ui-sdk`:

1. **Secret side-channel leaks**: On `secret` controls, `setValue` currently compares caller-supplied `args` against `before_state` (`is_idempotent` / `did-not-take` / `ActResult.changes`), creating a value-guessing oracle; `error` messages on secret controls are emitted in plaintext; and secret controls are retained in `offPage` after unmount.
2. **Uncancellable `act` / `allow` execution**: TSX `actBatch` serializes concurrent calls on a promise chain without `AbortSignal` or `allowTimeoutMs`, so an abandoned host confirmation dialog can wedge all subsequent batches indefinitely. In Rust, multi-step `act_batch` calls cannot stop mid-batch when an IPC client disconnects or times out.
3. **Missing high-reuse behaviors & desktop primitives**: `combobox`, `select`, and `menu` duplicate highlight/filter/navigation logic (DRY violation), lack accent/case-insensitive fuzzy ranking (`fuzzyScore`) and 2D spatial keyboard navigation (`spatialMove`), and lack native headless primitives/Parts for numeric ranges (`min`/`max`/`step` already reserved in `spec/agent-protocol.md`), hierarchical `Accordion`/`Tree`, and composed `CommandPalette`.

## What Changes

Delivered sequentially across **4 small, independently reviewable PRs** (strictly following KISS, DRY, YAGNI):

- **PR A — Secret Anti-Side-Channel Hardening**:
  - Skip equality/idempotency/diff comparison on `secret` control mutations in both Rust and TSX (closing the guessing oracle).
  - Redact `error` on `secret` controls to `"[redacted]"` across `snapshot`, `act().state`, `changes`, and `observe`.
  - Stop retaining `secret` controls in `offPage` upon unmount (and never cache secret state on `declareOffPage`).
  - Add Experiment 6 proving 0% oracle distinguishability and 0% error leakage.
- **PR B — Cancellable `act` / `allow` (`AbortSignal` & Rust Cancel Token)**:
  - Add `signal?: AbortSignal` and `allowTimeoutMs?: number` to TSX `AgentActOptions`, pass `{ signal }` to `AllowCallback`, cancel queued/waiting batches cleanly without wedging the serialized queue.
  - Add `cancel: Option<&'a AtomicBool>` to Rust `ActOptions`, check between steps and reveal hops, and wire `PendingIpcRequest::is_cancelled()` in `nsh-ui-nsh/src/ipc.rs`.
  - Add Experiment 7 proving instant queue release and 0 trailing step execution on abort.
- **PR C — Core Behaviors (`fuzzyScore`, `spatialMove`, `ListboxEngine`)**:
  - Add zero-dependency `fuzzyScore` / `fuzzyFilter`, `spatialMove` / `nearestInDirection`, and unified `ListboxEngine` / `createListbox` with Rust (`nsh-ui-behaviors`) and TSX (`src/behaviors/`) parity.
  - Refactor TSX `combobox` / `select` highlight & filtering to reuse `createListbox` + `fuzzyScore` (DRY).
- **PR D — Desktop Primitives & Native Parts (`Slider`/`NumberField`, `Accordion`/`Tree`, `CommandPalette`)**:
  - Add headless Range (`Slider` / `NumberField` using `min`/`max`/`step` + `increment`/`decrement`), hierarchical `Accordion` & `Tree` (with `offPage`/`reveals` integration), and composed `CommandPalette` (`Dialog` + `Input` + `ListboxEngine` + `fuzzyScore`) across TSX primitives and Rust `nsh-ui-nsh` Parts, verified in Showcase tests.

## Capabilities

### New Capabilities
- `secret-side-channels`: Eliminates equality/oracle leaks, `error` text leakage, and `offPage` retention for `secret` controls across Rust and TSX.
- `cancellable-act`: Adds cooperative cancellation (`AbortSignal` + timeout in TSX, `AtomicBool` cancel flag in Rust/IPC) to `act`/`actBatch` and `allow`.
- `core-behaviors`: Adds pure-logic `fuzzyScore`/`fuzzyFilter`, `spatialMove`/`nearestInDirection`, and shared `ListboxEngine` across Rust and TSX.
- `desktop-primitives`: Adds Range (`Slider`/`NumberField`), hierarchical `Accordion`/`Tree`, and composed `CommandPalette` across TSX primitives and Rust Parts.

### Modified Capabilities
- None (extends existing `nsh-agent/0.3` protocol and behavior libraries backward-compatibly).

## Impact

- **Protocol & Fixtures**: `spec/agent-protocol.md`, `spec/fixtures/guardrails.json`.
- **Rust Crates**: `crates/nsh-ui-agent`, `crates/nsh-ui-behaviors`, `crates/nsh-ui-nsh`.
- **TSX SDK & Showcase**: `src/agent/`, `src/behaviors/`, `src/primitives/`, `examples/showcase/`.
- **Explicit Non-Goals (YAGNI)**: No Web/DOM adapters, no WebMCP, no userland virtualizer (delegated to `nsh-core`), no `DatePicker`/`Calendar`, no compiler-injected `source: "file:line"`.
