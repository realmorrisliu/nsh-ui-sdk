# Design: UI SDK Hardening & Core Desktop Behaviors

## Context

`nsh-ui-sdk` provides a unified headless UI behavior layer and `nsh-agent/0.3` semantic bridge across Rust (`nsh-core 0.9.0`) and TSX (Hardened QuickJS). After landing PRs #2–#5 (security guardrails, `pending`/`error`/`changes`, `nsh_wait`, `testId` seam), we want to adopt the three highest-value engineering lessons from `vercel-labs/ui` without introducing Web/DOM bloat or over-engineered state machines.

## Goals / Non-Goals

**Goals:**
- Close all secret value side-channels (mutation verification oracle, plaintext `error` leakage, `offPage` retention) with strict Rust/TSX parity.
- Guarantee `act` / `actBatch` / `allow` never wedge queues or keep mutating UI after caller cancellation or IPC disconnect.
- Extract shared pure-logic behaviors (`fuzzyScore`, `spatialMove`, `ListboxEngine`) with identical semantics in Rust and TSX, reducing duplication across collection primitives.
- Ship high-reuse native desktop controls (`Slider`/`NumberField`, `Accordion`/`Tree`, `CommandPalette`) built directly from those behaviors.

**Non-Goals:**
- Browser/DOM bindings (`data-agent-*`, `MutationObserver`, WebMCP).
- Userland virtual scrolling or calendar/date-picker localization engines.
- Re-introducing `AgentHistory` undo machinery.

## Decisions

### 1. Secret Anti-Side-Channel Policy (PR A)
- **No equality oracle on writes**: In `infer_state_mutation` / `inferStateMutation`, if `is_secret` is true for the target entry, treat mutations on redacted keys (`value`, `values`, `query`, `checked`, `pressed`) as `verifiable: false, is_idempotent: false`. In `act_batch` silent-diff synthesis, skip synthesizing diff events for secret controls when no explicit event was emitted (so guessing the current value vs a wrong value produces identical `{ ok: true, changes: [] }` behavior when a handler is silent, and identical redacted output when a handler emits).
- **Error redaction**: In `serialize_entry`, `emit_change`, and `act_batch` diffing, when `is_secret` is true and `error` is non-empty, replace `error` with `"[redacted]"`. In `evaluate_expect_step`, comparing against a secret control's redacted fields compares against `"[redacted]"` (already serialized), never against raw secret values.
- **No `offPage` retention for secret controls**: When an entry with `is_secret == true` unmounts, skip `offPage` retention completely (in both `unregister_entry` in Rust and `handleEntryUnmount` in TSX).

### 2. Cooperative Cancellation (`AbortSignal` & `AtomicBool`) (PR B)
- **TSX (`src/agent/registry.ts`)**:
  - Extend `AllowCallback` backward-compatibly: `(req: AgentActionRequest, context?: { signal: AbortSignal }) => ...`.
  - Extend `AgentActOptions`: `signal?: AbortSignal`, `allowTimeoutMs?: number` (optional; default `300_000` when `allow` returns a Promise or explicit `allowTimeoutMs` is provided — wait: keep default bounded timeout only when `allowTimeoutMs` is specified or on agent-level `setAllowTimeoutMs`, defaulting to `300_000` ms so existing synchronous/fast async callers are unaffected and abandoned modals always time out!).
  - Check `signal.aborted` BEFORE entering the serialized queue (`withSerializedBatch`), BEFORE each step, DURING `authorizeActionDecision` (racing `allow(req, { signal: stepSignal })` against `stepSignal` abort), and BEFORE invoking handlers after async `allow` / `expandRevealChain`.
  - On abort/timeout: abort the per-step `AbortController` passed to `allow`, return `{ ok: false, ref, action, error: "canceled", detail: "Aborted" }` (or `"Authorization timed out"`), set `stoppedAt`, and release the batch queue immediately.
- **Rust (`crates/nsh-ui-agent/src/registry.rs`, `crates/nsh-ui-nsh/src/ipc.rs`)**:
  - Add `pub cancel: Option<&'a AtomicBool>` to `ActOptions<'a>`.
  - Check `options.cancel.is_some_and(|c| c.load(Ordering::Acquire))` before each step in `act_batch` and before each hop in `expand_reveal_chain`, failing fast with `AgentErrorCode::Canceled` (`detail: "Canceled"`).
  - In `crates/nsh-ui-nsh/src/ipc.rs`, expose `PendingIpcRequest::cancel_flag(&self) -> &Arc<AtomicBool>` and pass `Some(flag.as_ref())` into `ActOptions.cancel` during `dispatch_ipc_request`.

### 3. Pure-Logic Shared Behaviors (PR C)
- **`fuzzyScore(text, query) -> f64` (`[0.0, 1.0]`)**:
  - Empty/whitespace query returns `1.0`.
  - Case-insensitive + ASCII-diacritic folding (e.g. `é -> e`) using a small, zero-dependency lookup/normalization helper.
  - Ranked tiers: exact match (`1.0`) > prefix match (`0.85–0.99`) > word-boundary match (`0.65–0.84`) > contiguous substring (`0.45–0.64`) > ordered subsequence (`0.10–0.44`) > no match (`0.0`).
  - `fuzzyFilter(items, query, getText)` filters `score > 0` and sorts stably by descending score.
- **`spatialMove` / `nearestInDirection(from, candidates, direction)`**:
  - Pure geometry over `{ x, y, width, height }` rectangles and unit direction `Left | Right | Up | Down`.
  - Candidates whose center does not lie strictly in the target half-plane are excluded.
  - Primary-axis cone preference: candidates inside the 45° cone (`lateral <= primary`) rank strictly ahead of off-cone candidates; within each tier minimize `primary + 2.0 * lateral` (Euclidean/weighted distance), breaking ties deterministically.
- **`ListboxEngine` / `createListbox`**:
  - Encapsulates filtered item list (`query` + pluggable `filter` defaulting to `fuzzyScore`), active `highlighted` key, disabled-item skipping, `move(Next | Prev | First | Last | PageUp | PageDown)`, optional `loop`, and `focusMode: "real" | "virtual"`.
  - Refactors TSX `combobox` and `select` to delegate filtering/highlighting to `createListbox`, eliminating duplicated code.

### 4. Composed Desktop Primitives & Native Parts (PR D)
- **Range (`Slider` / `NumberField`)**:
  - Shared numeric clamping/stepping logic (`min`, `max`, `step`, `increment`, `decrement`, `setValue`) in both TSX (`src/primitives/range.ts` exporting `slider` and `numberField`) and Rust (`crates/nsh-ui-nsh/src/parts/slider.rs` or `range.rs` exporting `use_slider_parts` / `use_number_field_parts`).
  - Full `AgentComponent` state projection (`value`, `min`, `max`, `step`, `disabled`, `pending`, `error`) and agent actions (`setValue`, `increment`, `decrement`).
- **`Accordion` & `Tree`**:
  - `Accordion`: multi-section disclosure (`multiple?: boolean`, `collapsible?: boolean`, `openValues: string[]`) with `reveals: true` so collapsed sections integrate with `offPage` retention and auto-reveal.
  - `Tree`: hierarchical node navigation (`expanded: string[]`, `selected: string | null`, `ArrowRight` expand/first-child, `ArrowLeft` collapse/parent, `Home`/`End`, typeahead) in both TSX (`src/primitives/tree.ts` + `accordion.ts`) and Rust (`crates/nsh-ui-nsh/src/parts/accordion.rs` + `tree.rs`).
- **`CommandPalette`**:
  - Composed cleanly from `Dialog` + `Input` + `ListboxEngine` + `fuzzyScore` (zero duplicated popup/focus/filtering logic!), exposed as a TSX primitive (`src/primitives/command-palette.ts`) and Rust Parts controller (`crates/nsh-ui-nsh/src/parts/command_palette.rs`).

## Risks / Trade-offs

- **Secret `did-not-take` suppression**: A broken controlled secret input that ignores `setValue` will no longer report `did-not-take`, by design—preventing an equality oracle takes strict security priority over mutation verification on secret fields (matching `vercel-labs/ui`).
- **PR sizing discipline**: Each PR stays bounded (~200–650 lines) with its own focused tests and CI run before merging to `main`.
