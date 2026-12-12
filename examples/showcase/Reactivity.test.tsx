import { expect, open, test } from "nsh/test";

test("createParts forwards accessibilityLabel for offPage ref reclamation, updates dynamic slot keys, and supports 0-arg reactive children + defaultOpen", async () => {
  const app = await open("./ReactivityFixture.tsx");

  // Combobox.Root defaultOpen receives anchor ref and renders open content on initial mount.
  await app.waitFor("Rust Option");
  await app.waitFor("Child v1");
  await app.waitFor("DynOpt:alpha:off");

  // 1. Inspect nested `Tabs.Root accessibilityLabel="Nested Dynamic Tabs"` ref & outer `testId` before switching away.
  await app.press("Inspect Nested Ref");
  await app.waitUntil(() =>
    app.texts().some((t) => t.startsWith("Refs: first=c") && t.includes("outerTestId=outer.tabs"))
  );

  // Switch away using the derived `nsh test` id selector (`id:outer.tabs.away`) -> proves testID seam!
  await app.press("id:outer.tabs.away");
  await app.waitFor("Away Panel");
  await app.press("id:outer.tabs.home");
  await app.waitFor("Nested One");
  await app.press("Inspect Nested Ref");
  await app.waitUntil(() => app.texts().some((t) => t.includes("same=true")));

  // 2. Dynamic slot `value` key updates re-subscribe `selects` (`alpha` off -> `beta` on).
  await app.press("Switch DynKey");
  await app.waitFor("DynOpt:beta:on");

  // 3. 0-arg reactive child function updates reactively when signal changes.
  await app.press("Update Reactive Child");
  await app.waitFor("Child v2");

  // 4. Clearing `<Each>` list unmounts dynamic Tabs.Tab parts cleanly without errors.
  await app.press("Clear Rows");
  await app.waitUntil(() => !app.shows("Row r1"));
  expect(app.shows("Row r3")).toBe(false);
});
