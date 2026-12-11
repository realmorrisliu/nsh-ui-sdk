# NSH UI SDK — Unified Agent Protocol Specification

- **Protocol identifier:** `nsh-agent/0.3`
- **Specification version:** `0.3.0`
- **Scope:** Shared contract for both the TSX runtime (`nsh-ui-sdk/agent`, `nsh-ui-sdk/observe`) and future Rust crates (`crates/nsh-ui-agent`) over in-process calls and `ipc-unix` NDJSON transport.

---

## 1. Design Principles

1. **Semantic, zero-DOM surface:** Agents interact with named semantic controls (`tabs`, `combobox`, `search-field`, `sortable-list`, `switch`, `button`, etc.) rather than pixel coordinates or DOM selectors.
2. **Cross-language parity:** Every JSON object, field name, redaction rule, synonym mapping, and error code defined here is identical across TSX and Rust implementations.
3. **Fail-closed safety:** `secret`, `hidden`, `confirm`, `closed`, and `disabled` guardrails are enforced inside the runtime before any state mutation or revealer navigation occurs.
4. **Deterministic refs:** Each mounted component receives a sequential runtime ref (`c1`, `c2`, …). When a component inside a revealer unmounts and is later re-mounted via the same revealer slot, it reclaims its prior `ref` so agents can hold refs across tab/panel switches.

---

## 2. Core Data Types

### 2.1 `AgentItem`

Structured option/row entry exposed by collection or selection controls (`tabs`, `combobox`, `sortable-list`, `select`, etc.).

```json
{
  "value": "rust",
  "label": "Rust",
  "disabled": false
}
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `value` | `string` | Yes | Canonical option/item key passed to actions such as `setValue` or `move`. |
| `label` | `string` | Yes | Human-readable display label (also accepted by `closed` option resolution, case-insensitively). |
| `disabled` | `boolean` | No | When `true`, the option cannot be selected by `act()`. May be omitted when `false`. |

---

### 2.2 `AgentComponent`

Serialized representation of a single semantic UI control returned by `snapshot()` and `query()`.

```json
{
  "ref": "c2",
  "component": "tabs",
  "label": "Main Tabs",
  "section": "Workspace",
  "reveals": true,
  "value": "general",
  "items": [
    { "value": "general", "label": "General", "disabled": false },
    { "value": "security", "label": "Security", "disabled": false }
  ],
  "actions": ["setValue"]
}
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `ref` | `string` | Yes | Ephemeral runtime handle (`"c1"`, `"c2"`, …). Preserved across `offPage` retention and re-mount. |
| `component` | `string` | Yes | Kebab-case semantic component kind (e.g. `"tabs"`, `"combobox"`, `"search-field"`, `"sortable-list"`, `"switch"`, `"button"`). |
| `label` | `string` | No | Accessible name. Resolution order: `options.accessibilityLabel` → `options.label` → `agent.label(options, state)` → first slot `props.accessibilityLabel`. Omitted when empty/absent. |
| `testId` | `string` | No | Optional stable `nsh test` `testID` bound onto the underlying NSH element (automatically populated from `part_id` in Rust `use_*_parts` and from `testID` in TSX `createParts`). Enables dual-track dev workflows bridging semantic snapshots to `nsh test --attach` (`id:<testId>` / `id:<testId>.<option>`). Omitted when absent. |
| `section` | `string` | No | Hierarchical section path from enclosing `<AgentScope section="...">` boundaries, joined with `" > "` (e.g. `"Settings > Billing"`). Omitted when unscoped. |
| `row` | `string` | No | Optional row identifier from enclosing `<AgentScope row="...">` or component metadata used to disambiguate repeated controls inside list/table rows. Omitted when absent. |
| `confirm` | `string` | No | Human-readable confirmation prompt inherited from `<AgentScope confirm="...">` or target `confirm`. Present iff explicit approval is required before `act()` may execute. |
| `offPage` | `boolean` | No | `true` when the component is currently unmounted because an enclosing revealer (`reveals: true`) switched away, and its last snapshot was retained. Omitted when live/mounted. |
| `reveals` | `boolean` | No | `true` when activating or switching this component's state mounts/unmounts descendant subtrees (e.g. `tabs`, `accordion`, `collapsible`). Omitted when `false`. |
| `items` | `AgentItem[]` | No | Up to **25** items for collection controls. Omitted when empty/absent. |
| `more` | `number` | No | Count of omitted items beyond the 25-item cap (`totalItems - 25`). Omitted when `totalItems <= 25`. Use `query({ within, text })` to search the full uncapped list. |
| `text` | `string[]` | No | Optional readable text lines exposed by `agent.text(state, api)`. Replaced with `["[redacted]"]` when `secret` is active. Omitted when empty. |
| `actions` | `string[]` | Yes | Canonical callable action names. MUST be `[]` when the component is `disabled`. On `offPage: true` entries, retains the last known action list. |
| `[state]` | `unknown` | No | Top-level state properties serialized from store/options/external state. Standard keys: `value`, `values`, `checked`, `pressed`, `open`, `query`, `order`, `disabled`, `pending`, `error`, `multiple`, `placeholder`, `min`, `max`, `step`. `pending` is emitted when `true` (omitted when `false`, normalized to `false` in `expect`); `error` is emitted when non-empty string (omitted when empty/absent, normalized to `null` in `expect`). Keys with value `undefined` are omitted. |

#### Redaction Rule (`"[redacted]"`)

A component is **secret** if ANY of the following hold:
- Enclosed in `<AgentScope secret>`
- `agent.secret === true` (primitive definition)
- `external.secret === true` (`WithAgent` / `useAgentBinding`)
- `options.masked === true`

When secret:
1. In `snapshot()` and `query()`, the state keys `value`, `values`, `query`, `checked`, and `pressed` MUST be replaced with the literal string `"[redacted]"` (if present/defined).
2. In `snapshot()` and `query()`, `text` (if non-empty) MUST be replaced with `["[redacted]"]`.
3. In `observe()` / `subscribe()`, both `ObservedChange.value` and `ObservedChange.previous` MUST be replaced with `"[redacted]"`.
4. `act()` MAY still write new values (e.g., typing a secret), subject to all other guardrails, while continuing to redact any resulting snapshot or observed change.

#### Hidden Rule

A component is **hidden** if ANY of the following hold:
- Enclosed in `<AgentScope hidden>`
- `external.hidden === true`
- `agent.shown(state)` returns `false`

When hidden:
1. MUST be omitted from `snapshot()` and `query()`.
2. MUST NOT be addressable by `act()` (returns `"not-found"`).
3. MUST NOT emit `ObservedChange` events to `observe()` / `subscribe()`.
4. MUST NOT be retained as an `offPage` entry when unmounted.

---

### 2.3 `AgentSnapshotOptions` & `SnapshotResult`

```json
{
  "section": "Workspace",
  "includeOffPage": true,
  "limit": 100
}
```

| Field | Type | Default | Semantics |
| --- | --- | --- | --- |
| `section` | `string` | `undefined` | Case-insensitive substring filter matched against `AgentComponent.section`. |
| `includeOffPage` | `boolean` | `true` | When `false`, excludes retained `offPage: true` entries from the returned array. |
| `limit` | `number` | `100` | Maximum top-level components to return (`0` means unlimited). When omitted components exceed `limit`, `snapshotPage()` / IPC `snapshot` include `more: total - limit`. |

---

### 2.4 `AgentQueryOptions` and `AgentQueryResult`

#### Request (`AgentQueryOptions`)

```json
{
  "within": "c3",
  "text": "swi",
  "component": "combobox",
  "section": "Stack",
  "includeOffPage": true
}
```

| Field | Type | Semantics |
| --- | --- | --- |
| `within` | `string` | Target `ref` (exact match), case-insensitive trimmed `label`, or exact instance `id` fallback (in that precedence order). When set, locates that single component (live first, then `offPage` if `includeOffPage !== false`) and filters its **uncapped** `items` by `text` (case-insensitive substring match against `item.label` or `item.value`). Returns `{ components: [target], items: filtered }` or `{ components: [], items: [] }` if not found. |
| `text` | `string` | When `within` is omitted, case-insensitive substring matched against `ref`, `component`, `label`, `section`, and `text[]`. |
| `component` | `string` | Case-insensitive exact match against `AgentComponent.component`. |
| `section` | `string` | Case-insensitive substring match against `AgentComponent.section`. |
| `includeOffPage` | `boolean` | Defaults to `true`. Passed to underlying snapshot lookup. |
| `closed` | `boolean` | Defaults to `false`. When `true`, invokes any registered host closed-probe hook (`set_closed_probe_hook` / `onClosedProbe`) and probes only host-authorized, explicitly opt-in (`probe_closed: true` / `probeClosed: true`) non-confirm, non-disabled, visible `reveals: true` controls (temporarily mounting inactive tabs/disclosures under `source: "programmatic"` and immediately restoring their prior state) so cold-start unmounted subtrees are retained as `offPage: true` before filtering. Non-opt-in, host-denied, confirm-gated, disabled, and hidden revealers are strictly never probed. |

#### Result (`AgentQueryResult`)

```json
{
  "components": [ /* AgentComponent[] */ ],
  "items": [ /* AgentItem[] — present when `within` was specified */ ]
}
```

---

### 2.5 `AgentStep` and `AgentStepResult`

#### Step (`AgentStep`)

```json
{
  "ref": "Main Tabs",
  "action": "select",
  "args": ["security"]
}
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `ref` | `string` | Yes | Target identifier resolved in strict precedence order: (1) exact runtime `ref` (e.g. `"c2"`), (2) `"Section > Label"` hierarchical path (exact section match then suffix/fuzzy match), (3) case-insensitive trimmed `label`, (4) exact instance `id` fallback. Live visible entries take precedence over `offPage` entries; multiple non-ref matches fail with `"ambiguous"`. |
| `row` | `string` | No | Optional case-insensitive filter matched against `AgentComponent.row` to disambiguate repeated controls across rows. |
| `action` | `string` | Yes | Canonical action name (e.g. `"setValue"`, `"setOpen"`, `"move"`), `"expect"` assertion, or supported synonym (`"open"`, `"close"`, `"show"`, `"hide"`, `"toggle"`, `"select"`). |
| `args` | `unknown[]` | No | Positional arguments passed to the action. Defaults to `[]`. For `"expect"`, either `[expectedMap]` (e.g. `[{ "checked": true }]`) or `[key, expected]`. |
| `confirmToken` | `string` | No | Short-lived, single-use, process-keyed RFC 2104 HMAC-SHA256 token (`ct2.<expiry>.<nonce>.<hmac>`) approving one specific `(ref, action, args, confirm)` invocation in two-phase intent confirmation flows. |
| `approvalId` | `string` | No | Opaque host out-of-band approval handle (`apr_<hex>`) returned from an earlier `"pending-approval"` result; executes once only after the host explicitly approves it in-process. |

#### Result (`AgentStepResult`)

```json
{
  "ok": true,
  "ref": "c7",
  "action": "setChecked",
  "state": {
    "checked": true
  }
}
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `ok` | `boolean` | Yes | `true` if the step succeeded and settled cleanly; `false` otherwise. |
| `ref` | `string` | Yes | Resolved component `ref` (or the original `step.ref` when `"not-found"` / `"ambiguous"`). |
| `action` | `string` | Yes | The requested `step.action` echoed back for 1:1 correlation with input steps. |
| `error` | `string` | When `ok: false` | Canonical error code (see §2.6) or thrown exception message string. Omitted when `ok: true`. |
| `detail` | `string` | No | Human-readable context (e.g. ambiguity candidates list, `expect` mismatch details, confirmation prompt, or token rejection reason). Omitted when absent. |
| `confirmToken` | `string` | When `error === "confirmation-required"` | Minted single-use `ct2.<expiry>.<nonce>.<hmac>` HMAC-SHA256 token bound to the resolved action and arguments for two-phase intent confirmation. |
| `approvalId` | `string` | When `error === "pending-approval"` | Opaque out-of-band host approval handle (`apr_<hex>`) with **no** executable token; caller cannot self-approve until the host approves it in-process. |
| `state` | `object` | No | Redacted post-action state snapshot captured from the target component when `ok: true` and still mounted. Omitted on failure or unmount. |

---

### 2.6 Canonical Error Codes

| Error Code | Meaning |
| --- | --- |
| `"not-found"` | No visible (live or `offPage`) component matches `step.ref` (after optional `row` filter), OR an `offPage` component could not be re-mounted after expanding its revealer chain. |
| `"ambiguous"` | A `"Section > Label"` or `label` target matched more than one component after applying any `row` filter; `detail` lists candidate `ref`s. |
| `"disabled"` | The target component is currently disabled. |
| `"unsupported-action"` | Neither `step.action` nor any applicable synonym resolves to a method in the component's `actions` list. |
| `"invalid-option:<value>"` | Component is `closed: true` and `<value>` is missing from or disabled in `items`. |
| `"confirmation-required"` | Action requires confirmation and two-phase confirmation is active (without a supplied `confirmToken`); response includes a single-use `confirmToken` and `detail` prompt. |
| `"pending-approval"` | Action requires out-of-band host human approval (`AllowDecision::RequireHostApproval` / `"require-host-approval"`). Response includes opaque `approvalId` and `detail` prompt, with **no** `confirmToken`; retrying before host approval stays `"pending-approval"`. |
| `"confirmation-denied"` | Target has `confirm` set and was denied (missing policy / denied / invalid, expired, mismatched, or replayed `confirmToken` / denied or unknown `approvalId`). |
| `"expectation-failed"` | An `"expect"` assertion step did not match the serialized redacted state (`detail` describes expected vs actual). |
| `"denied"` | Target does not have `confirm`, but authorization policy denied execution. |
| `"canceled"` | The invoked action returned `false` (e.g., `on<Key>Change` called `details.cancel()`). |
| `"did-not-take"` | Post-action settle verification detected that a state-mutating action returned without throwing or returning `false`, was not an idempotent no-op to the same value, and the target remained mounted, yet neither its state/store version changed nor a commit occurred (e.g. a controlled parent silently ignored `on<Key>Change`). |

---

### 2.7 Action Synonyms

When `step.action` is already present in the component's native `actions` list, the native method is invoked directly (native precedence). Otherwise, the runtime resolves canonical synonyms in the following order:

| Requested Action | Target Action(s) Checked | Resolved Call |
| --- | --- | --- |
| `"open"` | `"setOpen"` | `setOpen(true)` |
| `"show"` | `"setOpen"` | `setOpen(true)` |
| `"close"` | `"setOpen"` | `setOpen(false)` |
| `"hide"` | `"setOpen"` | `setOpen(false)` |
| `"toggle"` | `"setOpen"` → `"setChecked"` → `"setPressed"` (first available) | `setOpen(!open)` / `setChecked(!checked)` / `setPressed(!pressed)` |
| `"select"` | `"setValue"` | `setValue(...args)` |

- Authorization callbacks (`allow(request)`) receive the **resolved canonical** `action` and `args` (so policy guards inspect `setOpen([true])` rather than ambiguous `toggle([])`).
- `AgentStepResult.action` echoes the **original** `step.action`.

---

### 2.8 `offPage` Retention & Automatic `reveals` Expansion

1. **Marking reveal boundaries:**
   - Components rendered inside a `reveals: true` parent slot (such as `Tabs.Panel`) inherit a reveal binding `{ revealer, value, action? }` via `<AgentScope revealBy={...} revealValue={...} revealAction={...}>` (automatic inside `createParts` for `reveals: true` primitives with `present` slots, or explicit in user JSX / `captureScopeFor`).
   - Nested revealers form an ordered `revealChain` from outermost to innermost.
2. **Retention on unmount:**
   - When a visible (`!hidden`) component with a non-empty `revealChain` unmounts AND its immediate revealer still exists (live or itself `offPage`), the registry retains a lightweight `offPage: true` snapshot entry storing:
     - The last serialized `AgentComponent` (with `offPage: true` and all redactions already applied)
     - The `revealChain` (`revealerRef` / `revealerId` + `revealValue` + `revealAction`)
     - Guardrail metadata (`closed`, `confirm`, `secret`)
   - When a revealer itself unmounts without being retained as `offPage` (e.g., page/app teardown), all `offPage` entries depending on it are cascade-purged.
3. **Ref preservation on re-mount:**
   - When a component mounts inside the same `(revealChain, component, label, section)` (or same explicit `id`), it claims and removes the matching `offPage` entry and reuses its `ref`.
4. **Automatic expansion in `act()`:**
   - When `act()` targets an `offPage` entry, guardrails (`disabled`, `unsupported-action`, `closed`, `confirm`/`allow`) are validated **first** so denied or invalid steps never switch tabs/panels.
   - Once authorized, `act()` walks `revealChain` outermost → innermost:
     - Resolves each revealer, invokes its reveal action (`action ?? (typeof value === "boolean" ? "setOpen" : "setValue")`) with `[value]` under `source: "agent"` if not already in that state, and awaits a settle tick so the UI mounts the revealed subtree.
   - After expansion, `act()` re-resolves the live component (by reclaimed `ref`, falling back to reveal-chain + identity match). If it did not mount, `act()` returns `"not-found"`.
   - If the requested action was `"toggle"`, the negated boolean argument is recomputed against the freshly mounted live state before execution.

---

### 2.9 `act()` Execution & Post-Action Settle Pipeline

Steps in `act(steps, options)` execute **sequentially** in array order and **fail-fast by default** (stopping at the first failed step and setting `stoppedAt` unless `continueOnError: true` is set; batch results also report `appeared: string[]` for newly mounted refs and `changes?: ObservedChange[]` for visible, secret-redacted state transitions triggered during the batch — including cascading sibling changes). Each step follows this pipeline:

1. **Resolve target:** Exact `ref` → `"Section > Label"` path → case-insensitive trimmed `label` → exact instance `id` fallback (with optional `row` filter; live first, then `offPage`). Missing or `hidden` → `"not-found"`; multiple matches → `"ambiguous"`. If `step.action === "expect"`, evaluate assertions against the serialized redacted target state and return without mutating state.
2. **Disabled check:** If disabled → `"disabled"`.
3. **Action & synonym resolution:** Native `actions` first, then §2.7 synonyms. Unmatched → `"unsupported-action"`.
4. **Closed-option validation:** If `closed: true` and resolved action is `"setValue"` or `"select"`, verify `args[0]` matches a non-disabled `item.value` or case-insensitive `item.label`, resolving to canonical `item.value`. Mismatch → `"invalid-option:<arg>"`.
5. **Authorization & two-phase `confirmToken`:** Evaluate `allowDecision` / `allow` policy and single-use `confirmToken` (`ct2.<expiry>.<nonce>.<hmac>`, RFC 2104 HMAC-SHA256 with 128-bit random+monotonic nonce and CSPRNG 256-bit process key). Mints `confirmToken` + returns `"confirmation-required"` when two-phase confirmation is requested without a token; verifies token format, expiry, constant-time HMAC-SHA256, and single-use nonce consumption when supplied (rejecting replayed tokens with `"confirmation-denied"` / `"Confirmation token has already been used"`).
   - **Threat model distinction:** Returning `confirmToken` to the caller provides **two-step intent confirmation** (preventing accidental one-shot execution and letting an MCP client intercept `confirmation-required` to prompt a human), NOT cryptographic isolation against a prompt-injected caller that can read the tool response and retry.
   - **Host Out-of-Band Approval (`approvalId` / `"pending-approval"`):** When policy returns `RequireHostApproval` / `"require-host-approval"`, the runtime stores a server-side `PendingApproval` (`apr_<hex>`) bound to `(ref, action, args, confirm)`, notifies the host via `set_host_approval_hook` / `onHostApprovalRequest`, and returns `"pending-approval"` with `approvalId` and **no** `confirmToken`. Retrying with `approvalId` before host approval stays `"pending-approval"`; only in-process host approval (`approve_request(approvalId)`) unlocks single-use execution (and `deny_request(approvalId)` rejects with `"confirmation-denied"`). There is intentionally no IPC method to approve an `approvalId`.
6. **Auto-expand `offPage` (if needed):** Follow §2.8. Re-check `disabled` on the live instance.
7. **Invoke under `source = "agent"`:** Capture pre-action state snapshot, store version, and commit counter. Invoke resolved method. Return value `false` → `"canceled"`; thrown error → error message string.
8. **Settle & verify:**
   - Await a settle tick (microtasks + macrotask turn when timers are available) so reactive signals, `effect()` option syncs, and host updates complete.
   - Succeed (`ok: true`, including redacted post-action `state` when still mounted) if ANY of:
     - Target unmounted as a result of the action.
     - Action was an idempotent no-op targeting the current value (e.g. `setValue("a")` when `value === "a"`, `clear()` when already empty, `reorder(same)`).
     - Action is not a state-mutating setter/controller action on a tracked state key (e.g. a stateless button's `press` or `submit`).
     - Target state or store version changed (`store.version() !== beforeVersion` or `!sameSlotState(beforeState, afterState)`).
     - For uncontrolled/commit-only primitives, a commit event was emitted on that component.
   - Otherwise → `{ ok: false, ref, action, error: "did-not-take" }`.

---

### 2.10 `ObservedChange`

Emitted to `observe(listener, options?)` and `agent.subscribe(listener)` whenever a visible component transitions state.

```json
{
  "ref": "c2",
  "component": "tabs",
  "id": "tabs-1",
  "label": "Main Tabs",
  "section": "Workspace",
  "key": "value",
  "value": "security",
  "previous": "general",
  "reason": "imperative",
  "source": "agent"
}
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `ref` | `string` | Yes | Component runtime `ref`. |
| `component` | `string` | Yes | Component kind. |
| `id` | `string` | Yes | Internal component instance id. |
| `label` | `string` | No | Accessible label if present. |
| `section` | `string` | No | Enclosing `<AgentScope section>` path if present. |
| `key` | `string` | Yes | State key that changed (e.g. `"value"`, `"open"`, `"checked"`, `"order"`). |
| `value` | `unknown` | Yes | New value (`"[redacted]"` when `secret`). |
| `previous` | `unknown` | Yes | Prior value (`"[redacted]"` when `secret`). |
| `reason` | `string` | Yes | Domain reason string (e.g. `"item-press"`, `"escape-key"`, `"imperative"`, `"input-change"`). |
| `source` | `"pointer" \| "keyboard" \| "programmatic" \| "agent" \| "virtual"` | Yes | Causal origin of the state transition. |

---

## 3. NDJSON Wire Protocol (`ipc-unix`)

For out-of-process agent clients (and Phase 2 Rust `crates/nsh-ui-agent`), the runtime exposes the exact same semantic operations over a local **Unix domain socket** using **newline-delimited JSON (NDJSON)**: one UTF-8 JSON object per line terminated by `\n` (`0x0A`).

### 3.1 Socket & Security Conventions

- **Socket path:** `$XDG_RUNTIME_DIR/nsh-agent-<pid>.sock` (or `$TMPDIR/nsh-agent-<pid>.sock` on macOS when `XDG_RUNTIME_DIR` is unset), or an explicit host-configured path.
- **Permissions:** Socket file MUST be created with mode `0600` (owner read/write only) and verify same-UID peer credentials (`getpeereid` / `SO_PEERCRED`). Never bind to `0.0.0.0` or expose unauthenticated TCP listeners by default.
- **Debug vs. Release exposure:** The in-memory `AgentRegistry` is safe to keep active in both debug and release builds, but out-of-process Unix socket IPC MUST be opt-in in packaged release builds. In `nsh-ui-nsh`, `AgentIpcOptions.exposure` defaults to `IpcExposurePolicy::DebugOrEnv` (enabled in debug builds; disabled in release builds unless `NSH_AGENT_IPC=1` is set or the host app explicitly gates `IpcExposurePolicy::Always` behind a user setting via `spawn_agent_ipc_if_enabled`).
- **Confirm guardrail over IPC:** `confirm`-gated steps MUST remain fail-closed over IPC unless the host app explicitly wires a host-side confirmation policy (`host_approval_confirm_policy` for true out-of-band human approval via `approvalId`, or `fail_closed_confirm_policy` for two-step `confirmToken` intent confirmation). Remote clients cannot approve an `approvalId` over IPC.

### 3.2 Envelopes

#### Client → Server Request

```json
{ "id": "req-1", "method": "snapshot", "params": { "section": "Workspace" } }
```

| Field | Type | Required | Semantics |
| --- | --- | --- | --- |
| `id` | `string \| number` | Yes | Caller-chosen non-null request correlation identifier echoed in the response (`null` is rejected with `invalid-request`; non-UTF-8 lines return `invalid-json`; client validates `response.id === request.id`). |
| `method` | `"ping" \| "snapshot" \| "query" \| "act" \| "observe" \| "unobserve"` | Yes | RPC method name. |
| `params` | `object` | No | Method parameters object (defaults to `{}`). |

#### Server → Client Response (Success)

```json
{ "id": "req-1", "ok": true, "result": { "components": [] } }
```

#### Server → Client Response (Protocol / Transport Error)

```json
{
  "id": "req-1",
  "ok": false,
  "error": {
    "code": "invalid-request",
    "message": "Missing required field: method"
  }
}
```

Protocol-level error codes: `"invalid-json"`, `"invalid-request"`, `"unknown-method"`, `"unknown-subscription"`, `"internal-error"`. (Per-step domain failures in `act` are returned inside `ok: true, result: { results: [...] }` with canonical §2.6 error codes so multi-step batches report granular per-step outcomes.)

#### Server → Client Event Frame (Streaming)

```json
{
  "event": "change",
  "subscriptionId": "sub-1",
  "data": {
    "ref": "c2",
    "component": "tabs",
    "id": "tabs-1",
    "label": "Main Tabs",
    "section": "Workspace",
    "key": "value",
    "value": "security",
    "previous": "general",
    "reason": "imperative",
    "source": "agent"
  }
}
```

### 3.3 Method Definitions

#### `ping`
- **Params:** `{}`
- **Result:**
  ```json
  {
    "protocol": "nsh-agent/0.3",
    "runtime": "rust",
    "pid": 42100,
    "app": "slowpage",
    "windows": ["Main Window"],
    "capabilities": ["snapshot", "query", "act", "observe", "offPage", "synonyms", "expect", "confirmToken", "sectionPath", "snapshotLimit"]
  }
  ```
  (`runtime` is `"tsx"` or `"rust"`; `app` and `windows` are optional and omitted when unset.)

#### `snapshot`
- **Params:** `AgentSnapshotOptions` (`{ section?: string, includeOffPage?: boolean, limit?: number }`)
- **Result:** `{ "components": AgentComponent[], "more"?: number }`

#### `query`
- **Params:** `AgentQueryOptions` (`{ within?: string, text?: string, component?: string, section?: string, includeOffPage?: boolean, closed?: boolean }`)
- **Result:** `AgentQueryResult` (`{ "components": AgentComponent[], "items"?: AgentItem[] }`)

#### `act`
- **Params:**
  ```json
  {
    "steps": [
      { "ref": "c2", "action": "select", "args": ["security"] }
    ],
    "continueOnError": false
  }
  ```
- **Result:** `{ "ok": boolean, "stoppedAt"?: number, "appeared"?: string[], "changes"?: ObservedChange[], "results": AgentStepResult[] }`

#### `observe`
- **Params:** `{ "ref"?: string, "component"?: string, "section"?: string }`
- **Result:** `{ "subscriptionId": "sub-1" }`
- **Behavior:** Starts streaming `{ "event": "change", "subscriptionId": "sub-1", "data": ObservedChange }` lines matching the optional filters until `unobserve` is called or the client disconnects.

#### `unobserve`
- **Params:** `{ "subscriptionId": "sub-1" }`
- **Result:** `{ "unsubscribed": true }`

---

## 4. Conformance Fixtures

Machine-readable golden test vectors live under `spec/fixtures/`:

| Fixture | Coverage |
| --- | --- |
| `spec/fixtures/snapshot-basic.json` | `AgentComponent` serialization, `reveals`, 25-item cap + `more`, `query()` filters and `within` uncapped item search. |
| `spec/fixtures/guardrails.json` | `secret`/`[redacted]`, `hidden`, `confirm`, `allow` denial, `disabled`, `closed` options, `canceled`, and `did-not-take` vs idempotent no-op. |
| `spec/fixtures/act-synonyms.json` | Canonical synonym mappings (`open`/`show`, `close`/`hide`, `toggle`, `select`), native precedence, and `unsupported-action`. |
| `spec/fixtures/offpage-reveals.json` | `offPage: true` retention, ref preservation on re-mount, automatic revealer expansion in `act()`, fail-closed confirm before expansion, and cascade cleanup on revealer unmount. |
| `spec/fixtures/act-v03.json` | `nsh-agent/0.3` batch fail-fast & `continueOnError`, `appeared` refs, `expect` assertions, `"Section > Label"` + `row` + `ambiguous` targeting, single-use HMAC-SHA256 two-phase `confirmToken` (`ct2`), and incremental redacted `act` `changes`. |
| `spec/fixtures/ipc-wire.json` | NDJSON wire request, response, error, and streaming event frames for `ipc-unix`. |
