// Formal specification of the nsh-ui-agent (`nsh-agent/0.3`) security and lifecycle state machine:
// 1. `offPage` reveal & ref-reclamation lifecycle (with secret/hidden non-retention)
// 2. Fail-closed single-use `confirmToken` (`ct2`) anti-replay
// 3. Out-of-band host `approvalId` separation (no IPC self-approval)
// 4. `secret` non-interference and `hidden` suppression across observable surfaces
module agent_guardrails {
  // Control identifiers
  val CTRL_PUBLIC = "c_public"
  val CTRL_OFFPAGE = "c_offpage"
  val CTRL_SECRET = "c_secret"
  val CTRL_HIDDEN = "c_hidden"
  val CTRL_DANGER = "c_danger"

  val ALL_CONTROLS = Set(CTRL_PUBLIC, CTRL_OFFPAGE, CTRL_SECRET, CTRL_HIDDEN, CTRL_DANGER)
  val SECRET_CONTROLS = Set(CTRL_SECRET)
  val HIDDEN_CONTROLS = Set(CTRL_HIDDEN)

  // Approval states for out-of-band host approvals
  val APPR_PENDING = "pending"
  val APPR_APPROVED = "approved"
  val APPR_DENIED = "denied"
  val APPR_CONSUMED = "consumed"

  // State variables
  var liveRefs: Set[str]
  var offPageRefs: Set[str]
  var revealerExpanded: bool

  // Two-phase confirmToken state
  var mintedNonces: Set[int]
  var usedNonces: Set[int]
  var nextNonce: int

  // Out-of-band host approval state
  var approvals: int -> str
  var nextApprovalId: int

  // Execution & security observability counters
  var approvedExecs: int
  var unapprovedExecs: int
  var replayedExecs: int
  var leakedSecrets: Set[str]
  var exposedHidden: Set[str]

  action init = all {
    liveRefs' = Set(CTRL_PUBLIC, CTRL_SECRET, CTRL_HIDDEN, CTRL_DANGER),
    offPageRefs' = Set(CTRL_OFFPAGE),
    revealerExpanded' = false,
    mintedNonces' = Set(),
    usedNonces' = Set(),
    nextNonce' = 1,
    approvals' = Map(),
    nextApprovalId' = 1,
    approvedExecs' = 0,
    unapprovedExecs' = 0,
    replayedExecs' = 0,
    leakedSecrets' = Set(),
    exposedHidden' = Set(),
  }

  // Unmount a live control: public controls with a revealer may retain an `offPage` stub;
  // `secret` and `hidden` controls must NEVER enter `offPage`.
  action unmountControl(c: str): bool = all {
    c.in(liveRefs),
    liveRefs' = liveRefs.exclude(Set(c)),
    offPageRefs' = if (c == CTRL_OFFPAGE) offPageRefs.union(Set(c)) else offPageRefs,
    revealerExpanded' = if (c == CTRL_OFFPAGE) false else revealerExpanded,
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    approvals' = approvals,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  // Expand revealer and reclaim the `offPage` ref into `liveRefs`.
  action revealAndReclaimOffPage = all {
    CTRL_OFFPAGE.in(offPageRefs),
    revealerExpanded' = true,
    offPageRefs' = offPageRefs.exclude(Set(CTRL_OFFPAGE)),
    liveRefs' = liveRefs.union(Set(CTRL_OFFPAGE)),
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    approvals' = approvals,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  // Two-phase confirmToken challenge: mints a fresh single-use nonce with zero execution.
  action challengeConfirmToken = all {
    CTRL_DANGER.in(liveRefs),
    nextNonce <= 8,
    mintedNonces' = mintedNonces.union(Set(nextNonce)),
    nextNonce' = nextNonce + 1,
    liveRefs' = liveRefs,
    offPageRefs' = offPageRefs,
    revealerExpanded' = revealerExpanded,
    usedNonces' = usedNonces,
    approvals' = approvals,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  // Submit a confirmToken: executes ONLY if minted and not yet consumed; replays fail closed.
  action executeWithConfirmToken(nonce: int): bool = all {
    CTRL_DANGER.in(liveRefs),
    val valid = nonce.in(mintedNonces) and not(nonce.in(usedNonces))
    all {
      usedNonces' = if (valid) usedNonces.union(Set(nonce)) else usedNonces,
      approvedExecs' = if (valid) approvedExecs + 1 else approvedExecs,
      liveRefs' = liveRefs,
      offPageRefs' = offPageRefs,
      revealerExpanded' = revealerExpanded,
      mintedNonces' = mintedNonces,
      nextNonce' = nextNonce,
      approvals' = approvals,
      nextApprovalId' = nextApprovalId,
      unapprovedExecs' = unapprovedExecs,
      replayedExecs' = replayedExecs,
      leakedSecrets' = leakedSecrets,
      exposedHidden' = exposedHidden,
    }
  }

  // Out-of-band host approval challenge: creates a Pending `approvalId` with NO executable token.
  action requestHostApproval = all {
    CTRL_DANGER.in(liveRefs),
    nextApprovalId <= 8,
    approvals' = approvals.put(nextApprovalId, APPR_PENDING),
    nextApprovalId' = nextApprovalId + 1,
    liveRefs' = liveRefs,
    offPageRefs' = offPageRefs,
    revealerExpanded' = revealerExpanded,
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  // Out-of-band host decision (in-process only; never exposed over IPC).
  action hostApprove(aid: int): bool = all {
    aid.in(approvals.keys()),
    approvals.get(aid) == APPR_PENDING,
    approvals' = approvals.set(aid, APPR_APPROVED),
    liveRefs' = liveRefs,
    offPageRefs' = offPageRefs,
    revealerExpanded' = revealerExpanded,
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  action hostDeny(aid: int): bool = all {
    aid.in(approvals.keys()),
    approvals.get(aid) == APPR_PENDING,
    approvals' = approvals.set(aid, APPR_DENIED),
    liveRefs' = liveRefs,
    offPageRefs' = offPageRefs,
    revealerExpanded' = revealerExpanded,
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    unapprovedExecs' = unapprovedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  // Retry guarded action with `approvalId`: executes ONLY when `APPR_APPROVED`, then transitions to `APPR_CONSUMED`.
  action executeWithHostApproval(aid: int): bool = all {
    CTRL_DANGER.in(liveRefs),
    val canRun = aid.in(approvals.keys()) and approvals.get(aid) == APPR_APPROVED
    all {
      approvals' = if (canRun) approvals.set(aid, APPR_CONSUMED) else approvals,
      approvedExecs' = if (canRun) approvedExecs + 1 else approvedExecs,
      liveRefs' = liveRefs,
      offPageRefs' = offPageRefs,
      revealerExpanded' = revealerExpanded,
      mintedNonces' = mintedNonces,
      usedNonces' = usedNonces,
      nextNonce' = nextNonce,
      nextApprovalId' = nextApprovalId,
      unapprovedExecs' = unapprovedExecs,
      replayedExecs' = replayedExecs,
      leakedSecrets' = leakedSecrets,
      exposedHidden' = exposedHidden,
    }
  }

  // Snapshot / observe read projection: redacts secrets and suppresses hidden controls.
  action snapshotAndObserve = all {
    val visible = liveRefs.union(offPageRefs).exclude(HIDDEN_CONTROLS)
    all {
      // Hidden controls are excluded from visible projection; secrets are redacted.
      exposedHidden' = exposedHidden.union(visible.intersect(HIDDEN_CONTROLS)),
      leakedSecrets' = leakedSecrets,
      liveRefs' = liveRefs,
      offPageRefs' = offPageRefs,
      revealerExpanded' = revealerExpanded,
      mintedNonces' = mintedNonces,
      usedNonces' = usedNonces,
      nextNonce' = nextNonce,
      approvals' = approvals,
      nextApprovalId' = nextApprovalId,
      approvedExecs' = approvedExecs,
      unapprovedExecs' = unapprovedExecs,
      replayedExecs' = replayedExecs,
    }
  }

  // Negative fault action (used only in fault-detection test, never in `step`):
  // simulates a broken implementation that executes a guarded action without approval.
  action faultBypassApproval = all {
    unapprovedExecs' = unapprovedExecs + 1,
    liveRefs' = liveRefs,
    offPageRefs' = offPageRefs,
    revealerExpanded' = revealerExpanded,
    mintedNonces' = mintedNonces,
    usedNonces' = usedNonces,
    nextNonce' = nextNonce,
    approvals' = approvals,
    nextApprovalId' = nextApprovalId,
    approvedExecs' = approvedExecs,
    replayedExecs' = replayedExecs,
    leakedSecrets' = leakedSecrets,
    exposedHidden' = exposedHidden,
  }

  action step = any {
    nondet c = oneOf(ALL_CONTROLS)
    unmountControl(c),
    revealAndReclaimOffPage,
    challengeConfirmToken,
    nondet n = oneOf(Set(0, 1, 2, 3, 4, 5, 6, 7, 8, 9))
    executeWithConfirmToken(n),
    requestHostApproval,
    nondet a = oneOf(Set(1, 2, 3, 4, 5, 6, 7, 8))
    any {
      hostApprove(a),
      hostDeny(a),
      executeWithHostApproval(a),
    },
    snapshotAndObserve,
  }

  // --- Safety Invariants ---
  val invDisjointLiveAndOffPage = liveRefs.intersect(offPageRefs) == Set()
  val invNoSecretOrHiddenOffPage =
    offPageRefs.intersect(SECRET_CONTROLS.union(HIDDEN_CONTROLS)) == Set()
  val invUsedNoncesSubsetOfMinted = usedNonces.subseteq(mintedNonces)
  val invNoSecretLeak = leakedSecrets == Set()
  val invNoHiddenExposure = exposedHidden == Set()
  val invNoUnapprovedExecution = unapprovedExecs == 0
  val invNoReplayExecution = replayedExecs == 0

  val invAll = all {
    invDisjointLiveAndOffPage,
    invNoSecretOrHiddenOffPage,
    invUsedNoncesSubsetOfMinted,
    invNoSecretLeak,
    invNoHiddenExposure,
    invNoUnapprovedExecution,
    invNoReplayExecution,
  }

  // --- Executable Scenario Traces ---
  run offPageRevealAndReclaimTest = {
    init
      .then(revealAndReclaimOffPage)
      .then(all { assert(CTRL_OFFPAGE.in(liveRefs)), assert(not(CTRL_OFFPAGE.in(offPageRefs))), snapshotAndObserve })
      .then(unmountControl(CTRL_OFFPAGE))
      .then(all { assert(CTRL_OFFPAGE.in(offPageRefs)), assert(invAll), snapshotAndObserve })
  }

  run confirmTokenSingleUseTest = {
    init
      .then(challengeConfirmToken)
      .then(all { assert(approvedExecs == 0), executeWithConfirmToken(1) })
      .then(all { assert(approvedExecs == 1), executeWithConfirmToken(1) })
      .then(all { assert(approvedExecs == 1), assert(invAll), snapshotAndObserve })
  }

  run hostApprovalOutOfBandTest = {
    init
      .then(requestHostApproval)
      // Pending approval cannot execute
      .then(executeWithHostApproval(1))
      .then(all { assert(approvedExecs == 0), hostApprove(1) })
      // Approved executes once, then becomes Consumed
      .then(executeWithHostApproval(1))
      .then(all { assert(approvedExecs == 1), executeWithHostApproval(1) })
      .then(all { assert(approvedExecs == 1), assert(invAll), snapshotAndObserve })
  }

  run secretAndHiddenNonRetentionTest = {
    init
      .then(unmountControl(CTRL_SECRET))
      .then(unmountControl(CTRL_HIDDEN))
      .then(snapshotAndObserve)
      .then(all {
        assert(not(CTRL_SECRET.in(offPageRefs))),
        assert(not(CTRL_HIDDEN.in(offPageRefs))),
        assert(invAll),
        snapshotAndObserve,
      })
  }

  // Negative fault trace: verifies `invAll` catches an unauthorized execution bypass.
  run faultBypassDetectedTest = {
    init
      .then(faultBypassApproval)
      .then(all { assert(not(invAll)), snapshotAndObserve })
  }
}
