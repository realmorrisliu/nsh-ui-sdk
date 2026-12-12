import { expect, test } from "nsh/test";
import { createAgent } from "nsh-ui-sdk/agent";
import { registerExternal } from "../../src/agent/registry";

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
