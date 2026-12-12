# Tasks: UI SDK Hardening & Core Desktop Behaviors

## PR A — Secret Anti-Side-Channel Hardening
- [x] A.1 Skip equality/idempotency/`did-not-take` and silent-diff oracle on `secret` controls in Rust (`crates/nsh-ui-agent/src/registry.rs`) and TSX (`src/agent/registry.ts`).
- [x] A.2 Redact `error` to `"[redacted]"` on `secret` controls across `snapshot`, `act().state`, `changes`, and `observe` in Rust and TSX.
- [x] A.3 Stop retaining `secret` controls in `offPage` upon unmount in Rust and TSX.
- [x] A.4 Update `spec/agent-protocol.md` + `spec/fixtures/guardrails.json`, add Rust/TSX unit tests + Experiment 6 (0% oracle distinguishability, 0% secret error leakage), run full CI, open PR A, and squash-merge to `main`.

## PR B — Cancellable `act` / `allow` (`AbortSignal` & Rust Cancel Token)
- [x] B.1 Add `signal?: AbortSignal` and `allowTimeoutMs?: number` to TSX `AgentActOptions`, pass `{ signal }` to `AllowCallback`, cancel queued/active batches cleanly without wedging `batchExecutionTail`.
- [x] B.2 Add `cancel: Option<&'a AtomicBool>` to Rust `ActOptions`, check before steps and reveal hops, and wire `PendingIpcRequest` cancellation in `crates/nsh-ui-nsh/src/ipc.rs`.
- [x] B.3 Add Rust/TSX cancellation tests + Experiment 7 (instant queue unlock & 0 trailing step execution), run full CI, open PR B, and squash-merge to `main`.

## PR C — Core Behaviors (`fuzzyScore`, `spatialMove`, `ListboxEngine`)
- [ ] C.1 Implement `fuzzy_score` / `fuzzy_filter`, `nearest_in_direction` / `spatial_move`, and `ListboxEngine` in `crates/nsh-ui-behaviors`.
- [ ] C.2 Implement `fuzzyScore` / `fuzzyFilter`, `nearestInDirection` / `spatialMove`, and `createListbox` in `src/behaviors/` and reuse `createListbox` in `src/primitives/combobox.ts` and `src/primitives/select.ts` (DRY).
- [ ] C.3 Add parity unit tests across Rust & TSX, run full CI, open PR C, and squash-merge to `main`.

## PR D — Desktop Primitives & Native Parts (`Slider`/`NumberField`, `Accordion`/`Tree`, `CommandPalette`)
- [ ] D.1 Implement `Slider` & `NumberField` in TSX (`src/primitives/`) and Rust (`crates/nsh-ui-nsh/src/parts/`).
- [ ] D.2 Implement `Accordion` & `Tree` in TSX and Rust Parts with `offPage`/`reveals` integration.
- [ ] D.3 Implement composed `CommandPalette` (`Dialog` + `Input` + `ListboxEngine` + `fuzzyScore`) in TSX and Rust Parts.
- [ ] D.4 Add Rust integration tests & TSX showcase/primitive tests, archive OpenSpec change, run full CI, open PR D, and squash-merge to `main`.
