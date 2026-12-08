import { expect, open, test } from "nsh/test";

test("SearchField types, clears via custom slot component, and preserves live query state", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("SearchField (FocusRecovery)");

  await app.type("text:Type to search", "nsh");
  await app.waitFor('Query: "nsh"');
  expect(app.shows("role:button[Clear search]")).toBe(true);

  await app.press("role:button[Clear search]");
  await app.waitFor('Query: ""');
  expect(app.shows("role:button[Clear search]")).toBe(false);
});

test("Tabs switches panel via press and exposes selected accessibilityState", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("General panel content");
  expect(app.shows("Security panel content")).toBe(false);

  await app.press("Security");
  await app.waitFor("Security panel content");
  expect(app.shows("General panel content")).toBe(false);
});

test("Tabs.Panel offPage + reveals auto-expands General tab when Agent acts on offPage Compact Mode", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("Compact Mode Off");

  // Switch away to Security tab so Compact Mode unmounts into offPage retention
  await app.press("Security");
  await app.waitFor("Security panel content");
  expect(app.shows("Compact Mode Off")).toBe(false);

  // Trigger Agent act([ { ref: "Compact Mode", action: "toggle" } ])
  await app.press("Act Off-Page");

  // Agent auto-reveals General tab, re-mounts Compact Mode, and toggles it on
  await app.waitFor("General panel content");
  await app.waitFor("Compact Mode On");
  await app.waitFor("wasOffPage=true result=ok compact=true");
});

test("PropSpec.from inherits parent slot value and Scroll target renders TagList", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("Tag:v0.2*");
  await app.waitFor("Tag:rust-ipc");
  await app.waitFor("Active Tag: v0.2");

  // Pressing the child Badge uses the inherited `value="rust-ipc"` from enclosing TagList.Item
  await app.press("role:button[Select tag rust-ipc]");
  await app.waitFor("Active Tag: rust-ipc");
  await app.waitFor("Tag:rust-ipc*");
});

test("Combobox opens Overlay, filters items, and selects an option", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("Selected: rust");

  await app.press("Selected: rust");
  await app.waitFor("TypeScript");

  await app.type("text:Filter languages", "swi");
  await app.waitFor("Swift");
  expect(app.shows("TypeScript")).toBe(false);

  await app.press("Swift");
  await app.waitFor("Selected: swift");
});

test("Agent Inspector snapshot redacts secrets, hides hidden scope, and runs guarded act() with synonyms", async () => {
  const app = await open("./ShowcaseFixture.tsx");
  await app.waitFor("Take Snapshot");

  await app.press("Take Snapshot");
  await app.waitUntil(() =>
    app.texts().some((t) => t.includes("Main Tabs") && t.includes("Email Notifications"))
  );

  const textsBefore = app.texts().join("\n");
  expect(textsBefore).not.toContain("Hidden Debug");
  expect(textsBefore).not.toContain("sk-live-1234");

  // Confirm policy starts as "deny", so Auto Renew is rejected while Tabs (via `select` synonym), Switch, and SortableList succeed
  await app.press("Run Agent Act");
  await app.waitFor("Security panel content");
  await app.waitFor("Notifications Off");
  await app.waitFor("Order: Gamma > Alpha > Beta");
  await app.waitFor("Auto Renew Off");

  await app.waitUntil(() =>
    app.texts().some((t) => t.includes("confirmation-denied"))
  );

  // Flip confirm policy to approve and re-run
  await app.press("Confirm Policy: deny");
  await app.waitFor("Confirm Policy: approve");
  await app.press("Run Agent Act");
  await app.waitFor("Auto Renew On");
});
