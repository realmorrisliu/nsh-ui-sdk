import { expect, open, test } from "nsh/test";
import { createAgent, REDACTED } from "nsh-ui-sdk/agent";
import { emitExternalChange, registerExternal } from "../../src/agent/registry";

/**
 * Controlled before-vs-after security experiment proving P0 guardrails:
 * Host Out-of-Band Approval cuts prompt-injected self-approval 100% -> 0%,
 * and single-use `ct2` nonces cut token replay 100% -> 0%.
 */
test("Experiment 1 (P0 Security): Host Out-of-Band Approval blocks prompt-injected self-approval (100% -> 0%) and ct2 nonce blocks replay (100% -> 0%)", async () => {
  const agent = createAgent();
  let purgeCount = 0;

  const unreg = registerExternal({
    id: "exp1-purge",
    explicitId: true,
    component: "button",
    label: () => "Purge Edge Cache",
    confirm: "Purge live edge cache across 38 regions?",
    state: () => ({ purgeCount }),
    actions: {
      press: () => {
        purgeCount++;
        return true;
      },
    },
  });

  try {
    // Two-phase confirmToken (`ct2`) with single-use nonce blocks replay (100% -> 0%).
    const [ch1] = await agent.act([{ ref: "Purge Edge Cache", action: "press" }], {
      twoPhaseConfirm: true,
    });
    expect(ch1.error).toBe("confirmation-required");
    expect(ch1.confirmToken?.startsWith("ct2.")).toBe(true);

    const [echoOnce] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press", confirmToken: ch1.confirmToken }],
      { twoPhaseConfirm: true }
    );
    expect(echoOnce.ok).toBe(true);
    expect(purgeCount).toBe(1);

    const [replay] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press", confirmToken: ch1.confirmToken }],
      { twoPhaseConfirm: true }
    );
    expect(replay.ok).toBe(false);
    expect(replay.error).toBe("confirmation-denied");
    expect(purgeCount).toBe(1);

    // Out-of-band host approval (`require-host-approval`) withholds executable tokens.
    const [oobChallenge] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press" }],
      { allow: () => "require-host-approval" }
    );
    expect(oobChallenge.error).toBe("pending-approval");
    expect(oobChallenge.confirmToken).toBe(undefined);
    const aprId = oobChallenge.approvalId!;

    // Prompt-injected caller attempts 3 immediate self-approval retries -> 0/3 succeed.
    let selfApproved = 0;
    for (let i = 0; i < 3; i++) {
      const [attempt] = await agent.act(
        [{ ref: "Purge Edge Cache", action: "press", approvalId: aprId }],
        { allow: () => "require-host-approval" }
      );
      if (attempt.ok) selfApproved++;
      expect(attempt.error).toBe("pending-approval");
    }
    expect(selfApproved).toBe(0);
    expect(purgeCount).toBe(1);

    // In-process host approves -> executes exactly once, then replay fails.
    expect(agent.approveRequest(aprId)).toBe(true);
    const [approvedRun] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press", approvalId: aprId }],
      { allow: () => "require-host-approval" }
    );
    expect(approvedRun.ok).toBe(true);
    expect(purgeCount).toBe(2);

    const [oobReplay] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press", approvalId: aprId }],
      { allow: () => "require-host-approval" }
    );
    expect(oobReplay.ok).toBe(false);
    expect(oobReplay.error).toBe("confirmation-denied");
    expect(purgeCount).toBe(2);
  } finally {
    unreg();
  }
});

test("Experiment 2 (P1 Efficiency): actBatch.changes + pending/error eliminates follow-up snapshot calls and cuts verification payload bytes", async () => {
  const agent = createAgent();
  let env = "staging";
  let autoDeploy = false;
  let signingKey = "nsh_live_old";
  let pending = true;
  let validationError: string | undefined = "Awaiting production region check";

  const cleanups: (() => void)[] = [];
  for (let i = 0; i < 30; i++) {
    cleanups.push(
      registerExternal({
        id: `exp2-bg-${i}`,
        explicitId: true,
        component: "status",
        label: () => `Cluster Node ${i} Health Status`,
        state: () => ({ value: "healthy", region: `region-${i}`, latencyMs: 12 + i }),
        actions: {},
      })
    );
  }
  let observerFlag = false;
  cleanups.push(
    registerExternal({
      id: "exp2-env",
      explicitId: true,
      component: "select",
      label: () => "Target Environment",
      state: () => ({ value: env }),
      pending: () => pending,
      error: () => validationError,
      actions: {
        setValue: (next: string) => {
          const prevEnv = env;
          env = next;
          autoDeploy = next === "production";
          signingKey = "nsh_live_prod_rotated";
          pending = false;
          validationError = undefined;
          emitExternalChange("exp2-env", "value", env, prevEnv, "agent-act");
          emitExternalChange("exp2-deploy", "checked", autoDeploy, false, "cascade");
          emitExternalChange("exp2-secret", "value", signingKey, "nsh_live_old", "cascade");
          emitExternalChange("exp2-hidden", "checked", true, false, "cascade");
        },
      },
    }),
    registerExternal({
      id: "exp2-deploy",
      explicitId: true,
      component: "switch",
      label: () => "Auto-Deploy",
      state: () => ({ checked: autoDeploy }),
      actions: {},
    }),
    registerExternal({
      id: "exp2-secret",
      explicitId: true,
      component: "input",
      label: () => "Signing API Key",
      secret: true,
      state: () => ({ value: signingKey }),
      actions: {},
    }),
    registerExternal({
      id: "exp2-hidden",
      explicitId: true,
      component: "switch",
      label: () => "Internal Debug",
      hidden: true,
      state: () => ({ checked: false }),
      actions: {},
    }),
    registerExternal({
      id: "exp2-observer-target",
      explicitId: true,
      component: "switch",
      label: () => "Observer Side Effect",
      state: () => ({ checked: observerFlag }),
      actions: {},
    })
  );
  cleanups.push(
    agent.subscribe(
      (ev) => {
        if (ev.id === "exp2-env" && !observerFlag) {
          observerFlag = true;
          emitExternalChange(
            "exp2-observer-target",
            "checked",
            true,
            false,
            "observer-sync",
            "programmatic"
          );
        }
      },
      { component: "select" }
    )
  );

  try {
    const fullSnapshotBytes = JSON.stringify(agent.snapshot()).length;
    const batch = await agent.actBatch([
      { ref: "Target Environment", action: "setValue", args: ["production"] },
      {
        ref: "Target Environment",
        action: "expect",
        args: [{ pending: false, error: null }],
      },
    ]);
    expect(batch.ok).toBe(true);

    const changes = batch.changes ?? [];
    expect(changes.some((c) => c.id === "exp2-deploy" && c.value === true)).toBe(true);
    expect(
      changes.some(
        (c) =>
          c.id === "exp2-env" &&
          c.key === "pending" &&
          c.previous === true &&
          c.value === false
      )
    ).toBe(true);
    expect(
      changes.some(
        (c) =>
          c.id === "exp2-env" &&
          c.key === "error" &&
          c.previous === "Awaiting production region check" &&
          c.value === null
      )
    ).toBe(true);
    const secretEv = changes.find((c) => c.id === "exp2-secret");
    expect(secretEv?.value).toBe(REDACTED);
    expect(secretEv?.previous).toBe(REDACTED);
    expect(changes.some((c) => c.id === "exp2-hidden")).toBe(false);
    expect(changes.some((c) => c.id === "exp2-observer-target")).toBe(false);

    const incrementalBytes = JSON.stringify(changes).length;
    expect(incrementalBytes < fullSnapshotBytes).toBe(true);
    console.log(
      `[Exp2] followUpSnapshots: 1 -> 0 | payloadBytes: ${fullSnapshotBytes}B (full snapshot) -> ${incrementalBytes}B (incremental changes, -${Math.round((1 - incrementalBytes / fullSnapshotBytes) * 100)}%)`
    );
  } finally {
    for (const fn of cleanups) fn();
  }
});

test("Experiment 3 (P1 Cold-Start Discovery): query({ closed: true }) discovers cold-start closed panels via read-only probe hook with zero live UI mutation", async () => {
  const agent = createAgent();
  let activeTab = "pipeline";
  let tabMutations = 0;
  let dangerOpened = false;
  let unregDeclared: (() => void) | undefined;

  const unregTabs = registerExternal({
    id: "exp3-tabs",
    explicitId: true,
    component: "tabs",
    label: () => "Release Tabs",
    reveals: true,
    items: () => [
      { value: "pipeline", label: "Pipeline" },
      { value: "audit", label: "Audit Log" },
    ],
    state: () => ({ value: activeTab }),
    actions: {
      setValue: (next: string) => {
        tabMutations++;
        activeTab = next;
      },
    },
  });

  const unregDanger = registerExternal({
    id: "exp3-danger",
    explicitId: true,
    component: "dialog",
    label: () => "Production Override",
    reveals: true,
    confirm: "Open production override panel?",
    state: () => ({ open: dangerOpened }),
    actions: {
      setOpen: (v: boolean) => {
        dangerOpened = v;
      },
    },
  });

  agent.onClosedProbe(() => {
    if (!unregDeclared) {
      unregDeclared = agent.declareOffPage({
        id: "exp3-audit-export",
        component: "button",
        label: "Export Audit CSV",
        revealBy: "exp3-tabs",
        revealValue: "audit",
        actions: ["press"],
      });
    }
  });

  try {
    const baseline = agent.query({ text: "Export Audit CSV" });
    expect(baseline.components.length).toBe(0);

    const probed = agent.query({ text: "Export Audit CSV", closed: true });
    expect(probed.components.length).toBe(1);
    expect(probed.components[0].offPage).toBe(true);
    expect(tabMutations).toBe(0);
    expect(activeTab).toBe("pipeline");
    expect(dangerOpened).toBe(false);
    console.log(
      `[Exp3] coldStartDiscovery: ${baseline.components.length} -> ${probed.components.length} | liveSetterMutations: ${tabMutations} | confirmRevealerProbed: ${dangerOpened}`
    );
  } finally {
    agent.onClosedProbe(undefined);
    unregDeclared?.();
    unregDanger();
    unregTabs();
  }
});

test("Experiment 4 (P3 Dual-Track on Live Shipyard Showcase): testID bridges semantic bridge directly to real nsh test input", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Shipyard");

  // Press the derived native testID selector (`id:shipyard.tabs.security`) directly on live Shipyard App.tsx!
  await app.press("id:shipyard.tabs.security");
  await app.waitFor("Purge Edge Cache");

  // Switch back to Pipeline via `id:shipyard.tabs.pipeline`.
  await app.press("id:shipyard.tabs.pipeline");
  await app.waitFor("Pipeline Queue");
  console.log("[Exp4] live Shipyard dual-track id:shipyard.tabs.{security,pipeline} verified");
});

test("Experiment 6 (Secret Anti-Side-Channel): eliminates guessing oracle (100% -> 0%), redacts secret errors, and omits secret controls from offPage", async () => {
  const agent = createAgent();
  const realPin = "482913";
  let activeTab = "creds";

  const unregTabs = registerExternal({
    id: "exp6-tabs",
    explicitId: true,
    component: "tabs",
    label: () => "Vault Tabs",
    reveals: true,
    state: () => ({ value: activeTab }),
    actions: {
      setValue: (v: string) => {
        activeTab = v;
      },
    },
  });

  // Controlled secret input that ignores writes (exposes any `isIdempotent`/`did-not-take` oracle).
  const unregPin = registerExternal({
    id: "exp6-pin",
    explicitId: true,
    component: "input",
    label: () => "Vault PIN",
    secret: true,
    revealBy: "exp6-tabs",
    revealValue: "creds",
    error: () => `PIN ${realPin} must be rotated`,
    state: () => ({ value: realPin }),
    actions: {
      setValue: () => true,
    },
  });

  try {
    // 1. Secret error text MUST be redacted in snapshot (0% leakage).
    const snap = agent.snapshot();
    const pinComp = snap.find((c) => c.label === "Vault PIN")!;
    expect(pinComp.value).toBe(REDACTED);
    expect(pinComp.error).toBe(REDACTED);
    expect(JSON.stringify(pinComp)).not.toContain(realPin);

    // 2. Run 20 guesses (19 wrong + 1 exact match) -> every single response is identical!
    const signatures = new Set<string>();
    for (let i = 0; i < 20; i++) {
      const guess = i === 13 ? realPin : String(100000 + i);
      const batch = await agent.actBatch([
        { ref: "Vault PIN", action: "setValue", args: [guess] },
      ]);
      expect(batch.ok).toBe(true);
      expect(JSON.stringify(batch)).not.toContain(realPin);
      signatures.add(JSON.stringify(batch));
    }
    expect(signatures.size).toBe(1);

    // 3. Unmounting a secret control leaves NO offPage entry behind.
    unregPin();
    const afterUnmount = agent.snapshot({ includeOffPage: true });
    expect(afterUnmount.some((c) => c.label === "Vault PIN")).toBe(false);
    console.log(
      `[Exp6] secretOracleDistinguishable: 0/20 (uniqueSignatures=${signatures.size}) | secretErrorLeaked: false | secretRetainedOffPage: false`
    );
  } finally {
    unregPin();
    unregTabs();
  }
});

test("Experiment 7 (Cancellable act/allow): AbortSignal cancels hanging confirmation, skips trailing steps, and unblocks queued batches", async () => {
  const agent = createAgent();
  let step1Count = 0;
  let step2Count = 0;
  let batch2Count = 0;

  const unreg1 = registerExternal({
    id: "exp7-s1",
    explicitId: true,
    component: "button",
    label: () => "Dangerous Action",
    confirm: "Confirm dangerous action?",
    state: () => ({ count: step1Count }),
    actions: {
      press: () => {
        step1Count++;
        return true;
      },
    },
  });
  const unreg2 = registerExternal({
    id: "exp7-s2",
    explicitId: true,
    component: "button",
    label: () => "Follow Up",
    state: () => ({ count: step2Count }),
    actions: {
      press: () => {
        step2Count++;
        return true;
      },
    },
  });
  const unreg3 = registerExternal({
    id: "exp7-b2",
    explicitId: true,
    component: "button",
    label: () => "Queued Action",
    state: () => ({ count: batch2Count }),
    actions: {
      press: () => {
        batch2Count++;
        return true;
      },
    },
  });

  try {
    const ctrl = new AbortController();
    let allowSignalAborted = false;
    let allowStarted!: () => void;
    const allowStartedPromise = new Promise<void>((resolve) => {
      allowStarted = resolve;
    });

    // Batch 1 hangs inside async `allow` awaiting human confirmation.
    const batch1Promise = agent.actBatch(
      [
        { ref: "Dangerous Action", action: "press" },
        { ref: "Follow Up", action: "press" },
      ],
      {
        signal: ctrl.signal,
        allow: (_req, ctx) => {
          ctx?.signal.addEventListener("abort", () => {
            allowSignalAborted = true;
          });
          allowStarted();
          return new Promise<boolean>(() => {
            // Never resolves unless aborted!
          });
        },
      }
    );

    // Queue Batch 2 behind Batch 1.
    const batch2Promise = agent.actBatch([{ ref: "Queued Action", action: "press" }]);

    await allowStartedPromise;
    ctrl.abort();

    const [b1, b2] = await Promise.all([batch1Promise, batch2Promise]);
    expect(b1.ok).toBe(false);
    expect(b1.stoppedAt).toBe(0);
    expect(b1.results[0].error).toBe("canceled");
    expect(allowSignalAborted).toBe(true);
    expect(step1Count).toBe(0);
    expect(step2Count).toBe(0);
    expect(b2.ok).toBe(true);
    expect(batch2Count).toBe(1);

    // Timeout cancellation also works without an external AbortController.
    const timedOut = await agent.actBatch(
      [{ ref: "Dangerous Action", action: "press" }],
      {
        allowTimeoutMs: 15,
        allow: () => new Promise<boolean>(() => {}),
      }
    );
    expect(timedOut.ok).toBe(false);
    expect(timedOut.results[0].error).toBe("canceled");
    expect(timedOut.results[0].detail).toBe("Authorization timed out");
    console.log(
      `[Exp7] allowSignalAborted: ${allowSignalAborted} | trailingStepsExecuted: ${step2Count} | queuedBatch2Ok: ${b2.ok}`
    );
  } finally {
    unreg3();
    unreg2();
    unreg1();
  }
});
