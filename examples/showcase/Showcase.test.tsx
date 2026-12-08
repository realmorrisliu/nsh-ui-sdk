import { expect, open, test } from "nsh/test";

test("Chat-to-UI cold start renders clean stage, offPage Security, and never leaks Signing API Key", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("acme / web");
  await app.waitFor("Europe (eu-west)");
  await app.waitFor("Stable");
  await app.waitFor("Security: offPage");
  await app.waitFor("Send");

  const allText = app.texts().join("\n");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
});

test("Pressing Send drives Region, Canary, auto-reveals Security offPage, and blocks on confirmToken", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Security: offPage");

  await app.press("role:button[Send]");

  await app.waitFor("APPROVAL REQUIRED", { timeout: 6000 });
  await app.waitFor("Approve & Run");
  await app.waitFor("Auto-Deploy Enabled");

  const allText = app.texts().join("\n");
  expect(allText).toContain("Signing Key: [redacted]");
  expect(allText).toContain("Auto-revealed offPage Security tab");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
  expect(allText).not.toContain("Purged 1x");
});

test("Pressing Approve & Run verifies confirmToken and completes Production Cache purge", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Security: offPage");

  await app.press("role:button[Send]");
  await app.waitFor("Approve & Run", { timeout: 6000 });

  await app.press("role:button[Approve & Run]");
  await app.waitFor("Verified confirmToken · Production cache purged (1x)");
  await app.waitFor("Edge Cache: Purged 1x");
});
