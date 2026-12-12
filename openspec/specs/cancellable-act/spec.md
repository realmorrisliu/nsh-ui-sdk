# cancellable-act Specification

## Purpose

TBD - created by archiving change ui-sdk-hardening-and-behaviors. Update Purpose after archive.

## Requirements

### Requirement: TSX `act` and `actBatch` MUST support `AbortSignal` and bounded `allow` timeouts
`AgentActOptions` MUST accept `signal?: AbortSignal` and `allowTimeoutMs?: number`, and `AllowCallback` MUST receive `{ signal: AbortSignal }` as an optional second argument. Aborting the signal or exceeding `allowTimeoutMs` MUST fail the current step with `"canceled"`, skip remaining steps, abort the signal passed to `allow`, and release the serialized batch queue immediately.

#### Scenario: Aborting a pending host confirmation unblocks the queue and skips trailing steps
- **WHEN** batch 1 awaits an `allow` callback that never resolves, batch 2 is queued behind it, and batch 1's `AbortController` aborts
- **THEN** batch 1 resolves with `ok: false`, `error: "canceled"`, `stoppedAt: 0`, the `signal` passed to `allow` is aborted, trailing steps in batch 1 do not run, and batch 2 proceeds immediately

### Requirement: Rust `act_batch` and IPC dispatch MUST honor cooperative cancellation
`ActOptions` MUST accept `cancel: Option<&'a AtomicBool>`. When set to `true`, `act_batch` and `expand_reveal_chain` MUST stop before executing the next step or reveal hop and return `AgentErrorCode::Canceled`. `nsh-ui-sdk` IPC dispatch MUST pass `PendingIpcRequest`'s cancellation flag into `ActOptions.cancel`.

#### Scenario: Mid-batch cancellation stops remaining Rust steps
- **WHEN** step 1 sets the `AtomicBool` cancel flag to `true` in a 3-step `act_batch`
- **THEN** step 2 fails with `AgentErrorCode::Canceled`, step 3 does not run, and `stopped_at` is `Some(1)`
