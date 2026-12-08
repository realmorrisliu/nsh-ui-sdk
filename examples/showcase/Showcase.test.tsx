import { expect, open, test } from "nsh/test";

test("Shipyard cold start supports Editorial + macOS skins, keeps Security offPage, and hides secrets/internal", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Shipyard");
  await app.waitFor("Europe (eu-west)");
  await app.waitFor("Checksums: Pending · Webhook: hooks.shipyard.dev/staging");
  await app.waitFor("Auto-Deploy: OFF · Cache: Warm");

  await app.press("role:button[Skin macOS]");
  await app.waitFor("⌘K");

  const allText = app.texts().join("\n");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
  expect(allText).not.toContain("debug-secret-trace");
});

test("Run Agent executes Acts 1-4 (Search, Combobox, TagList, SortableList, Menu, offPage Dialog, offPage Security) and blocks on confirmToken", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Run Agent");

  await app.press("role:button[Run Agent]");

  await app.waitFor("Confirmation required", { timeout: 7000 });
  await app.waitFor("Auto-Deploy ON");

  const allText = app.texts().join("\n");
  expect(allText).toContain("Internal hidden=true");
  expect(allText).toContain("Key=[redacted]");
  expect(allText).toContain("hooks.shipyard.dev/v0.9");
  expect(allText).toContain("Checksums: Verified");
  expect(allText).toContain("key stays [redacted]");
  expect(allText).not.toContain("nsh_live_9f4a8c2e1b");
  expect(allText).not.toContain("nsh_live_rotated_v2");
  expect(allText).not.toContain("Purged 1x");
});

test("Approving confirmToken executes Purge Edge Cache and passes semantic expect assertions", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Run Agent");

  await app.press("role:button[Run Agent]");
  await app.waitFor("role:button[Approve]", { timeout: 7000 });

  await app.press("role:button[Approve]");
  await app.waitFor("Verified confirmToken · Purged 1x · expect(2/2) passed");
  await app.waitFor("Edge CDN status: Purged 1x");
});
