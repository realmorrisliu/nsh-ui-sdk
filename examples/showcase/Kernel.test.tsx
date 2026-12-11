import { expect, test } from "nsh/test";
import {
  createChange,
  createController,
  createStore,
  defineFeature,
  definePrimitive,
  sameSlotBinding,
  selects,
  subscribePart,
  withSource,
} from "nsh-ui-sdk";
import {
  PROTOCOL_VERSION,
  REDACTED,
  captureScopeFor,
  createAgent,
  declareOffPage,
  hmacSha256Hex,
  mintConfirmTokenAt,
  resolveActionSynonym,
  verifyConfirmTokenAt,
} from "nsh-ui-sdk/agent";
import { emitExternalChange, registerExternal } from "../../src/agent/registry";
import {
  arrayMove,
  computeDragDelta,
  createFocusRecovery,
  createLayerStack,
  createPopup,
  createReorder,
  createRovingFocus,
  createSelection,
  createTypeahead,
  dropIndex,
  isComposingKeyEvent,
} from "nsh-ui-sdk/behaviors";
import { observe, type ObservedChange } from "nsh-ui-sdk/observe";
import { combobox, dialog, menu, searchField, sortableList, tabs } from "nsh-ui-sdk/primitives";
import {
  assertPattern,
  checkPattern,
  createKeyEvent,
  createMockViewRef,
  createPanEvent,
} from "nsh-ui-sdk/testing";
import actSynonymsFixture from "../../spec/fixtures/act-synonyms.json";
import actV03Fixture from "../../spec/fixtures/act-v03.json";
import guardrailsFixture from "../../spec/fixtures/guardrails.json";
import ipcWireFixture from "../../spec/fixtures/ipc-wire.json";
import offpageRevealsFixture from "../../spec/fixtures/offpage-reveals.json";
import snapshotBasicFixture from "../../spec/fixtures/snapshot-basic.json";

test("kernel store + subscribePart O(1) selects notifies only affected parts (a, b) and 0 for c", () => {
  const store = createStore({ highlighted: "a", unrelated: 0 }, ["highlighted"]);
  let hitsA = 0;
  let hitsB = 0;
  let hitsC = 0;

  const partA = {
    slot: "item",
    key: "a",
    mapKey: "item:a",
    id: "list-1",
    api: {},
    store,
    props: { value: "a" },
    ref: undefined,
  };
  const partB = { ...partA, key: "b", mapKey: "item:b", props: { value: "b" } };
  const partC = { ...partA, key: "c", mapKey: "item:c", props: { value: "c" } };

  const spec = selects<{ highlighted: string; unrelated: number }>({
    highlighted: ({ key }) => [key],
  });

  const unsubA = subscribePart(store, partA, spec, () => {
    hitsA++;
  });
  const unsubB = subscribePart(store, partB, spec, () => {
    hitsB++;
  });
  const unsubC = subscribePart(store, partC, spec, () => {
    hitsC++;
  });

  // Move highlighted a -> b: a and b notify once, c receives 0 notifications
  store.set({ highlighted: "b" });
  expect(hitsA).toBe(1);
  expect(hitsB).toBe(1);
  expect(hitsC).toBe(0);

  // Unrelated key change notifies none of the 3 parts
  store.set({ unrelated: 1 });
  expect(hitsA).toBe(1);
  expect(hitsB).toBe(1);
  expect(hitsC).toBe(0);

  // Move highlighted b -> c: b and c notify, a stays at 1
  store.set({ highlighted: "c" });
  expect(hitsA).toBe(1);
  expect(hitsB).toBe(2);
  expect(hitsC).toBe(1);

  unsubA();
  unsubB();
  unsubC();
});

test("defineFeature + instance.use extends slots and api cleanly and restores on dispose", () => {
  const keyLog: string[] = [];
  const box = definePrimitive({
    name: "feature-box",
    state: () => ({ count: 0 }),
    api: (ctx) => ({
      inc: () => {
        ctx.store.set({ count: ctx.store.get().count + 1 });
        return true;
      },
    }),
    slots: (slot) => ({
      trigger: slot({
        bindings: () => ({
          role: "button",
          captureKeys: ["enter"],
          onKeyDown: (e) => {
            keyLog.push(`base:${e.key}`);
          },
        }),
      }),
    }),
  });

  const shortcutFeature = defineFeature({
    name: "double-inc",
    setup(ctx) {
      ctx.extendSlot("trigger", {
        bindings: () => ({
          captureKeys: ["space"],
          accessibilityHint: "Double increments",
          onKeyDown: (e) => {
            keyLog.push(`feat:${e.key}`);
          },
        }),
      });
      return {
        api: {
          doubleInc: () => {
            ctx.api.inc();
            ctx.api.inc();
          },
        },
      };
    },
  });

  const instA = box.create({ id: "fb-a" });
  const instB = box.create({ id: "fb-b" });

  let slotChanges = 0;
  instA.onSlotsChange(() => {
    slotChanges++;
  });

  const dispose = instA.use(shortcutFeature);
  expect(instA.features.has("double-inc")).toBe(true);
  expect(instB.features.has("double-inc")).toBe(false);
  expect(slotChanges).toBe(1);

  // API extension works on instA and does not leak to instB
  (instA.api as any).doubleInc();
  expect(instA.store.get().count).toBe(2);
  expect((instB.api as any).doubleInc).toBe(undefined);

  // Slot bindings merge captureKeys and chain event handlers on instA only
  const partA = instA.part("trigger", {});
  const bindingA = instA.slots.trigger.bindings!(instA.store.get(), partA);
  expect(bindingA.accessibilityHint).toBe("Double increments");
  expect(bindingA.captureKeys).toEqual(["enter", "space"]);
  bindingA.onKeyDown?.(createKeyEvent("Enter"));
  expect(keyLog).toEqual(["base:Enter", "feat:Enter"]);

  const partB = instB.part("trigger", {});
  const bindingB = instB.slots.trigger.bindings!(instB.store.get(), partB);
  expect(bindingB.accessibilityHint).toBe(undefined);
  expect(bindingB.captureKeys).toEqual(["enter"]);

  // Disposing restores original slot definition and removes extended api
  dispose();
  expect(instA.features.has("double-inc")).toBe(false);
  expect((instA.api as any).doubleInc).toBe(undefined);
  const restored = instA.slots.trigger.bindings!(instA.store.get(), partA);
  expect(restored.accessibilityHint).toBe(undefined);
  expect(restored.captureKeys).toEqual(["enter"]);

  instA.destroy();
  instB.destroy();
});

test("createPopup nested overlay layer stack dismisses only the top-most layer", () => {
  const stack = createLayerStack();

  const makePopupPrimitive = (name: string) =>
    definePrimitive({
      name,
      state: (opts: { defaultOpen?: boolean }) => ({
        open: opts.defaultOpen ?? false,
      }),
      api: (ctx) => ({
        popup: createPopup(ctx, { stack }),
      }),
      slots: () => ({}),
    });

  const outerInst = makePopupPrimitive("dialog").create({ id: "dialog-1" });
  const innerInst = makePopupPrimitive("popover").create({ id: "popover-1" });
  const outer = outerInst.api.popup;
  const inner = innerInst.api.popup;

  outer.open();
  expect(outer.isOpen()).toBe(true);
  expect(outer.isTop()).toBe(true);
  expect(stack.ids()).toEqual(["dialog-1"]);

  inner.open();
  expect(inner.isOpen()).toBe(true);
  expect(inner.isTop()).toBe(true);
  expect(outer.isTop()).toBe(false);
  expect(stack.ids()).toEqual(["dialog-1", "popover-1"]);

  // Non-top layer ignores Escape (onCancel) and press-outside while nested child is open
  outer.onCancel();
  outer.onPressOutside();
  expect(outer.isOpen()).toBe(true);
  expect(inner.isOpen()).toBe(true);

  // First Escape dismisses ONLY top-most inner popup
  inner.onCancel();
  expect(inner.isOpen()).toBe(false);
  expect(outer.isOpen()).toBe(true);
  expect(outer.isTop()).toBe(true);
  expect(stack.ids()).toEqual(["dialog-1"]);

  // Second dismissal (press outside) now closes outer popup
  outer.onPressOutside();
  expect(outer.isOpen()).toBe(false);
  expect(stack.size()).toBe(0);

  outerInst.destroy();
  innerInst.destroy();
});

test("createReorder pan gesture support computes drag delta, commits drag, and cancels cleanly", () => {
  expect(computeDragDelta({ x: 0, y: 10 }, { itemExtent: 44 })).toBe(0);
  expect(computeDragDelta({ x: 0, y: 24 }, { itemExtent: 44 })).toBe(1);
  expect(computeDragDelta({ x: 0, y: 92 }, { itemExtent: 44 })).toBe(2);
  expect(computeDragDelta({ x: 0, y: -50 }, { itemExtent: 44 })).toBe(-1);
  expect(computeDragDelta({ x: 60, y: 0 }, { axis: "horizontal", itemExtent: 50 })).toBe(1);

  let order = ["Alpha", "Beta", "Gamma", "Delta"];
  let lastReason = "";
  let lastSource = "";

  const r = createReorder({
    keys: () => order,
    itemExtent: 40,
    onCommit: (next, details) => {
      order = next;
      lastReason = details.reason;
      lastSource = details.source;
    },
  });

  // Start drag on "Alpha" (index 0), preview move down 2 slots, commit on pan end
  r.onPanStart("Alpha", createPanEvent({ x: 0, y: 0 }));
  r.onPanMove({ translation: { x: 0, y: 80 } });
  expect(r.draft()?.order).toEqual(["Beta", "Gamma", "Alpha", "Delta"]);
  expect(r.onPanEnd(createPanEvent({ x: 0, y: 80 }))).toBe(true);
  expect(order).toEqual(["Beta", "Gamma", "Alpha", "Delta"]);
  expect(lastReason).toBe("drag");
  expect(lastSource).toBe("pointer");

  // Cancelled pan restores without committing
  r.onPanStart("Delta", createPanEvent({ x: 0, y: 0 }));
  expect(r.onPanEnd(createPanEvent({ x: 0, y: -120 }, { cancelled: true }))).toBe(false);
  expect(order).toEqual(["Beta", "Gamma", "Alpha", "Delta"]);
  expect(r.draft()).toBe(null);

  // Also test SortableList primitive's item slot pan bindings end-to-end
  const sl = sortableList.create({
    id: "sl-pan-1",
    defaultOrder: ["One", "Two", "Three"],
  });
  const partOne = sl.part("item", { value: "One", label: "One" });
  const bindings = sl.slots.item.bindings!(sl.store.get(), partOne);
  bindings.onLayout?.({
    bounds: { origin: { x: 0, y: 0 }, size: { width: 200, height: 50 } },
  });
  bindings.onPanStart?.(createPanEvent({ x: 0, y: 0 }));
  expect(sl.store.get().grabbed).toBe("One");
  bindings.onPanEnd?.(createPanEvent({ x: 0, y: 100 }));
  expect(sl.store.get().order).toEqual(["Two", "Three", "One"]);
  sl.destroy();
});

test("nsh-ui-sdk/testing checkPattern verifies roving focus, disabled skip, Escape dismissal, and selects O(1)", () => {
  const tabsInst = tabs.create({ id: "chk-tabs-1", defaultValue: "a" });
  const tabsRes = assertPattern(tabsInst, {
    roving: {
      slot: "tab",
      items: [
        { value: "a", label: "Tab A" },
        { value: "b", label: "Tab B", disabled: true },
        { value: "c", label: "Tab C" },
      ],
    },
    selects: {
      slot: "tab",
      items: [{ value: "a" }, { value: "b" }, { value: "c" }],
      stateKey: "value",
      from: "a",
      to: "b",
      unaffectedValue: "c",
    },
  });
  expect(tabsRes.ok).toBe(true);
  expect(tabsRes.passed).toEqual([
    "roving:single-tab-stop",
    "roving:disabled-item-skip",
    "selects:o1-isolation",
  ]);
  tabsInst.destroy();

  const comboInst = combobox.create({ id: "chk-combo-1" });
  const comboRes = assertPattern(comboInst, {
    dismiss: {
      open: () => comboInst.api.setOpen(true),
      isOpen: () => comboInst.api.isOpen(),
      slot: "content",
      keySlot: "trigger",
      mode: "both",
    },
    selects: {
      slot: "item",
      items: [{ value: "rust" }, { value: "ts" }, { value: "swift" }],
      stateKey: "highlighted",
      from: "rust",
      to: "ts",
      unaffectedValue: "swift",
    },
  });
  expect(comboRes.ok).toBe(true);
  expect(comboRes.passed).toEqual([
    "dismiss:onCancel",
    "dismiss:escape-key",
    "selects:o1-isolation",
  ]);
  comboInst.destroy();

  // Negative test: broken roving focus with all items focusable fails checkPattern
  const broken = definePrimitive({
    name: "broken-tabs",
    state: () => ({ value: "a" }),
    api: () => ({}),
    slots: (slot) => ({
      tab: slot<{ value: string; disabled?: boolean }>({
        bindings: () => ({ focusable: true }),
      }),
    }),
  }).create({ id: "broken-1" });

  const brokenRes = checkPattern(broken, {
    roving: {
      slot: "tab",
      items: [{ value: "a" }, { value: "b", disabled: true }],
    },
  });
  expect(brokenRes.ok).toBe(false);
  expect(brokenRes.failures.length).toBeGreaterThan(0);
  broken.destroy();
});

test("createChange honors controlled mode, details.cancel(), and withSource()", () => {
  let canceledCount = 0;
  const counter = definePrimitive({
    name: "counter",
    state: (opts: { value?: number; defaultValue?: number }) => ({
      value: opts.value ?? opts.defaultValue ?? 0,
    }),
    controlled: ["value"],
    sync: (opts) => (opts.value === undefined ? {} : { value: opts.value }),
    api: (ctx) => {
      const change = createChange<any, { value: number }>(ctx);
      return {
        setValue: (v: number) => change("value", v, { reason: "imperative" }),
      };
    },
    slots: () => ({}),
    agent: { actions: ["setValue"] },
  });

  const events: ObservedChange[] = [];
  const unsub = observe((c) => events.push(c));

  const inst = counter.create({
    id: "counter-test-1",
    defaultValue: 1,
    onValueChange: (val: number, details: any) => {
      if (val < 0) {
        canceledCount++;
        details.cancel();
      }
    },
  } as any);

  expect(inst.api.setValue(-5)).toBe(false);
  expect(canceledCount).toBe(1);
  expect(inst.store.get().value).toBe(1);

  withSource("agent", () => {
    expect(inst.api.setValue(42)).toBe(true);
  });
  expect(inst.store.get().value).toBe(42);
  expect(events.length).toBe(1);
  expect(events[0].source).toBe("agent");
  expect(events[0].previous).toBe(1);
  expect(events[0].value).toBe(42);

  unsub();
  inst.destroy();
});

test("createController attaches, forwards calls, hides internal, and detaches safely", () => {
  const ctrl = createController<{ getValue: () => number; setValue: (n: number) => boolean }>();
  expect(ctrl.getValue()).toBe(undefined);

  const p = definePrimitive({
    name: "ctrl-box",
    options: { controller: "value" },
    state: () => ({ value: 10 }),
    api: (ctx) => ({
      getValue: () => ctx.store.get().value,
      setValue: (n: number) => {
        ctx.store.set({ value: n });
        return true;
      },
      internal: { secretMethod: () => "hidden" },
    }),
    slots: () => ({}),
  });

  const inst = p.create({ id: "ctrl-1", controller: ctrl });
  expect(ctrl.getValue()).toBe(10);
  expect((ctrl as any).internal).toBe(undefined);
  ctrl.setValue(99);
  expect(ctrl.getValue()).toBe(99);

  inst.destroy();
  expect(ctrl.getValue()).toBe(undefined);
});

test("createSelection handles single, multiple, Shift-range extend, and cancellation", () => {
  let current: string[] = [];
  let multi = true;
  let cancelNext = false;

  const sel = createSelection({
    keys: () => current,
    set: (next) => {
      if (cancelNext) return false;
      current = next;
      return true;
    },
    order: () => ["a", "b", "c", "d"],
    selectable: (k) => k !== "c",
    multiple: () => multi,
  });

  sel.replace("a", { reason: "item-press" });
  expect(current).toEqual(["a"]);

  sel.extend("d", { additive: false }, { reason: "item-press" });
  expect(current).toEqual(["a", "b", "d"]);

  cancelNext = true;
  expect(sel.toggle("b", { reason: "item-press" })).toBe(false);
  expect(current).toEqual(["a", "b", "d"]);

  cancelNext = false;
  sel.toggleAll({ reason: "keyboard" });
  expect(current).toEqual([]);

  multi = false;
  sel.select("b", { reason: "item-press" });
  expect(current).toEqual(["b"]);
});

test("createTypeahead cycles matching labels and skips disabled items", () => {
  let active: string | null = null;
  let lastMatch = "";
  const ta = createTypeahead({
    items: () => [
      { key: "apple", label: "Apple" },
      { key: "apricot", label: "Apricot", disabled: true },
      { key: "avocado", label: "Avocado" },
      { key: "banana", label: "Banana" },
    ],
    activeKey: () => active,
    onMatch: (key) => {
      active = key;
      lastMatch = key;
    },
  });

  expect(ta.onKeyDown(createKeyEvent("a"))).toBe(true);
  expect(lastMatch).toBe("apple");

  // Repeated "a" skips disabled Apricot and wraps to Avocado
  expect(ta.onKeyDown(createKeyEvent("a"))).toBe(true);
  expect(lastMatch).toBe("avocado");
  ta.reset();
});

test("createReorder and arrayMove commit reordered keys with source attribution", () => {
  expect(arrayMove(["a", "b", "c"], 2, 0)).toEqual(["c", "a", "b"]);

  let order = ["one", "two", "three"];
  let lastSource = "";
  const r = createReorder({
    keys: () => order,
    onCommit: (next, details) => {
      order = next;
      lastSource = details.source;
    },
  });

  r.start("three");
  r.moveBy(-2);
  expect(r.draft()?.order).toEqual(["three", "one", "two"]);
  expect(r.commit("keyboard")).toBe(true);
  expect(order).toEqual(["three", "one", "two"]);
  expect(lastSource).toBe("keyboard");
});

test("Agent Bridge watches earlier-mounted instances and enforces secret/closed guards", async () => {
  const tokenBox = definePrimitive({
    name: "token-box",
    state: () => ({ value: "super-secret" }),
    api: (ctx) => ({
      setValue: (v: string) => {
        ctx.store.set({ value: v });
        return true;
      },
    }),
    slots: () => ({}),
    agent: {
      actions: ["setValue"],
      secret: true,
      label: () => "API Token",
    },
  });

  // Mounted BEFORE createAgent() is called -> tests watchEarlier()
  const inst = tokenBox.create({ id: "tok-1" });
  const agent = createAgent();

  const snap = agent.snapshot();
  const found = snap.find((c) => c.label === "API Token");
  expect(found).toBeTruthy();
  expect(found?.value).toBe(REDACTED);

  const res = await agent.act([
    { ref: "API Token", action: "setValue", args: ["new-secret"] },
  ]);
  expect(res[0].ok).toBe(true);
  expect(inst.store.get().value).toBe("new-secret");

  inst.destroy();
});

test("Agent Bridge act() synonyms and settle verification match spec/fixtures/act-synonyms.json", async () => {
  // Golden conformance against every case in spec/fixtures/act-synonyms.json
  expect(actSynonymsFixture.schemaVersion).toBe("0.3.0");
  for (const tc of actSynonymsFixture.cases) {
    const resolved = resolveActionSynonym(
      tc.step.action,
      (tc.step as { args?: unknown[] }).args ?? [],
      tc.availableActions,
      tc.state
    );
    if (tc.resolved === null) {
      expect(resolved).toBe(null);
    } else {
      expect(resolved?.action).toBe(tc.resolved.action);
      expect(resolved?.args).toEqual(tc.resolved.args);
    }
  }

  // End-to-end act() with synonyms and post-action settle verification (did-not-take vs idempotent noop)
  const agent = createAgent();

  const combo = combobox.create({
    id: "syn-combo-1",
    accessibilityLabel: "Synonym Combo",
  });
  const [rOpen] = await agent.act([{ ref: "Synonym Combo", action: "open" }]);
  expect(rOpen.ok).toBe(true);
  expect(combo.api.isOpen()).toBe(true);

  const [rHide] = await agent.act([{ ref: "Synonym Combo", action: "hide" }]);
  expect(rHide.ok).toBe(true);
  expect(combo.api.isOpen()).toBe(false);

  const [rToggle] = await agent.act([{ ref: "Synonym Combo", action: "toggle" }]);
  expect(rToggle.ok).toBe(true);
  expect(combo.api.isOpen()).toBe(true);
  combo.destroy();

  // Controlled primitive that silently rejects value writes -> reports "did-not-take"
  const silentReject = definePrimitive({
    name: "silent-reject",
    state: (opts: { value?: string }) => ({ value: opts.value ?? "same" }),
    controlled: ["value"],
    sync: (opts) => (opts.value === undefined ? {} : { value: opts.value }),
    api: (ctx) => {
      const change = createChange<any, { value: string }>(ctx);
      return {
        setValue: (v: string) => change("value", v),
      };
    },
    slots: () => ({}),
    agent: { actions: ["setValue"], label: () => "Silent Reject Field" },
  });

  const sr = silentReject.create({
    id: "sr-1",
    value: "same",
    onValueChange: () => {
      // Deliberately do NOT sync back -> silent rejection
    },
  } as any);

  const [rejectRes] = await agent.act([
    { ref: "Silent Reject Field", action: "setValue", args: ["ignored"] },
  ]);
  expect(rejectRes.ok).toBe(false);
  expect(rejectRes.error).toBe("did-not-take");

  // Idempotent no-op to the same value succeeds cleanly
  const [noopRes] = await agent.act([
    { ref: "Silent Reject Field", action: "setValue", args: ["same"] },
  ]);
  expect(noopRes.ok).toBe(true);
  sr.destroy();
});

test("Agent Bridge offPage + reveals auto-expansion & confirm fail-closed match spec/fixtures/offpage-reveals.json", async () => {
  expect(offpageRevealsFixture.schemaVersion).toBe("0.3.0");
  const agent = createAgent();

  const tabInst = tabs.create({
    id: "offpage-tabs-1",
    defaultValue: "general",
    accessibilityLabel: "OffPage Demo Tabs",
  });
  // Mount tab items so closed-option validation recognizes "general" and "security"
  const unbindGen = tabInst.bindRef(
    tabInst.part("tab", { value: "general", label: "General" }),
    createMockViewRef("general")
  );
  const unbindSec = tabInst.bindRef(
    tabInst.part("tab", { value: "security", label: "Security" }),
    createMockViewRef("security")
  );

  const switchPrim = definePrimitive({
    name: "switch",
    state: (opts: { defaultChecked?: boolean }) => ({
      checked: opts.defaultChecked ?? false,
    }),
    controlled: ["checked"],
    api: (ctx) => {
      const change = createChange<any, { checked: boolean }>(ctx);
      return {
        setChecked: (v: boolean) => change("checked", v),
      };
    },
    slots: () => ({}),
    agent: { actions: ["setChecked"] },
  });

  let generalChild: ReturnType<typeof switchPrim.create> | undefined;
  let securityChild: ReturnType<typeof switchPrim.create> | undefined;

  const mountGeneralChild = (checked = false) => {
    generalChild = switchPrim.create({
      id: "compact-mode-headless",
      defaultChecked: checked,
      accessibilityLabel: "Headless Compact Mode",
    } as any);
    captureScopeFor(generalChild, {
      section: "Workspace",
      reveal: { revealer: tabInst, value: "general" },
    });
  };

  const mountSecurityChild = () => {
    securityChild = switchPrim.create({
      id: "2fa-headless",
      defaultChecked: false,
      accessibilityLabel: "Headless 2FA",
    } as any);
    captureScopeFor(securityChild, {
      section: "Workspace",
      confirm: "Approve security change",
      reveal: { revealer: tabInst, value: "security" },
    });
  };

  // Simulate reactive panel mount/unmount when Tabs value changes
  const unsubTabs = tabInst.store.subscribe((changed) => {
    if (!changed.includes("value")) return;
    const val = tabInst.store.get().value;
    if (val === "general") {
      securityChild?.destroy();
      securityChild = undefined;
      if (!generalChild) mountGeneralChild(false);
    } else if (val === "security") {
      generalChild?.destroy();
      generalChild = undefined;
      if (!securityChild) mountSecurityChild();
    }
  });

  // Phase 1: General tab active
  mountGeneralChild(false);
  const snap1 = agent.snapshot({ section: "Workspace" });
  const compact1 = snap1.find((c) => c.label === "Headless Compact Mode");
  expect(compact1).toBeTruthy();
  expect(compact1?.offPage).toBe(undefined);
  const originalRef = compact1!.ref;

  // Phase 2: Switch to Security tab -> Compact Mode becomes offPage: true
  tabInst.api.setValue("security");
  const snap2 = agent.snapshot({ section: "Workspace" });
  const compact2 = snap2.find((c) => c.ref === originalRef);
  expect(compact2?.offPage).toBe(true);
  const twoFa = snap2.find((c) => c.label === "Headless 2FA");
  expect(twoFa?.confirm).toBe("Approve security change");

  // Phase 3: act() on offPage Compact Mode auto-switches tab to general, reuses ref, and toggles
  const [toggleRes] = await agent.act([{ ref: originalRef, action: "toggle" }]);
  expect(toggleRes).toEqual({
    ok: true,
    ref: originalRef,
    action: "toggle",
    state: { checked: true },
  });
  expect(tabInst.api.getValue()).toBe("general");
  expect(generalChild?.store.get().checked).toBe(true);
  const snap3 = agent.snapshot({ section: "Workspace" });
  const compact3 = snap3.find((c) => c.ref === originalRef);
  expect(compact3?.offPage).toBe(undefined);
  expect(compact3?.checked).toBe(true);

  // Phase 4: Denied confirm on now-offPage 2FA fails closed WITHOUT switching tab away from general
  const [deniedRes] = await agent.act(
    [{ ref: twoFa!.ref, action: "setChecked", args: [true] }],
    { allow: () => false }
  );
  expect(deniedRes.ok).toBe(false);
  expect(deniedRes.error).toBe("confirmation-denied");
  expect(tabInst.api.getValue()).toBe("general");

  unsubTabs();
  generalChild?.destroy();
  securityChild?.destroy();
  unbindGen();
  unbindSec();
  tabInst.destroy();
});

test("spec/fixtures golden schemas (snapshot-basic, guardrails, ipc-wire) conform to runtime", async () => {
  expect(snapshotBasicFixture.schemaVersion).toBe("0.3.0");
  expect(guardrailsFixture.redactedSentinel).toBe(REDACTED);
  expect(ipcWireFixture.protocol).toBe(PROTOCOL_VERSION);
  expect(ipcWireFixture.protocol).toBe("nsh-agent/0.3");

  // Verify 25-item snapshot truncation + `more` + uncapped `query({ within })` matches snapshot-basic.json
  const agent = createAgent();
  const bigCombo = combobox.create({
    id: "big-combo-1",
    defaultValue: "opt-01",
    accessibilityLabel: "Fixture Country",
  });
  captureScopeFor(bigCombo, { section: "Fixture > Profile" });

  const unbinds: (() => void)[] = [];
  for (let i = 1; i <= 30; i++) {
    const num = String(i).padStart(2, "0");
    const part = bigCombo.part("item", {
      value: `opt-${num}`,
      label: `Option ${num}`,
      order: i,
    });
    unbinds.push(bigCombo.bindRef(part, createMockViewRef(`opt-${num}`)));
  }

  const snap = agent.snapshot({ section: "Fixture" });
  const country = snap.find((c) => c.label === "Fixture Country");
  expect(country).toBeTruthy();
  expect(country?.items?.length).toBe(25);
  expect(country?.more).toBe(5);

  const qWithin = agent.query({ within: "Fixture Country", text: "28" });
  expect(qWithin.items).toEqual([
    { value: "opt-28", label: "Option 28", disabled: false },
  ]);

  // Verify closed-option validation matches guardrails.json
  const [badOpt] = await agent.act([
    { ref: "Fixture Country", action: "setValue", args: ["cobol"] },
  ]);
  expect(badOpt.ok).toBe(false);
  expect(badOpt.error).toBe("invalid-option:cobol");

  for (const u of unbinds) u();
  bigCombo.destroy();
});

test("agent target resolution matches ref -> case-insensitive label -> exact id fallback (and excludes hidden)", async () => {
  const agent = createAgent();
  const visibleTabs = tabs.create({
    id: "sdk.lookup.tabs",
    defaultValue: "a",
    accessibilityLabel: "Lookup Tabs",
  });
  const unbindA = visibleTabs.bindRef(
    visibleTabs.part("tab", { value: "a", label: "Tab A", order: 1 }),
    createMockViewRef("a")
  );
  const unbindB = visibleTabs.bindRef(
    visibleTabs.part("tab", { value: "b", label: "Tab B", order: 2 }),
    createMockViewRef("b")
  );

  const hiddenTabs = tabs.create({
    id: "sdk.lookup.hidden",
    defaultValue: "x",
    accessibilityLabel: "Hidden Lookup Tabs",
  });
  captureScopeFor(hiddenTabs, { hidden: true });

  // Query `within` by exact instance `id`
  const qById = agent.query({ within: "sdk.lookup.tabs", text: "Tab B" });
  expect(qById.components.length).toBe(1);
  expect(qById.items).toEqual([{ value: "b", label: "Tab B", disabled: false }]);

  // Act by exact instance `id`
  const [actById] = await agent.act([
    { ref: "sdk.lookup.tabs", action: "select", args: ["b"] },
  ]);
  expect(actById.ok).toBe(true);
  expect(visibleTabs.api.getValue()).toBe("b");

  // Hidden component remains unaddressable even via exact `id`
  const [hiddenAct] = await agent.act([
    { ref: "sdk.lookup.hidden", action: "select", args: ["y"] },
  ]);
  expect(hiddenAct.ok).toBe(false);
  expect(hiddenAct.error).toBe("not-found");

  unbindA();
  unbindB();
  visibleTabs.destroy();
  hiddenTabs.destroy();
});

test("partsMap lease/sweep reclaims unmounted dynamic parts and sameSlotBinding ignores fresh closures", async () => {
  const inst = tabs.create({ id: "leak-tabs", defaultValue: "t0" });

  for (let cycle = 0; cycle < 50; cycle++) {
    const part = inst.part("tab", { value: `t${cycle}`, label: `Tab ${cycle}` });
    const release = inst.lease(part);
    const unbind = inst.bindRef(part, createMockViewRef(`t${cycle}`));
    unbind();
    release();
  }

  // Wait for microtask sweep.
  await Promise.resolve();
  expect(inst.partsMap.size).toBe(0);

  // sameSlotBinding treats fresh event closures as equal while detecting data or presence changes.
  const b1 = { role: "button", disabled: false, onPress: () => {} };
  const b2 = { role: "button", disabled: false, onPress: () => {} };
  const b3 = { role: "button", disabled: true, onPress: () => {} };
  const b4 = { role: "button", disabled: false };
  expect(sameSlotBinding(b1, b2)).toBe(true);
  expect(sameSlotBinding(b1, b3)).toBe(false);
  expect(sameSlotBinding(b1, b4)).toBe(false);

  inst.destroy();
});

test("createFocusRecovery isolates per-part focus, defers on microtask, and skips canceled SearchField clear", async () => {
  let focusCalls = 0;
  const fallbackRef = {
    ...createMockViewRef("input"),
    focus() {
      focusCalls++;
    },
  };

  const recovery = createFocusRecovery({ fallback: () => fallbackRef });
  const fakeStore = createStore({ value: "" });
  const clearPart = {
    slot: "clear",
    key: "a",
    mapKey: "clear:a",
    id: "sf-1",
    api: {},
    store: fakeStore,
    props: { id: "a" },
    ref: undefined,
  };
  const siblingPart = {
    ...clearPart,
    key: "b",
    mapKey: "clear:b",
    props: { id: "b" },
  };

  const unbindClear = recovery.bind(createMockViewRef("clear"), clearPart);
  const unbindSibling = recovery.bind(createMockViewRef("sibling"), siblingPart);

  // Focusing clear:a then unmounting clear:b must NOT steal focus.
  recovery.bindings(clearPart).onFocus();
  unbindSibling();
  await Promise.resolve();
  expect(focusCalls).toBe(0);

  // If clear:a transfers focus to another part before unmounting, recovery is suppressed.
  recovery.bindings(clearPart).onBlur();
  unbindClear();
  await Promise.resolve();
  expect(focusCalls).toBe(0);

  // Re-bind clear:a with active focus; unmounting triggers deferred recovery.
  const unbindClear2 = recovery.bind(createMockViewRef("clear2"), clearPart);
  recovery.bindings(clearPart).onFocus();
  unbindClear2();
  expect(focusCalls).toBe(0); // deferred onto microtask
  await Promise.resolve();
  expect(focusCalls).toBe(1);

  // SearchField canceled clear must NOT steal focus onto input.
  let sfInputFocus = 0;
  const sf = searchField.create({
    id: "sf-cancel",
    defaultValue: "abc",
    onValueChange: (_v, details) => details.cancel(),
  });
  const inputPart = sf.part("input", {});
  const unbindSfInput = sf.bindRef(inputPart, {
    ...createMockViewRef("sf-input"),
    focus() {
      sfInputFocus++;
    },
  });
  const sfClearPart = sf.part("clear", {});
  const unbindSfClear = sf.bindRef(sfClearPart, createMockViewRef("sf-clear"));
  sf.slots.clear.press?.(sfClearPart, undefined);
  await Promise.resolve();
  expect(sf.api.getValue()).toBe("abc");
  expect(sfInputFocus).toBe(0);

  unbindSfClear();
  unbindSfInput();
  sf.destroy();
});

test("act() closes async allow TOCTOU, explicit-ID offPage non-fallthrough, and key-exact did-not-take", async () => {
  const agent = createAgent();

  // 1. Async allow TOCTOU: unmount & disable & toggle flip while awaiting confirmation.
  const storeUnmount = createStore({ checked: false, disabled: false, noise: 0 });
  let disposeUnmount: (() => void) | undefined;
  disposeUnmount = registerExternal({
    id: "toctou.unmount",
    explicitId: true,
    component: "switch",
    label: () => "Async Unmount",
    confirm: "Confirm",
    state: () => storeUnmount.get(),
    actions: {
      setChecked: (v: boolean) => {
        storeUnmount.set({ checked: v });
        return true;
      },
    },
  });

  const [unmountRes] = await agent.act(
    [{ ref: "toctou.unmount", action: "toggle" }],
    {
      allow: async () => {
        disposeUnmount?.();
        return true;
      },
    }
  );
  expect(unmountRes.ok).toBe(false);
  expect(unmountRes.error).toBe("not-found");

  // Disable during async allow.
  const disposeDisable = registerExternal({
    id: "toctou.disable",
    explicitId: true,
    component: "switch",
    label: () => "Async Disable",
    confirm: "Confirm",
    disabled: () => storeUnmount.get().disabled,
    state: () => ({ checked: storeUnmount.get().checked }),
    actions: {
      setChecked: (v: boolean) => {
        storeUnmount.set({ checked: v });
        return true;
      },
    },
  });
  const [disableRes] = await agent.act(
    [{ ref: "toctou.disable", action: "toggle" }],
    {
      allow: async () => {
        storeUnmount.set({ disabled: true });
        return true;
      },
    }
  );
  expect(disableRes.ok).toBe(false);
  expect(disableRes.error).toBe("disabled");
  disposeDisable();

  // State flips during async allow -> `toggle` re-resolves against latest live state!
  let flipChecked = false;
  const seenArgs: boolean[] = [];
  const disposeFlip = registerExternal({
    id: "toctou.flip",
    explicitId: true,
    component: "switch",
    label: () => "Async Flip",
    confirm: "Confirm",
    state: () => ({ checked: flipChecked }),
    actions: {
      setChecked: (v: boolean) => {
        seenArgs.push(v);
        flipChecked = v;
        return true;
      },
    },
  });
  const [flipRes] = await agent.act(
    [{ ref: "toctou.flip", action: "toggle" }],
    {
      allow: async () => {
        // Flip from false -> true while user considers confirmation modal.
        flipChecked = true;
        return true;
      },
    }
  );
  expect(flipRes.ok).toBe(true);
  expect(seenArgs).toEqual([false]);
  expect(flipChecked).toBe(false);
  disposeFlip();

  // 2. Explicit-ID offPage non-fallthrough across identical label + section.
  let activeTab = "a";
  const disposeTabs = registerExternal({
    id: "explicit.tabs",
    explicitId: true,
    component: "tabs",
    label: () => "Shared Reveal Tabs",
    reveals: true,
    state: () => ({ value: activeTab }),
    actions: {
      setValue: (v: string) => {
        activeTab = v;
        return true;
      },
    },
  });

  const disposeChildA = registerExternal({
    id: "explicit.child.a",
    explicitId: true,
    component: "switch",
    label: () => "Same Label",
    revealBy: "explicit.tabs",
    revealValue: "a",
    state: () => ({ checked: false }),
    actions: { setChecked: () => true },
  });
  const refA = agent.snapshot().find((c) => c.label === "Same Label")!.ref;
  disposeChildA();

  const disposeChildB = registerExternal({
    id: "explicit.child.b",
    explicitId: true,
    component: "switch",
    label: () => "Same Label",
    revealBy: "explicit.tabs",
    revealValue: "a",
    state: () => ({ checked: false }),
    actions: { setChecked: () => true },
  });
  const refB = agent
    .snapshot({ includeOffPage: false })
    .find((c) => c.label === "Same Label")!.ref;
  expect(refB).not.toBe(refA);
  disposeChildB();
  disposeTabs();

  // 3. Exact `mutation.key` did-not-take verification: mutating unrelated `noise` cannot mask rejected `value`.
  let exactVal = "v1";
  let exactNoise = 0;
  const disposeExact = registerExternal({
    id: "exact.mutation",
    explicitId: true,
    component: "input",
    label: () => "Exact Mutation",
    state: () => ({ value: exactVal, noise: exactNoise }),
    actions: {
      setValue: () => {
        exactNoise++;
        return true;
      },
    },
  });
  const [exactRes] = await agent.act([
    { ref: "exact.mutation", action: "setValue", args: ["v2"] },
  ]);
  expect(exactRes.ok).toBe(false);
  expect(exactRes.error).toBe("did-not-take");
  expect(exactVal).toBe("v1");
  disposeExact();
});

test("nsh-agent/0.3 fail-fast, expect, Section > Label + row + ambiguous, confirmToken, and 100-cap snapshotPage", async () => {
  expect(actV03Fixture.schemaVersion).toBe("0.3.0");
  const agent = createAgent();

  let syncChecked = false;
  const dSync = registerExternal({
    id: "v03.sync",
    explicitId: true,
    component: "switch",
    label: () => "Enable Sync",
    state: () => ({ checked: syncChecked }),
    actions: {
      setChecked: (v: boolean) => {
        syncChecked = v;
        return true;
      },
    },
  });
  captureScopeFor({ id: "v03.sync" }, { section: "Settings > General" });

  // Wait: captureScopeFor runs on registered target or scope passed via external / target object.
  // Register via definePrimitive or re-register with section scope via external/AgentScope semantics:
  dSync();

  const syncPrim = definePrimitive({
    name: "switch",
    state: () => ({ checked: syncChecked }),
    api: (ctx) => ({
      setChecked: (v: boolean) => {
        syncChecked = v;
        ctx.store.set({ checked: v });
        return true;
      },
    }),
    slots: () => ({}),
    agent: { actions: ["setChecked"], label: () => "Enable Sync" },
  });
  const syncInst = syncPrim.create({ id: "v03-sync-inst" });
  captureScopeFor(syncInst, { section: "Settings > General" });

  let del1 = 0;
  let del2 = 0;
  const btnPrim = definePrimitive({
    name: "button",
    state: () => ({}),
    api: () => ({
      press: () => true,
    }),
    slots: () => ({}),
    agent: { actions: ["press"], label: () => "Delete" },
  });
  const b1 = btnPrim.create({ id: "del-1" });
  captureScopeFor(b1, { section: "Items", row: "item-1" });
  const b2 = btnPrim.create({ id: "del-2" });
  captureScopeFor(b2, { section: "Items", row: "item-2" });

  let resetCalls = 0;
  const resetBtn = definePrimitive({
    name: "button",
    state: () => ({}),
    api: () => ({
      press: () => {
        resetCalls++;
        return true;
      },
    }),
    slots: () => ({}),
    agent: { actions: ["press"], label: () => "Reset Account" },
  }).create({ id: "reset-1" });
  captureScopeFor(resetBtn, { confirm: "Confirm account reset" });

  // 1. Fail-fast default vs continueOnError: true + redacted post-action state
  const ff = await agent.actBatch([
    { ref: "Missing", action: "toggle" },
    { ref: "General > Enable Sync", action: "setChecked", args: [true] },
  ]);
  expect(ff.ok).toBe(false);
  expect(ff.stoppedAt).toBe(0);
  expect(ff.results.length).toBe(1);
  expect(syncChecked).toBe(false);

  const ce = await agent.actBatch(
    [
      { ref: "Missing", action: "toggle" },
      { ref: "General > Enable Sync", action: "setChecked", args: [true] },
    ],
    { continueOnError: true }
  );
  expect(ce.ok).toBe(false);
  expect(ce.stoppedAt).toBe(undefined);
  expect(ce.results.length).toBe(2);
  expect(ce.results[1].ok).toBe(true);
  expect(ce.results[1].state).toEqual({ checked: true });
  expect(syncChecked).toBe(true);

  // 2. Ambiguous label vs row disambiguation
  const amb = await agent.act([{ ref: "Delete", action: "press" }]);
  expect(amb[0].ok).toBe(false);
  expect(amb[0].error).toBe("ambiguous");
  expect(amb[0].detail).toContain("row=item-1");

  const byRow = await agent.act([{ ref: "Delete", row: "item-2", action: "press" }]);
  expect(byRow[0].ok).toBe(true);

  // 3. `expect` assertions
  const expOk = await agent.act([
    { ref: "General > Enable Sync", action: "expect", args: [{ checked: true }] },
  ]);
  expect(expOk[0].ok).toBe(true);
  const expFail = await agent.act([
    { ref: "General > Enable Sync", action: "expect", args: ["checked", false] },
  ]);
  expect(expFail[0].ok).toBe(false);
  expect(expFail[0].error).toBe("expectation-failed");

  // 4. Two-phase ct2 HMAC-SHA256 confirmToken + RFC 4231 vector + expiry + tamper + replay rejection
  expect(hmacSha256Hex("Jefe", "what do ya want for nothing?")).toBe(
    "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
  );

  const seenHooks: string[] = [];
  const rFirst = await agent.act([{ ref: "Reset Account", action: "press" }], {
    twoPhaseConfirm: true,
    onConfirmRequest: (req, tok) => seenHooks.push(`${req.action}:${tok}`),
  });
  expect(rFirst[0].ok).toBe(false);
  expect(rFirst[0].error).toBe("confirmation-required");
  const tok = rFirst[0].confirmToken!;
  expect(tok.startsWith("ct2.")).toBe(true);
  expect(tok.split(".").length).toBe(4);
  expect(seenHooks.length).toBe(1);
  expect(resetCalls).toBe(0);

  const tampered = tok.slice(0, -1) + (tok.endsWith("0") ? "1" : "0");
  const rBad = await agent.act([
    { ref: "Reset Account", action: "press", confirmToken: tampered },
  ]);
  expect(rBad[0].error).toBe("confirmation-denied");
  expect(resetCalls).toBe(0);

  const rSecond = await agent.act(
    [{ ref: "Reset Account", action: "press", confirmToken: tok }],
    { allow: () => "require-confirmation" }
  );
  expect(rSecond[0].ok).toBe(true);
  expect(resetCalls).toBe(1);

  // Single-use anti-replay: reusing the exact same confirmToken must fail (even via another createAgent() handle!).
  const secondHandle = createAgent();
  const rReplay = await secondHandle.act(
    [{ ref: "Reset Account", action: "press", confirmToken: tok }],
    { allow: () => "require-confirmation" }
  );
  expect(rReplay[0].ok).toBe(false);
  expect(rReplay[0].error).toBe("confirmation-denied");
  expect(rReplay[0].detail).toBe("Confirmation token has already been used");
  expect(resetCalls).toBe(1);

  // Deterministic expiry & old ct1 rejection
  const detKey = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);
  const detReq = {
    ref: "c4",
    component: "button",
    action: "press",
    args: [],
    confirm: "Reset?",
  };
  const detTok = mintConfirmTokenAt(detReq, 1_000_000, 5_000, detKey);
  expect(verifyConfirmTokenAt(detTok, detReq, 1_004_000, detKey).ok).toBe(true);
  const expCheck = verifyConfirmTokenAt(detTok, detReq, 1_006_000, detKey);
  expect(expCheck.ok).toBe(false);
  if (!expCheck.ok) expect(expCheck.reason).toBe("expired");
  const ct1Check = verifyConfirmTokenAt(
    "ct1.1005.0123456789abcdef0123456789abcdef",
    detReq,
    1_000_000,
    detKey
  );
  expect(ct1Check.ok).toBe(false);
  if (!ct1Check.ok) expect(ct1Check.reason).toBe("malformed");

  // 4b. Host Out-of-Band Approval (no confirmToken leaked; caller cannot self-approve; immutable nested args; single-use)
  const hostHooks: string[] = [];
  const mutablePayload = { target: "staging", nested: { force: false } };
  const oob1 = await agent.act(
    [{ ref: "Reset Account", action: "press", args: [mutablePayload] }],
    {
      allow: () => "require-host-approval",
      onHostApprovalRequest: (id, req) => {
        hostHooks.push(`${id}:${req.action}`);
        // Mutating the hook's request arg MUST NOT corrupt the stored immutable snapshot.
        (req.args[0] as { target: string }).target = "hook-tampered";
      },
    }
  );
  expect(oob1[0].ok).toBe(false);
  expect(oob1[0].error).toBe("pending-approval");
  expect(oob1[0].confirmToken).toBe(undefined);
  const aprId = oob1[0].approvalId!;
  expect(aprId.startsWith("apr_")).toBe(true);
  expect(hostHooks.length).toBe(1);
  const pendingList = agent.pendingApprovals();
  expect(pendingList.length).toBe(1);
  // Mutating pendingApprovals() return value MUST NOT corrupt stored snapshot.
  (pendingList[0].request.args[0] as { target: string }).target = "list-tampered";

  // Self-approval retry stays pending-approval
  const oobSelf = await agent.act(
    [{ ref: "Reset Account", action: "press", args: [{ target: "staging", nested: { force: false } }], approvalId: aprId }],
    { allow: () => "require-host-approval" }
  );
  expect(oobSelf[0].ok).toBe(false);
  expect(oobSelf[0].error).toBe("pending-approval");
  expect(resetCalls).toBe(1);

  // Host approves in-process; mutating caller's nested object after challenge MUST fail mismatch check!
  expect(agent.approveRequest(aprId)).toBe(true);
  mutablePayload.nested.force = true;
  const oobMutated = await agent.act(
    [{ ref: "Reset Account", action: "press", args: [mutablePayload], approvalId: aprId }],
    { allow: () => "require-host-approval" }
  );
  expect(oobMutated[0].ok).toBe(false);
  expect(oobMutated[0].error).toBe("confirmation-denied");
  expect(resetCalls).toBe(1);

  // Original exact immutable args execute once, then replay is denied.
  const oobOk = await agent.act(
    [{ ref: "Reset Account", action: "press", args: [{ target: "staging", nested: { force: false } }], approvalId: aprId }],
    { allow: () => "require-host-approval" }
  );
  expect(oobOk[0].ok).toBe(true);
  expect(resetCalls).toBe(2);

  const oobReplay = await agent.act(
    [{ ref: "Reset Account", action: "press", args: [{ target: "staging", nested: { force: false } }], approvalId: aprId }],
    { allow: () => "require-host-approval" }
  );
  expect(oobReplay[0].ok).toBe(false);
  expect(oobReplay[0].error).toBe("confirmation-denied");
  expect(resetCalls).toBe(2);

  // 4c. First-class pending & error state keys + expect normalization
  let extPending = true;
  let extError: string | undefined = "Required field";
  const unregPending = registerExternal({
    id: "ext-pending-1",
    explicitId: true,
    component: "input",
    label: () => "API Endpoint",
    state: () => ({ value: "https://example.com" }),
    pending: () => extPending,
    error: () => extError,
    actions: {
      setValue: () => {
        extPending = false;
        extError = undefined;
      },
    },
  });
  const pendingSnap = agent.snapshot().find((c) => c.label === "API Endpoint")!;
  expect(pendingSnap.pending).toBe(true);
  expect(pendingSnap.error).toBe("Required field");
  const expPending1 = await agent.act([
    { ref: "API Endpoint", action: "expect", args: [{ pending: true, error: "Required field" }] },
  ]);
  expect(expPending1[0].ok).toBe(true);
  extPending = false;
  extError = undefined;
  const pendingSnap2 = agent.snapshot().find((c) => c.label === "API Endpoint")!;
  expect("pending" in pendingSnap2).toBe(false);
  expect("error" in pendingSnap2).toBe(false);
  const expPending2 = await agent.act([
    { ref: "API Endpoint", action: "expect", args: [{ pending: false, error: null }] },
  ]);
  expect(expPending2[0].ok).toBe(true);
  unregPending();

  // 4d. actBatch returns redacted changes (including cascading sibling changes, excluding hidden)
  let cascVal = false;
  let secVal = "init-secret";
  const unregCasc = registerExternal({
    id: "casc-sib",
    explicitId: true,
    component: "switch",
    label: () => "Cascade Target",
    state: () => ({ checked: cascVal }),
    actions: {},
  });
  const unregSec = registerExternal({
    id: "casc-sec",
    explicitId: true,
    component: "input",
    label: () => "Cascade Secret",
    secret: true,
    state: () => ({ value: secVal }),
    actions: {},
  });
  const unregHid = registerExternal({
    id: "casc-hid",
    explicitId: true,
    component: "switch",
    label: () => "Cascade Hidden",
    hidden: true,
    state: () => ({ checked: false }),
    actions: {},
  });
  const unregDriver = registerExternal({
    id: "casc-driver",
    explicitId: true,
    component: "button",
    label: () => "Cascade Trigger",
    state: () => ({}),
    actions: {
      press: () => {
        cascVal = true;
        secVal = "rotated-secret";
        emitExternalChange("casc-sib", "checked", true, false, "cascade");
        emitExternalChange("casc-sec", "value", "rotated-secret", "init-secret", "cascade");
        emitExternalChange("casc-hid", "checked", true, false, "cascade");
      },
    },
  });
  const batchCh = await agent.actBatch([{ ref: "Cascade Trigger", action: "press" }]);
  expect(batchCh.ok).toBe(true);
  expect(batchCh.changes?.some((c) => c.id === "casc-sib" && c.value === true)).toBe(true);
  const secChange = batchCh.changes?.find((c) => c.id === "casc-sec");
  expect(secChange?.value).toBe(REDACTED);
  expect(secChange?.previous).toBe(REDACTED);
  expect(batchCh.changes?.some((c) => c.id === "casc-hid")).toBe(false);
  unregDriver();
  unregHid();
  unregSec();
  unregCasc();

  // 4e. query({ closed: true }) invokes read-only onClosedProbe without mutating live revealers
  let probeOpen = false;
  let dangerProbed = false;
  const unregSafeRev = registerExternal({
    id: "safe-disc",
    explicitId: true,
    component: "disclosure",
    label: () => "Advanced Panel",
    reveals: true,
    state: () => ({ open: probeOpen }),
    actions: {
      setOpen: (v: boolean) => {
        probeOpen = v;
      },
    },
  });
  const unregDangerRev = registerExternal({
    id: "danger-disc",
    explicitId: true,
    component: "disclosure",
    label: () => "Danger Zone",
    reveals: true,
    confirm: "Unlock danger zone?",
    state: () => ({ open: dangerProbed }),
    actions: {
      setOpen: (v: boolean) => {
        dangerProbed = v;
      },
    },
  });
  let closedHookCount = 0;
  let unregDeclared: (() => void) | undefined;
  agent.onClosedProbe(() => {
    closedHookCount++;
    if (!unregDeclared) {
      unregDeclared = agent.declareOffPage({
        id: "inner-opt",
        component: "switch",
        label: "Verbose Telemetry",
        revealBy: "safe-disc",
        revealValue: true,
      });
    }
  });
  expect(agent.query({ text: "Verbose Telemetry" }).components.length).toBe(0);
  const closedRes = agent.query({ text: "Verbose Telemetry", closed: true });
  expect(closedRes.components.length).toBe(1);
  expect(closedRes.components[0].offPage).toBe(true);
  expect(probeOpen).toBe(false);
  expect(dangerProbed).toBe(false);
  expect(closedHookCount).toBe(1);
  agent.onClosedProbe(undefined);
  unregDeclared?.();
  unregDangerRev();
  unregSafeRev();

  // 4f. actBatch.changes captures non-emitting TSX state/pending changes via redacted post-step diff
  let silentPending = true;
  const unregSilent = registerExternal({
    id: "silent-status",
    explicitId: true,
    component: "status",
    label: () => "Silent Status",
    state: () => ({ value: silentPending ? "busy" : "done" }),
    pending: () => silentPending,
    actions: {},
  });
  const unregSilentBtn = registerExternal({
    id: "silent-finish",
    explicitId: true,
    component: "button",
    label: () => "Finish Silent",
    state: () => ({}),
    actions: {
      press: () => {
        silentPending = false;
      },
    },
  });
  const silentBatch = await agent.actBatch([{ ref: "Finish Silent", action: "press" }]);
  expect(silentBatch.ok).toBe(true);
  expect(
    silentBatch.changes?.some((c) => c.id === "silent-status" && c.key === "value" && c.value === "done")
  ).toBe(true);
  const pendingCase = actV03Fixture.cases.find(
    (c) => c.id === "status-pending-clears-true-to-false"
  ) as {
    expectedChangeKey: string;
    expectedChangeValue: unknown;
    expectedChangePrevious: unknown;
  };
  expect(
    silentBatch.changes?.some(
      (c) =>
        c.id === "silent-status" &&
        c.key === pendingCase.expectedChangeKey &&
        c.previous === pendingCase.expectedChangePrevious &&
        c.value === pendingCase.expectedChangeValue
    )
  ).toBe(true);

  // Unrelated pointer/background updates during a denied async `allow` MUST NOT leak into batch changes.
  const deniedBatch = await agent.actBatch(
    [{ ref: "Finish Silent", action: "press" }],
    {
      allow: async () => {
        silentPending = true;
        emitExternalChange("silent-status", "value", "pointer-edit", "done", "pointer");
        return false;
      },
    }
  );
  expect(deniedBatch.ok).toBe(false);
  expect(deniedBatch.changes).toBe(undefined);

  unregSilentBtn();
  unregSilent();

  // 5. 100-cap snapshotPage + appeared refs
  const filler: ReturnType<typeof btnPrim.create>[] = [];
  for (let i = 0; i < 105; i++) {
    filler.push(btnPrim.create({ id: `fill-${i}` }));
  }
  const page = agent.snapshotPage();
  expect(page.components.length).toBe(100);
  expect((page.more ?? 0) >= 5).toBe(true);
  const full = agent.snapshotPage({ limit: 0 });
  expect(full.more).toBe(undefined);
  expect(full.components.length >= 105).toBe(true);

  for (const f of filler) f.destroy();
  syncInst.destroy();
  b1.destroy();
  b2.destroy();
  resetBtn.destroy();
});

test("P1 behaviors & primitives: IME isComposing, RTL roving focus, Popup exiting, dropIndex, SearchField options, asleep, and dynamic Feature", () => {
  // 1. IME composition guard
  expect(
    isComposingKeyEvent(Object.assign(createKeyEvent("a"), { isComposing: true }))
  ).toBe(true);
  expect(isComposingKeyEvent(createKeyEvent("Process"))).toBe(true);
  expect(isComposingKeyEvent(createKeyEvent("a"))).toBe(false);

  // 2. RTL roving focus swaps ArrowLeft / ArrowRight in horizontal orientation
  const rtlTabs = tabs.create({
    id: "rtl-tabs",
    defaultValue: "a",
    dir: "rtl",
  });
  const refA = createMockViewRef("a");
  const refB = createMockViewRef("b");
  const uA = rtlTabs.bindRef(rtlTabs.part("tab", { value: "a", order: 1 }), refA);
  const uB = rtlTabs.bindRef(rtlTabs.part("tab", { value: "b", order: 2 }), refB);
  const partA = rtlTabs.part("tab", { value: "a", order: 1 });
  const bindingsA = rtlTabs.slots.tab.bindings!(rtlTabs.store.get(), partA);
  // In RTL, ArrowLeft moves to next ("b"), while IME composing ArrowLeft is ignored!
  bindingsA.onKeyDown?.(
    Object.assign(createKeyEvent("ArrowLeft"), { isComposing: true })
  );
  expect(rtlTabs.store.get().focused).toBe("a");
  bindingsA.onKeyDown?.(createKeyEvent("ArrowLeft"));
  expect(rtlTabs.store.get().focused).toBe("b");
  uA();
  uB();
  rtlTabs.destroy();

  // 3. Popup animatedExit + finishExit + presence
  const popPrim = definePrimitive({
    name: "pop-test",
    state: () => ({ open: false }),
    api: (ctx) => ({
      popup: createPopup(ctx),
    }),
    slots: () => ({}),
  });
  const popInst = popPrim.create({ id: "pop-1", animatedExit: true } as any);
  expect(popInst.api.popup.presence()).toBe("closed");
  expect(popInst.api.popup.isMounted()).toBe(false);
  popInst.api.popup.open();
  expect(popInst.api.popup.presence()).toBe("open");
  popInst.api.popup.close();
  expect(popInst.api.popup.presence()).toBe("exiting");
  expect(popInst.api.popup.isMounted()).toBe(true);
  popInst.api.popup.finishExit();
  expect(popInst.api.popup.presence()).toBe("closed");
  expect(popInst.api.popup.isMounted()).toBe(false);
  popInst.destroy();

  // 4. Variable-height dropIndex + SearchField options forwarding + SortableList order: "*"
  expect(dropIndex(85, [20, 80, 160], 0)).toBe(1);
  expect(dropIndex(165, [20, 80, 160], 0)).toBe(2);
  expect(dropIndex(15, [20, 80, 160], 2)).toBe(0);

  let submittedText = "";
  const sf = searchField.create({
    id: "sf-opts",
    placeholder: "Filter tasks...",
    disabled: true,
    readonly: true,
    onSubmit: (txt) => {
      submittedText = txt;
    },
  });
  const sfPart = sf.part("input");
  const sfBindings = sf.slots.input.bindings!(sf.store.get(), sfPart);
  expect(sfBindings.placeholder).toBe("Filter tasks...");
  expect(sfBindings.disabled).toBe(true);
  expect(sfBindings.readonly).toBe(true);
  sf.syncOptions({
    disabled: false,
    readonly: false,
    placeholder: "Search",
    onSubmit: (txt) => {
      submittedText = txt;
    },
  });
  const sfBindingsLive = sf.slots.input.bindings!(sf.store.get(), sfPart);
  sfBindingsLive.onSubmit?.({ text: "done" });
  expect(submittedText).toBe("done");
  sf.destroy();

  const sl = sortableList.create({ id: "sl-1", defaultOrder: ["x", "y"] });
  expect((sl.slots.item.selects as Record<string, unknown>)?.order).toBe("*");
  sl.destroy();

  // 5. `asleep` lazy primitive defers Feature setup until wake()
  let featureSetups = 0;
  const lazyFeat = defineFeature({
    name: "lazy-feat",
    setup: (ctx) => {
      featureSetups++;
      ctx.extendSlot("root", {
        selects: { count: "*" },
        present: (s: { count: number }) => s.count > 0,
      });
    },
  });
  const lazyPrim = definePrimitive({
    name: "lazy-box",
    asleep: true,
    state: () => ({ count: 0 }),
    api: () => ({}),
    slots: (slot) => ({ root: slot({}) }),
    features: [lazyFeat],
  });
  const lazyInst = lazyPrim.create({ id: "lazy-1" });
  expect(lazyInst.isAsleep()).toBe(true);
  expect(featureSetups).toBe(0);
  lazyInst.wake();
  expect(lazyInst.isAsleep()).toBe(false);
  expect(featureSetups).toBe(1);
  expect((lazyInst.slots.root.selects as Record<string, unknown>)?.count).toBe("*");
  expect(lazyInst.slots.root.present?.({ count: 0 }, {} as any)).toBe(false);
  expect(lazyInst.slots.root.present?.({ count: 2 }, {} as any)).toBe(true);
  lazyInst.destroy();
});

test("v0.4.0 TSX declareOffPage cold-start reveal and click/press synonyms", async () => {
  expect(resolveActionSynonym("click", [], ["press"], {})).toEqual({
    action: "press",
    args: [],
  });
  expect(resolveActionSynonym("press", [], ["click"], {})).toEqual({
    action: "click",
    args: [],
  });

  const agent = createAgent();
  let panelOpen = false;
  let coldValue = "";
  let stopChild = () => {};

  const childPrim = definePrimitive({
    name: "input",
    state: () => ({ value: coldValue }),
    api: (ctx) => ({
      setValue: (v: string) => {
        coldValue = v;
        ctx.store.set({ value: v });
        return true;
      },
    }),
    slots: () => ({}),
    agent: { actions: ["setValue"], label: () => "Cold Input" },
  });

  const panelPrim = definePrimitive({
    name: "dialog",
    state: () => ({ open: panelOpen }),
    api: (ctx) => ({
      setOpen: (v: boolean) => {
        panelOpen = v;
        ctx.store.set({ open: v });
        if (v) {
          const inst = childPrim.create({ id: "cold-child" });
          captureScopeFor(inst, {
            section: "ColdPanel",
            reveal: { revealer: "Cold Panel", value: true },
          });
          stopChild = () => inst.destroy();
        }
        return true;
      },
    }),
    slots: () => ({}),
    agent: { actions: ["setOpen"], label: () => "Cold Panel" },
  });

  const panel = panelPrim.create({ id: "cold-panel" });
  const undeclare = declareOffPage({
    id: "cold-child",
    component: "input",
    label: "Cold Input",
    section: "ColdPanel",
    revealBy: "Cold Panel",
    revealValue: true,
    actions: ["setValue"],
  });

  const beforeSnap = agent.snapshot({ includeOffPage: true });
  expect(
    beforeSnap.some(
      (c) => c.label === "Cold Input" && c.offPage === true && c.section === "ColdPanel"
    )
  ).toBe(true);

  const actRes = await agent.act([
    { ref: "ColdPanel > Cold Input", action: "setValue", args: ["hello"] },
  ]);
  expect(actRes[0].ok).toBe(true);
  expect(panelOpen).toBe(true);
  expect(coldValue).toBe("hello");

  const afterSnap = agent.snapshot();
  const coldMatches = afterSnap.filter((c) => c.label === "Cold Input");
  expect(coldMatches.length).toBe(1);
  expect(coldMatches[0].offPage).toBe(undefined);

  undeclare();
  stopChild();
  panel.destroy();
});

test("menu primitive coordinates popup, roving focus, typeahead, selectItem, and agent", async () => {
  const agent = createAgent();
  const stack = createLayerStack();
  const selected: string[] = [];

  const inst = menu.create({
    id: "ctx-menu",
    accessibilityLabel: "Row Menu",
    stack,
    onSelect: (val) => selected.push(val),
  });
  captureScopeFor(inst, { section: "Actions" });

  const itemCopy = inst.part("item", { value: "copy", label: "Copy Link" });
  const itemDisabled = inst.part("item", {
    value: "locked",
    label: "Locked",
    disabled: true,
  });
  const itemDelete = inst.part("item", { value: "delete", label: "Delete Row" });

  const triggerRef = createMockViewRef("menu-trigger");
  const copyRef = createMockViewRef("copy");
  const lockedRef = createMockViewRef("locked");
  const deleteRef = createMockViewRef("delete");

  const triggerPart = inst.part("trigger", {});
  const unbindTrigger = inst.bindRef(triggerPart, triggerRef);
  const unbindCopy = inst.bindRef(itemCopy, copyRef);
  const unbindLocked = inst.bindRef(itemDisabled, lockedRef);
  const unbindDelete = inst.bindRef(itemDelete, deleteRef);

  expect(inst.api.isOpen()).toBe(false);
  const triggerBinding = inst.slots.trigger.bindings!(inst.store.get(), triggerPart);
  expect(triggerBinding.role).toBe("button");
  expect(triggerBinding.focusable).toBe(true);
  expect(triggerBinding.accessibilityState?.hasPopup).toBe(true);
  const contentPart = inst.part("content", {});
  const contentBinding = inst.slots.content.bindings!(inst.store.get(), contentPart);
  expect(contentBinding.anchor).toBe(triggerRef);
  expect(contentBinding.placement).toBe("bottom");
  expect(contentBinding.align).toBe("start");

  inst.api.open();
  expect(inst.api.isOpen()).toBe(true);
  expect(inst.api.isTop()).toBe(true);

  // ArrowDown on Copy moves past disabled Locked -> Delete
  copyRef.focus();
  inst.slots.item
    .bindings!(inst.store.get(), itemCopy)
    .onKeyDown?.(createKeyEvent("ArrowDown"));
  expect(inst.store.get().focused).toBe("delete");

  // Typeahead "c" moves back to Copy Link
  inst.slots.item
    .bindings!(inst.store.get(), itemDelete)
    .onKeyDown?.(createKeyEvent("c"));
  expect(inst.store.get().focused).toBe("copy");

  // Agent selectItem executes selection and closes popup
  const [disabledRes] = await agent.act([
    { ref: "Actions > Row Menu", action: "selectItem", args: ["locked"] },
  ]);
  expect(disabledRes.ok).toBe(false);

  const [selectRes] = await agent.act([
    { ref: "Actions > Row Menu", action: "selectItem", args: ["delete"] },
  ]);
  expect(selectRes.ok).toBe(true);
  expect(selected).toEqual(["delete"]);
  expect(inst.api.isOpen()).toBe(false);
  expect(triggerRef.focusCount).toBeGreaterThanOrEqual(1);

  unbindDelete();
  unbindLocked();
  unbindCopy();
  unbindTrigger();
  inst.destroy();
});

test("dialog primitive handles layer stack Esc, focus recovery, and cold-start offPage reveal", async () => {
  const agent = createAgent();
  const stack = createLayerStack();
  let dialogOpen = false;
  let stopInner = () => {};

  const innerInputPrim = definePrimitive({
    name: "input",
    state: () => ({ value: "initial" }),
    api: (ctx) => ({
      setValue: (v: string) => {
        ctx.store.set({ value: v });
        return true;
      },
    }),
    slots: () => ({}),
    agent: { actions: ["setValue"], label: () => "Dialog Endpoint" },
  });

  const dlg = dialog.create({
    id: "prefs-dialog",
    accessibilityLabel: "Preferences",
    stack,
    offPage: [
      {
        id: "prefs-endpoint",
        component: "input",
        label: "Dialog Endpoint",
        section: "Preferences",
        actions: ["setValue"],
      },
    ],
    onOpenChange: (next) => {
      dialogOpen = next;
      if (next) {
        const inner = innerInputPrim.create({ id: "prefs-endpoint" });
        captureScopeFor(inner, {
          section: "Preferences",
          reveal: { revealer: "prefs-dialog", value: true },
        });
        stopInner = () => inner.destroy();
      } else {
        stopInner();
        stopInner = () => {};
      }
    },
  });
  captureScopeFor(dlg, { section: "Preferences" });

  const triggerRef = createMockViewRef("dlg-trigger");
  const contentRef = createMockViewRef("dlg-content");

  const dlgTriggerPart = dlg.part("trigger", {});
  const dlgContentPart = dlg.part("content", {});
  const dlgClosePart = dlg.part("close", {});
  const unbindTrigger = dlg.bindRef(dlgTriggerPart, triggerRef);
  const unbindContent = dlg.bindRef(dlgContentPart, contentRef);

  const dlgTriggerBinding = dlg.slots.trigger.bindings!(dlg.store.get(), dlgTriggerPart);
  expect(dlgTriggerBinding.role).toBe("button");
  expect(dlgTriggerBinding.focusable).toBe(true);
  const dlgCloseBinding = dlg.slots.close.bindings!(dlg.store.get(), dlgClosePart);
  expect(dlgCloseBinding.role).toBe("button");
  expect(dlgCloseBinding.focusable).toBe(true);
  const dlgContentBinding = dlg.slots.content.bindings!(dlg.store.get(), dlgContentPart);
  expect(dlgContentBinding.role).toBe("dialog");
  expect(dlgContentBinding.focusable).toBe(true);
  expect(dlgContentBinding.captureKeys).toContain("escape");

  // Cold-start offPage stub visible before opening
  const coldSnap = agent.snapshot({ includeOffPage: true });
  expect(
    coldSnap.some(
      (c) => c.label === "Dialog Endpoint" && c.offPage === true
    )
  ).toBe(true);

  // Acting on offPage stub opens dialog & executes inner input
  const [actRes] = await agent.act([
    { ref: "Preferences > Dialog Endpoint", action: "setValue", args: ["https://api.v05"] },
  ]);
  expect(actRes.ok).toBe(true);
  expect(dialogOpen).toBe(true);
  expect(dlg.api.isOpen()).toBe(true);
  expect(stack.isTop("prefs-dialog")).toBe(true);

  // Escape via LayerStack closes dialog and restores focus to trigger
  const triggerBefore = triggerRef.focusCount;
  stack.dismissTop("escape-key");
  expect(dlg.api.isOpen()).toBe(false);
  expect(triggerRef.focusCount).toBeGreaterThan(triggerBefore);

  unbindContent();
  unbindTrigger();
  stopInner();
  dlg.destroy();
});

test("combobox updates highlighted on filter and resets query on close", () => {
  const combo = combobox.create({
    id: "combo-filter-reset",
    defaultValue: "eu",
  });
  const unbindEu = combo.bindRef(
    combo.part("item", { value: "eu", label: "Europe" }),
    createMockViewRef("eu")
  );
  const unbindUs = combo.bindRef(
    combo.part("item", { value: "us", label: "North America" }),
    createMockViewRef("us")
  );
  const unbindAp = combo.bindRef(
    combo.part("item", { value: "ap", label: "Asia Pacific" }),
    createMockViewRef("ap")
  );

  combo.api.setOpen(true);
  expect(combo.store.get().highlighted).toBe("eu");

  combo.api.setQuery("asi");
  expect(combo.store.get().highlighted).toBe("ap");

  combo.api.setValue("ap");
  combo.api.setOpen(false);
  expect(combo.api.getQuery()).toBe("");
  expect(combo.store.get().highlighted).toBe("ap");

  unbindEu();
  unbindUs();
  unbindAp();
  combo.destroy();

  // Reentrant `syncOptions()` from `store.subscribe(...)` must deliver pending/error
  // status changes strictly in FIFO chronological order (matching live snapshot state).
  const agent = createAgent();
  const sf = searchField.create({
    id: "sf-reenter-sync",
    value: "a",
    pending: false,
    accessibilityLabel: "Reentrant Sync Field",
  });
  const pendingEvents: Array<{ prev: unknown; next: unknown }> = [];
  const unsubObs = agent.subscribe(
    (ev) => {
      if (ev.id === "sf-reenter-sync" && ev.key === "pending") {
        pendingEvents.push({ prev: ev.previous, next: ev.value });
      }
    },
    { component: "search-field" }
  );
  let reentered = false;
  const unsubStore = sf.store.subscribe(() => {
    if (!reentered && sf.store.get().value === "b") {
      reentered = true;
      sf.syncOptions({
        value: "b",
        pending: false,
        accessibilityLabel: "Reentrant Sync Field",
      });
    }
  });
  sf.syncOptions({
    value: "b",
    pending: true,
    accessibilityLabel: "Reentrant Sync Field",
  });
  expect(pendingEvents).toEqual([
    { prev: false, next: true },
    { prev: true, next: false },
  ]);
  const snap = agent.snapshot().find((c) => c.id === "sf-reenter-sync");
  expect(snap?.pending).toBe(undefined);
  unsubStore();
  unsubObs();
  sf.destroy();
});
