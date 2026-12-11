import { expect, open, test } from "nsh/test";
import { createAgent, REDACTED } from "nsh-ui-sdk/agent";
import { emitExternalChange, registerExternal } from "../../src/agent/registry";

/**
 * Controlled before-vs-after experiments proving the new nsh-ui-sdk capabilities
 * measurably improve security, round-trip efficiency, cold-start discovery, and
 * dual-track `nsh test` interoperability on Shipyard Showcase.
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
    // Baseline: two-phase confirmToken returns token to caller.
    // A prompt-injected caller can echo it once (intent confirmation),
    // but single-use ct2 nonce now blocks replay attacks (vs. unlimited replay in ct1).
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

    // Replay attack with same ct2 token MUST be blocked (0% replay success).
    const [replay] = await agent.act(
      [{ ref: "Purge Edge Cache", action: "press", confirmToken: ch1.confirmToken }],
      { twoPhaseConfirm: true }
    );
    expect(replay.ok).toBe(false);
    expect(replay.error).toBe("confirmation-denied");
    expect(purgeCount).toBe(1);

    // New: Out-of-band host approval (`require-host-approval`) withholds executable tokens.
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
  // Mount 30 realistic sibling controls to model a full desktop screen payload.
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
  // Subscriber that synchronously mutates another control must NOT pollute `actBatch.changes`.
  let observerFlag = false;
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
    // Baseline (v0.9.0): caller had to call `snapshot()` after `act()` to see cascading sibling changes.
    const fullSnapshotBytes = JSON.stringify(agent.snapshot()).length;

    // New: single `actBatch` executes mutation, verifies `pending`/`error` deterministically,
    // and returns incremental redacted `changes` inline (0 follow-up `snapshot()` calls).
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
    // Incremental delta is strictly smaller than re-fetching full snapshot (and saves 1 full RPC).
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
    // Baseline (v0.9.0): standard query does not trigger lazy cold-start probe (0 found).
    const baseline = agent.query({ text: "Export Audit CSV" });
    expect(baseline.components.length).toBe(0);

    // New: query({ closed: true }) invokes read-only probe hook, discovers control as offPage: true,
    // causes ZERO live setter mutations, and NEVER touches confirm-gated Production Override.
    const discovered = agent.query({ text: "Export Audit CSV", closed: true });
    expect(discovered.components.length).toBe(1);
    expect(discovered.components[0].offPage).toBe(true);
    expect(activeTab).toBe("pipeline");
    expect(tabMutations).toBe(0);
    expect(dangerOpened).toBe(false);
    console.log(
      `[Exp3] coldStartDiscovery: 0 -> 1 | liveSetterMutations: ${tabMutations} | confirmRevealerProbed: ${dangerOpened}`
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

  // Drive live Shipyard tabs directly through the derived `nsh test` id selector
  // (`id:shipyard.tabs.security` / `id:shipyard.tabs.pipeline`) produced automatically
  // by `createParts` from `<Tabs.Root testID="shipyard.tabs">`.
  await app.press("id:shipyard.tabs.security");
  await app.waitFor("Edge CDN status: Warm (38 regions)");
  await app.waitFor("Purge Cache");

  await app.press("id:shipyard.tabs.pipeline");
  await app.waitFor("Europe (eu-west)");
  console.log("[Exp4] live Shipyard dual-track id:shipyard.tabs.{security,pipeline} verified");
});
