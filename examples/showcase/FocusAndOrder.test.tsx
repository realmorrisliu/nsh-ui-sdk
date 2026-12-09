import { expect, test } from "nsh/test";
import { createOrder, createStore, definePrimitive } from "nsh-ui-sdk";
import {
  createFocusRecovery,
  createRovingFocus,
} from "nsh-ui-sdk/behaviors";
import { tabs } from "nsh-ui-sdk/primitives";
import {
  assertPattern,
  createKeyEvent,
  createMockViewRef,
} from "nsh-ui-sdk/testing";

function makePart(slot: string, key: string, store = createStore({})) {
  return {
    slot,
    key,
    mapKey: `${slot}:${key}`,
    id: "test-inst",
    api: {},
    store,
    props: { id: key },
    ref: undefined,
  };
}

test("createFocusRecovery falls through ordered fallback chain when primary trigger unmounts", async () => {
  let primaryMounted = true;
  let secondaryMounted = true;
  const primaryRef = createMockViewRef("trigger");
  const secondaryRef = createMockViewRef("container");
  const lastResortRef = createMockViewRef("root");
  const recovered: string[] = [];

  const recovery = createFocusRecovery({
    fallback: () => (primaryMounted ? primaryRef : undefined),
    fallbacks: [
      () => (secondaryMounted ? secondaryRef : undefined),
      () => lastResortRef,
    ],
    onRecover: (target) => {
      recovered.push((target as typeof primaryRef).label ?? "unknown");
    },
  });

  const part = makePart("content", "dlg");
  const unbind1 = recovery.bind(createMockViewRef("c1"), part);
  recovery.bindings(part).onFocus();
  primaryMounted = false;
  unbind1();
  await Promise.resolve();
  expect(primaryRef.focusCount).toBe(0);
  expect(secondaryRef.focusCount).toBe(1);
  expect(lastResortRef.focusCount).toBe(0);
  expect(recovered).toEqual(["container"]);

  // If both primary and secondary unmounted, falls through to lastResortRef
  const unbind2 = recovery.bind(createMockViewRef("c2"), part);
  recovery.bindings(part).onFocus();
  secondaryMounted = false;
  unbind2();
  await Promise.resolve();
  expect(lastResortRef.focusCount).toBe(1);
  expect(recovered).toEqual(["container", "root"]);

  // Empty fallback chain returns false cleanly without throwing
  const emptyRecovery = createFocusRecovery({
    fallback: () => undefined,
    fallbacks: [() => undefined],
  });
  expect(emptyRecovery.resolveTarget()).toBe(undefined);
  expect(emptyRecovery.recover()).toBe(false);
});

test("createFocusRecovery enforces keyboard vs pointer modality policy (restoreOn: 'keyboard')", async () => {
  const triggerRef = createMockViewRef("trigger");
  const recovery = createFocusRecovery({
    fallback: () => triggerRef,
    restoreOn: "keyboard",
  });

  const part = makePart("content", "popover");

  // Pointer dismissal suppresses focus restoration
  const unbindPointer = recovery.bind(createMockViewRef("p1"), part);
  recovery.bindings(part).onFocus();
  recovery.noteModality("pointer");
  unbindPointer();
  await Promise.resolve();
  expect(triggerRef.focusCount).toBe(0);

  // Keyboard dismissal restores focus
  const unbindKey = recovery.bind(createMockViewRef("p2"), part);
  recovery.bindings(part).onFocus();
  recovery.noteModality("keyboard");
  unbindKey();
  await Promise.resolve();
  expect(triggerRef.focusCount).toBe(1);

  // Explicit modality override on manual recover()
  expect(recovery.recover({ modality: "pointer" })).toBe(false);
  expect(triggerRef.focusCount).toBe(1);
  expect(recovery.recover({ modality: "keyboard" })).toBe(true);
  expect(triggerRef.focusCount).toBe(2);
});

test("createFocusRecovery handles nested overlay dismissal, manual dedupe, stale remount, and cancelPending", async () => {
  const outerTriggerRef = createMockViewRef("outer-trigger");
  const outerContentRef = createMockViewRef("outer-content");
  const innerContentRef = createMockViewRef("inner-content");

  let outerOpen = true;
  let innerOpen = true;

  const outerRecovery = createFocusRecovery({
    fallback: () => outerTriggerRef,
    when: () => !outerOpen,
  });
  const innerRecovery = createFocusRecovery({
    fallback: () => (outerOpen ? outerContentRef : undefined),
    fallbacks: [() => outerTriggerRef],
    when: () => !innerOpen,
  });

  const outerPart = makePart("content", "outer");
  const innerPart = makePart("content", "inner");

  const unbindOuter = outerRecovery.bind(outerContentRef, outerPart);
  const unbindInner = innerRecovery.bind(innerContentRef, innerPart);

  // Focus moves into inner overlay
  innerRecovery.bindings(innerPart).onFocus();

  // Dismiss inner overlay -> focus recovers to outerContentRef (not outerTriggerRef)
  innerOpen = false;
  unbindInner();
  await Promise.resolve();
  expect(outerContentRef.focusCount).toBe(1);
  expect(outerTriggerRef.focusCount).toBe(0);

  // Outer overlay holds focus, then dismisses -> focus recovers to outerTriggerRef
  outerRecovery.bindings(outerPart).onFocus();
  outerOpen = false;
  unbindOuter();
  await Promise.resolve();
  expect(outerTriggerRef.focusCount).toBe(1);

  // Manual recover() followed by same-tick unmount must NOT double-focus
  const inputRef = createMockViewRef("input");
  const dedupeRecovery = createFocusRecovery({ fallback: () => inputRef });
  const clearPart = makePart("clear", "default");
  const unbindClear = dedupeRecovery.bind(createMockViewRef("clear-btn"), clearPart);
  dedupeRecovery.bindings(clearPart).onFocus();
  expect(dedupeRecovery.recover()).toBe(true);
  unbindClear();
  await Promise.resolve();
  expect(inputRef.focusCount).toBe(1);

  // Stale cleanup from an earlier bind(ref1, part) after remounting the same mapKey
  // must NOT trigger spurious recovery or clobber the active mount.
  const staleFallback = createMockViewRef("stale-fb");
  const staleRecovery = createFocusRecovery({ fallback: () => staleFallback });
  const remountPart = makePart("item", "same-key");
  const unbindOld = staleRecovery.bind(createMockViewRef("old"), remountPart);
  const unbindNew = staleRecovery.bind(createMockViewRef("new"), remountPart);
  staleRecovery.bindings(remountPart).onFocus();
  unbindOld(); // stale cleanup!
  await Promise.resolve();
  expect(staleFallback.focusCount).toBe(0);
  expect(staleRecovery.hasFocus()).toBe(true);

  // cancelPending() suppresses a queued microtask recovery
  unbindNew();
  staleRecovery.cancelPending();
  await Promise.resolve();
  expect(staleFallback.focusCount).toBe(0);
});

test("createOrder maintains strict weak ordering across mixed explicit order, conditional inserts, and setOrder", () => {
  const ordered = createOrder<{ key: string; ref: ReturnType<typeof createMockViewRef>; order?: number }>();

  const uA = ordered.register({ key: "a", ref: createMockViewRef("a"), order: 10 });
  const uB = ordered.register({ key: "b", ref: createMockViewRef("b") }); // unordered
  const uC = ordered.register({ key: "c", ref: createMockViewRef("c"), order: 1 });
  const uD = ordered.register({ key: "d", ref: createMockViewRef("d") }); // unordered
  const uE = ordered.register({ key: "e", ref: createMockViewRef("e"), order: 1 }); // tie with c -> mount seq breaks tie

  // Ordered items sort ascending before unordered items (strict weak ordering)
  expect(ordered.items().map((i) => i.key)).toEqual(["c", "e", "a", "b", "d"]);

  // Conditional insert of an earlier sibling with order: 0 lands first
  const uFirst = ordered.register({ key: "first", ref: createMockViewRef("first"), order: 0 });
  expect(ordered.items().map((i) => i.key)).toEqual(["first", "c", "e", "a", "b", "d"]);

  // Dynamic setOrder moves "a" to the very front without re-registering
  ordered.setOrder("a", -5);
  expect(ordered.items().map((i) => i.key)).toEqual(["a", "first", "c", "e", "b", "d"]);

  uFirst();
  uE();
  uD();
  uC();
  uB();
  uA();
  expect(ordered.items().length).toBe(0);
});

test("createRovingFocus reflects in-place order prop reorders, conditional inserts, and live disabled toggles", () => {
  const inst = tabs.create({ id: "roving-order-tabs", defaultValue: "a" });
  const refA = createMockViewRef("a");
  const refB = createMockViewRef("b");
  const refC = createMockViewRef("c");

  const partA = inst.part("tab", { value: "a", label: "A", order: 0 });
  const partB = inst.part("tab", { value: "b", label: "B", order: 1 });
  const partC = inst.part("tab", { value: "c", label: "C", order: 2 });

  const uA = inst.bindRef(partA, refA);
  const uB = inst.bindRef(partB, refB);
  const uC = inst.bindRef(partC, refC);

  // Initial order: a (0) -> b (1) -> c (2)
  inst.slots.tab.bindings!(inst.store.get(), partA).onKeyDown?.(createKeyEvent("ArrowRight"));
  expect(inst.store.get().focused).toBe("b");

  // Reorder in place WITHOUT unbinding ViewRefs: c (0) -> a (1) -> b (2)
  inst.part("tab", { value: "c", label: "C", order: 0 });
  inst.part("tab", { value: "a", label: "A", order: 1 });
  inst.part("tab", { value: "b", label: "B", order: 2 });

  // Home now lands on "c" (order 0)
  inst.slots.tab.bindings!(inst.store.get(), partB).onKeyDown?.(createKeyEvent("Home"));
  expect(inst.store.get().focused).toBe("c");

  // ArrowRight from "c" moves to "a" (order 1)
  inst.slots.tab.bindings!(inst.store.get(), partC).onKeyDown?.(createKeyEvent("ArrowRight"));
  expect(inst.store.get().focused).toBe("a");

  // Dynamically disable "b" in place -> ArrowRight from "a" wraps past disabled "b" to "c"
  inst.part("tab", { value: "b", label: "B", order: 2, disabled: true });
  inst.slots.tab.bindings!(inst.store.get(), partA).onKeyDown?.(createKeyEvent("ArrowRight"));
  expect(inst.store.get().focused).toBe("c");

  // Conditionally insert a new sibling "zero" at order -1 -> Home lands on "zero"
  const refZero = createMockViewRef("zero");
  const partZero = inst.part("tab", { value: "zero", label: "Zero", order: -1 });
  const uZero = inst.bindRef(partZero, refZero);
  inst.slots.tab.bindings!(inst.store.get(), partC).onKeyDown?.(createKeyEvent("Home"));
  expect(inst.store.get().focused).toBe("zero");

  uZero();
  uC();
  uB();
  uA();
  inst.destroy();
});

test("createRovingFocus setOrder + assertPattern work with non-sequential explicit order props", () => {
  const customList = definePrimitive({
    name: "ordered-list",
    state: () => ({ focused: "a" as string | null }),
    api: (ctx) => {
      const roving = createRovingFocus(ctx, {
        key: "focused",
        orientation: () => "vertical",
      });
      return { roving };
    },
    slots: (slot) => ({
      item: slot<{ value: string; disabled?: boolean; order?: number }>({
        bindings: (state, part) => ({
          focusable: part.api.roving.focusable(state, part),
          captureKeys: part.api.roving.captureKeys(),
          onKeyDown: (e) => part.api.roving.onKeyDown(part, e),
        }),
        bind: (ref, part) => part.api.roving.bind(ref, part),
      }),
    }),
  });

  const inst = customList.create({ id: "ordered-list-1" });
  const res = assertPattern(inst, {
    roving: {
      slot: "item",
      items: [
        { value: "c", order: 20 },
        { value: "b", disabled: true, order: 10 },
        { value: "a", order: 0 },
      ],
    },
  });
  expect(res.ok).toBe(true);

  // Verify imperative roving.setOrder() reorders items
  const u1 = inst.bindRef(inst.part("item", { value: "x", order: 1 }), createMockViewRef("x"));
  const u2 = inst.bindRef(inst.part("item", { value: "y", order: 2 }), createMockViewRef("y"));
  expect(inst.api.roving.order().map((i) => i.key)).toEqual(["x", "y"]);
  inst.api.roving.setOrder("y", 0);
  expect(inst.api.roving.order().map((i) => i.key)).toEqual(["y", "x"]);
  u2();
  u1();
  inst.destroy();
});
