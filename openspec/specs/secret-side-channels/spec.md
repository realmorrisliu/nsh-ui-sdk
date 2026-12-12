# secret-side-channels Specification

## Purpose

TBD - created by archiving change ui-sdk-hardening-and-behaviors. Update Purpose after archive.

## Requirements

### Requirement: Secret writes MUST NOT act as an equality oracle
When executing a mutating action (`setValue`, `select`, `clear`, `clearSelection`, `setChecked`, `setPressed`) against a `secret` control, the runtime MUST NOT compare caller arguments against the control's raw value for idempotency or `did-not-take` verification, and MUST NOT synthesize silent diff entries in `ActResult.changes` that distinguish matching guesses from non-matching guesses.

#### Scenario: Guessing the current secret value is indistinguishable from guessing a wrong value
- **WHEN** a `secret` input holds `"s3cr3t"` and an agent executes `setValue("wrong")` followed by `setValue("s3cr3t")`
- **THEN** both calls return `ok: true` with identical redacted shape and do not leak whether either guess matched the prior value

### Requirement: Secret control errors MUST be redacted
When a control is marked `secret` (via descriptor, primitive, `AgentScope`, or `masked: true`), any non-empty `error` value MUST be serialized and emitted as `"[redacted]"` in `snapshot()`, `query()`, `act().state`, `ActResult.changes`, and `observe()` events.

#### Scenario: Validation error on secret control is redacted everywhere
- **WHEN** a `secret` input reports `error: "Invalid key prefix sk_live_abc"`
- **THEN** `snapshot()`, `act().state`, `ActResult.changes`, and `observe()` all report `error: "[redacted]"` and never contain `"sk_live_abc"`

### Requirement: Secret controls MUST NOT be retained in `offPage`
When a `secret` control unmounts while inside a revealer scope, the runtime MUST NOT retain an `offPage` snapshot entry for it.

#### Scenario: Unmounting a secret field leaves no offPage entry
- **WHEN** a tab containing a `secret` input switches away and unmounts the input
- **THEN** `snapshot()` and `query({ includeOffPage: true })` contain no `offPage: true` entry for that secret input
