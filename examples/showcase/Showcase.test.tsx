import { expect, open, test } from "nsh/test";

test("Release Console cold start shows offPage Settings and redacts Signing API Key", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Release Console");
  await app.waitFor("Live AI Agent (MCP)");
  await app.waitFor("Deployment Queue");
  await app.waitUntil(() =>
    app.texts().some((t) => t.includes("Signing API Key") || t.includes("redacted"))
  );
  await app.waitFor("offPage");

  const allText = app.texts().join("\n");
  expect(allText).toContain("Auto-Deploy");
  expect(allText).toContain("Purge Production Cache");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
});

test("AI Command 2 auto-reveals offPage Settings tab, enables Auto-Deploy, and keeps secret redacted", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Deployment Queue");
  await app.waitFor("offPage");

  await app.press('2. "Enable Auto-Deploy in Settings"');

  await app.waitFor("Auto-Deploy Enabled");
  await app.waitFor("Signing API Key");
  await app.waitFor("Danger Zone · Edge CDN");

  const allText = app.texts().join("\n");
  expect(allText).toContain("Auto-revealed offPage via Release Tabs -> settings");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
});

test("AI Command 3 blocks Purge Production Cache fail-closed until human clicks Approve & Execute", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Deployment Queue");

  await app.press('3. "Purge Production Cache"');

  await app.waitFor("HUMAN APPROVAL REQUIRED");
  await app.waitFor("Approve & Execute");
  expect(app.shows("Purged 1x")).toBe(false);

  await app.press("Approve & Execute");
  await app.waitFor("APPROVED & Executed · Purge Production Cache (1x)");
  await app.waitFor("Edge Cache: Purged 1x");
});
