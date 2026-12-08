import { expect, open, test } from "nsh/test";

test("SearchField types, narrows Pipeline Queue, clears via custom slot, and restores list", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Compile arm64 + x86_64");

  await app.type("text:Filter pipeline steps...", "Publish");
  await app.waitFor("Publish GitHub release");
  await app.waitUntil(() => !app.shows("Compile arm64 + x86_64"));
  expect(app.shows("role:button[Clear search]")).toBe(true);

  await app.press("role:button[Clear search]");
  await app.waitFor("Compile arm64 + x86_64");
  expect(app.shows("role:button[Clear search]")).toBe(false);
});

test("Tabs switches between Pipeline and Security panels", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Pipeline Queue");
  expect(app.shows("Auto-Deploy on Push")).toBe(false);

  await app.press("Security");
  await app.waitFor("Auto-Deploy on Push");
  expect(app.shows("Pipeline Queue")).toBe(false);
});

test("PropSpec.from inherits parent slot value and emits observe() change on ChannelTags", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Stable");
  await app.waitFor("Canary");

  await app.press("role:button[Select channel Beta]");
  await app.waitFor('[user] Release Channel.value = "Beta"');
});

test("Combobox opens Overlay, filters items with typeahead, and selects an option", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Europe (eu-west)");

  await app.press("Europe (eu-west)");
  await app.waitFor("North America (us-east)");

  await app.type("text:Filter regions...", "asi");
  await app.waitFor("Asia Pacific (ap-east)");
  expect(app.shows("North America (us-east)")).toBe(false);

  await app.press("Asia Pacific (ap-east)");
  await app.waitFor('[user] Region.value = "ap-east"');
  expect(app.shows("Europe (eu-west)")).toBe(false);

  // Re-opening Combobox shows all options because query resets cleanly on close
  await app.press("Asia Pacific (ap-east)");
  await app.waitFor("Europe (eu-west)");
  await app.waitFor("North America (us-east)");
});

test("SortableList Promote Last moves Publish GitHub release to the top of Pipeline Queue", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Compile arm64 + x86_64");
  await app.waitFor("Publish GitHub release");

  const before = app.texts();
  expect(before.indexOf("Compile arm64 + x86_64")).toBeLessThan(
    before.indexOf("Publish GitHub release")
  );

  await app.press("role:button[Promote Last]");
  await app.waitUntil(() => {
    const after = app.texts();
    return (
      after.indexOf("Publish GitHub release") <
      after.indexOf("Compile arm64 + x86_64")
    );
  });
});

test("Dialog and Menu open interactively via triggers, verify checksums, and dismiss cleanly", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Webhook");

  await app.press("role:button[Webhook]");
  await app.waitFor("Release Webhook");
  await app.press("Done");
  await app.waitUntil(() => !app.shows("Release Webhook"));

  await app.press("Actions ▾");
  await app.waitFor("Verify SHA-256 Checksums");
  await app.press("Verify SHA-256 Checksums");
  await app.waitFor("Checksums: Verified · Webhook: hooks.shipyard.dev/staging");

  // Promote last item, then reset queue order via 3rd Menu item (must be clickable above Release Channel)
  await app.press("role:button[Promote Last]");
  await app.waitUntil(() => {
    const mid = app.texts();
    return (
      mid.indexOf("Publish GitHub release") <
      mid.indexOf("Compile arm64 + x86_64")
    );
  });
  await app.press("Actions ▾");
  await app.waitFor("Reset Queue Order");
  await app.press("Reset Queue Order");
  await app.waitUntil(() => {
    const restored = app.texts();
    return (
      restored.indexOf("Compile arm64 + x86_64") <
      restored.indexOf("Publish GitHub release")
    );
  });
});
