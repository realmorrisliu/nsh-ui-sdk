import { expect, test } from "nsh/test";
import { createParts } from "nsh-ui-sdk";
import { captureScopeFor, createAgent } from "nsh-ui-sdk/agent";
import { createLayerStack } from "nsh-ui-sdk/behaviors";
import { observe, type ObservedChange } from "nsh-ui-sdk/observe";
import {
  accordion,
  commandPalette,
  createDisclosureController,
  createSelectController,
  createStatusController,
  createSwitchController,
  dataGrid,
  disclosure,
  numberField,
  popover,
  select,
  slider,
  status,
  switch as switchAlias,
  switchControl,
  table,
  tooltip,
  tree,
} from "nsh-ui-sdk/primitives";
import {
  assertPattern,
  createKeyEvent,
  createMockViewRef,
} from "nsh-ui-sdk/testing";

test("switchControl (and switch alias) supports controlled/uncontrolled state, ARIA bindings, keyboard, guardrails, controller, and Agent Bridge", async () => {
  expect(switchAlias).toBe(switchControl);
  expect(switchControl.name).toBe("switch");

  const ctrl = createSwitchController();
  const reasons: string[] = [];
  let cancelNext = false;

  const inst = switchControl.create({
    id: "sw-contract-1",
    defaultChecked: false,
    accessibilityLabel: "Auto Deploy",
    accessibilityHint: "Deploy automatically on push",
    controller: ctrl,
    onCheckedChange: (_next, details) => {
      reasons.push(details.reason);
      if (cancelNext) details.cancel();
    },
  });

  expect(ctrl.isChecked()).toBe(false);

  const rootPart = inst.part("root", {});
  const thumbPart = inst.part("thumb", {});
  const rootRef = createMockViewRef("sw-root");
  const unbindRoot = inst.bindRef(rootPart, rootRef);

  const b0 = inst.slots.root.bindings!(inst.store.get(), rootPart);
  expect(b0.role).toBe("switch");
  expect(b0.focusable).toBe(true);
  expect(b0.accessibilityLabel).toBe("Auto Deploy");
  expect(b0.accessibilityHint).toBe("Deploy automatically on push");
  expect(b0.accessibilityState).toEqual({ checked: false, disabled: false });
  expect(inst.slots.thumb.state!(inst.store.get(), thumbPart)).toEqual({
    checked: false,
    disabled: false,
  });

  // Press toggles checked
  inst.slots.root.press!(rootPart, {});
  expect(ctrl.isChecked()).toBe(true);
  expect(reasons).toEqual(["press"]);

  // Keyboard Space and Enter toggle
  const b1 = inst.slots.root.bindings!(inst.store.get(), rootPart);
  expect(b1.accessibilityState).toEqual({ checked: true, disabled: false });
  b1.onKeyDown?.(createKeyEvent(" "));
  expect(ctrl.isChecked()).toBe(false);
  b1.onKeyDown?.(createKeyEvent("Enter"));
  expect(ctrl.isChecked()).toBe(true);
  expect(reasons).toEqual(["press", "keyboard", "keyboard"]);

  // details.cancel() blocks transition
  cancelNext = true;
  expect(ctrl.setChecked(false)).toBe(false);
  expect(ctrl.isChecked()).toBe(true);
  cancelNext = false;

  // Focus forwards to root ref
  ctrl.focus();
  expect(rootRef.focusCount).toBe(1);

  // Disabled & readonly guardrails
  inst.syncOptions({
    defaultChecked: false,
    accessibilityLabel: "Auto Deploy",
    disabled: true,
    controller: ctrl,
  });
  expect(ctrl.toggle()).toBe(false);
  expect(ctrl.isChecked()).toBe(true);
  const bDisabled = inst.slots.root.bindings!(inst.store.get(), rootPart);
  expect(bDisabled.focusable).toBe(false);
  expect(bDisabled.disabled).toBe(true);
  expect(bDisabled.accessibilityState).toEqual({ checked: true, disabled: true });

  inst.syncOptions({
    defaultChecked: false,
    accessibilityLabel: "Auto Deploy",
    disabled: false,
    readonly: true,
    controller: ctrl,
  });
  expect(ctrl.setChecked(false)).toBe(false);
  expect(ctrl.isChecked()).toBe(true);

  // Re-enable for Agent Bridge + observe() verification
  inst.syncOptions({
    defaultChecked: false,
    accessibilityLabel: "Auto Deploy",
    disabled: false,
    readonly: false,
    controller: ctrl,
  });

  const agent = createAgent();
  const observed: ObservedChange[] = [];
  const unsubObserve = observe((c) => observed.push(c), { component: "switch" });

  const snap = agent.snapshot();
  const entry = snap.find((c) => c.label === "Auto Deploy");
  expect(entry?.component).toBe("switch");
  expect(entry?.checked).toBe(true);
  expect(entry?.actions).toEqual(["setChecked", "toggle"]);

  const [r1] = await agent.act([
    { ref: "Auto Deploy", action: "setChecked", args: [false] },
  ]);
  expect(r1.ok).toBe(true);
  expect(ctrl.isChecked()).toBe(false);

  const [r2] = await agent.act([{ ref: "Auto Deploy", action: "toggle" }]);
  expect(r2.ok).toBe(true);
  expect(ctrl.isChecked()).toBe(true);
  expect(observed.length).toBe(2);
  expect(observed[0].source).toBe("agent");

  unsubObserve();
  unbindRoot();
  inst.destroy();
  expect(ctrl.isChecked()).toBe(undefined);
});

test("select supports inline radiogroup + popup listbox, roving focus, typeahead, selects O(1), dismissal, and Agent Bridge", async () => {
  const ctrl = createSelectController();
  const stack = createLayerStack();
  let cancelSelect = false;
  const inst = select.create({
    id: "sel-contract-1",
    defaultValue: "us-east",
    placeholder: "Choose region",
    accessibilityLabel: "Deploy Region",
    stack,
    controller: ctrl,
    onValueChange: (_next, details) => {
      if (cancelSelect) details.cancel();
    },
  });

  // Contract check: roving focus, disabled skip, Escape/onCancel dismissal, O(1) selects
  const check = assertPattern(inst, {
    roving: {
      slot: "option",
      items: [
        { value: "us-east", label: "US East" },
        { value: "ap-south", label: "AP South", disabled: true },
        { value: "eu-west", label: "EU West" },
      ],
    },
    dismiss: {
      open: () => inst.api.setOpen(true),
      isOpen: () => inst.api.isOpen(),
      slot: "content",
      keySlot: "trigger",
      mode: "both",
    },
    selects: {
      slot: "option",
      items: [
        { value: "us-east", label: "US East" },
        { value: "ap-south", label: "AP South" },
        { value: "eu-west", label: "EU West" },
      ],
      stateKey: "value",
      from: "us-east",
      to: "eu-west",
      unaffectedValue: "ap-south",
    },
  });
  expect(check.ok).toBe(true);

  // Mount trigger + group + options to verify roles, typeahead, closeOnSelect, and Agent Bridge
  const triggerPart = inst.part("trigger", {});
  const triggerRef = createMockViewRef("sel-trigger");
  const unbindTrigger = inst.bindRef(triggerPart, triggerRef);

  const groupPart = inst.part("group", {});
  expect(inst.slots.group.bindings!(inst.store.get(), groupPart).role).toBe(
    "radiogroup"
  );

  const optUs = inst.part("option", { value: "us-east", label: "US East", order: 0 });
  const optAp = inst.part("option", {
    value: "ap-south",
    label: "AP South",
    disabled: true,
    order: 1,
  });
  const optEu = inst.part("option", { value: "eu-west", label: "EU West", order: 2 });
  const refUs = createMockViewRef("us-east");
  const refAp = createMockViewRef("ap-south");
  const refEu = createMockViewRef("eu-west");
  const unbindUs = inst.bindRef(optUs, refUs);
  const unbindAp = inst.bindRef(optAp, refAp);
  const unbindEu = inst.bindRef(optEu, refEu);

  // Open popup via trigger press
  inst.slots.trigger.press!(triggerPart, {});
  expect(ctrl.isOpen()).toBe(true);
  expect(inst.slots.content.present!(inst.store.get(), inst.part("content", {}))).toBe(
    true
  );
  expect(
    inst.slots.content.bindings!(inst.store.get(), inst.part("content", {})).role
  ).toBe("listbox");

  // Typeahead jumps focus to EU West
  const optUsBindings = inst.slots.option.bindings!(inst.store.get(), optUs);
  optUsBindings.onKeyDown?.(createKeyEvent("e"));
  expect(inst.store.get().focused).toBe("eu-west");
  expect(refEu.focusCount).toBe(1);

  // Pressing disabled option does not change value
  expect(ctrl.setValue("ap-south")).toBe(false);

  // Canceled selection keeps popup open and preserves current value
  cancelSelect = true;
  inst.slots.option.press!(optUs, {});
  expect(ctrl.getValue()).toBe("eu-west");
  expect(ctrl.isOpen()).toBe(true);
  cancelSelect = false;

  // Pressing enabled option selects it and closes popup (closeOnSelect defaults to true)
  inst.slots.option.press!(optEu, {});
  expect(ctrl.getValue()).toBe("eu-west");
  expect(ctrl.isOpen()).toBe(false);
  expect(
    inst.slots.value.state!(inst.store.get(), inst.part("value", {}))
  ).toEqual({
    value: "eu-west",
    label: "EU West",
    placeholder: "Choose region",
  });

  // Agent Bridge closed-option validation & synonyms
  const agent = createAgent();
  const snap = agent.snapshot();
  const entry = snap.find((c) => c.label === "Deploy Region");
  expect(entry?.component).toBe("select");
  expect(entry?.value).toBe("eu-west");
  expect(entry?.reveals).toBe(true);
  expect(entry?.items?.length).toBe(3);

  const [rValid] = await agent.act([
    { ref: "Deploy Region", action: "select", args: ["us-east"] },
  ]);
  expect(rValid.ok).toBe(true);
  expect(ctrl.getValue()).toBe("us-east");

  const [rInvalid] = await agent.act([
    { ref: "Deploy Region", action: "setValue", args: ["mars-1"] },
  ]);
  expect(rInvalid.ok).toBe(false);
  expect(rInvalid.error).toBe("invalid-option:mars-1");

  const [rOpen] = await agent.act([{ ref: "Deploy Region", action: "open" }]);
  expect(rOpen.ok).toBe(true);
  expect(ctrl.isOpen()).toBe(true);

  const [rClose] = await agent.act([{ ref: "Deploy Region", action: "close" }]);
  expect(rClose.ok).toBe(true);
  expect(ctrl.isOpen()).toBe(false);

  unbindUs();
  unbindAp();
  unbindEu();
  unbindTrigger();
  inst.destroy();
  expect(ctrl.getValue()).toBe(undefined);
});

test("disclosure manages expanded ARIA controls, keyboard/press toggle, offPage auto-reveal, and Agent Bridge", async () => {
  const ctrl = createDisclosureController();
  const inst = disclosure.create({
    id: "disc-contract-1",
    defaultOpen: false,
    accessibilityLabel: "Advanced Networking",
    accessibilityHint: "Show custom proxy settings",
    controller: ctrl,
    offPage: [
      {
        id: "disc-child-proxy",
        component: "switch",
        label: "Custom Proxy",
        actions: ["setChecked", "toggle"],
      },
    ],
  });

  const triggerPart = inst.part("trigger", {});
  const contentPart = inst.part("content", {});
  const triggerRef = createMockViewRef("disc-trigger");
  const contentRef = createMockViewRef("disc-content");
  const unbindTrigger = inst.bindRef(triggerPart, triggerRef);

  expect(ctrl.isOpen()).toBe(false);
  expect(inst.slots.content.present!(inst.store.get(), contentPart)).toBe(false);

  const tb0 = inst.slots.trigger.bindings!(inst.store.get(), triggerPart);
  expect(tb0.role).toBe("button");
  expect(tb0.focusable).toBe(true);
  expect(tb0.accessibilityState).toEqual({ expanded: false, disabled: false });
  expect(tb0.accessibilityControls).toBe(null);

  // Press opens disclosure
  inst.slots.trigger.press!(triggerPart, {});
  expect(ctrl.isOpen()).toBe(true);
  expect(inst.slots.content.present!(inst.store.get(), contentPart)).toBe(true);

  const unbindContent = inst.bindRef(contentPart, contentRef);
  const tb1 = inst.slots.trigger.bindings!(inst.store.get(), triggerPart);
  expect(tb1.accessibilityState).toEqual({ expanded: true, disabled: false });
  expect(tb1.accessibilityControls).toBe(contentRef);

  const cb1 = inst.slots.content.bindings!(inst.store.get(), contentPart);
  expect(cb1.role).toBe("region");
  expect(cb1.accessibilityLabel).toBe("Advanced Networking");

  // Keyboard Enter closes disclosure
  tb1.onKeyDown?.(createKeyEvent("Enter"));
  expect(ctrl.isOpen()).toBe(false);
  unbindContent();

  // Agent Bridge sees disclosure + offPage child and auto-reveals on act()
  const agent = createAgent();
  const snapBefore = agent.snapshot();
  const discEntry = snapBefore.find((c) => c.label === "Advanced Networking");
  expect(discEntry?.component).toBe("disclosure");
  expect(discEntry?.open).toBe(false);
  expect(discEntry?.reveals).toBe(true);
  expect(discEntry?.actions).toEqual(["setOpen"]);

  const offChild = snapBefore.find((c) => c.label === "Custom Proxy");
  expect(offChild?.offPage).toBe(true);

  // Mount real child switch when disclosure opens
  let childSwitch: ReturnType<typeof switchControl.create> | undefined;
  const unsubOpen = inst.store.subscribe((changed) => {
    if (!changed.includes("open")) return;
    if (inst.store.get().open && !childSwitch) {
      childSwitch = switchControl.create({
        id: "disc-child-proxy",
        defaultChecked: false,
        accessibilityLabel: "Custom Proxy",
      });
      captureScopeFor(childSwitch, {
        reveal: { revealer: "disc-contract-1", value: true },
      });
    }
  });

  const [rReveal] = await agent.act([
    { ref: offChild!.ref, action: "setChecked", args: [true] },
  ]);
  expect(rReveal.ok).toBe(true);
  expect(ctrl.isOpen()).toBe(true);
  expect(childSwitch?.api.isChecked()).toBe(true);

  unsubOpen();
  childSwitch?.destroy();
  unbindTrigger();
  inst.destroy();
  expect(ctrl.isOpen()).toBe(undefined);
});

test("status exposes read-only summary role, live region, busy state, controller, and Agent Bridge text", async () => {
  const ctrl = createStatusController();
  const inst = status.create({
    id: "status-contract-1",
    value: "syncing",
    text: ["Syncing 3 targets", "Region: eu-west"],
    busy: true,
    liveRegion: "assertive",
    accessibilityLabel: "Deployment Status",
    accessibilityDescription: "Live deployment progress",
    controller: ctrl,
  });

  expect(ctrl.getValue()).toBe("syncing");
  expect(ctrl.getText()).toEqual(["Syncing 3 targets", "Region: eu-west"]);
  expect(ctrl.isBusy()).toBe(true);

  const rootPart = inst.part("root", {});
  const msgPart = inst.part("message", {});
  const rb = inst.slots.root.bindings!(inst.store.get(), rootPart);
  expect(rb.role).toBe("summary");
  expect(rb.accessibilityLiveRegion).toBe("assertive");
  expect(rb.accessibilityLabel).toBe("Deployment Status");
  expect(rb.accessibilityDescription).toBe("Live deployment progress");
  expect(rb.accessibilityState).toEqual({ busy: true, disabled: false });
  expect(inst.slots.message.state!(inst.store.get(), msgPart)).toEqual({
    value: "syncing",
    text: ["Syncing 3 targets", "Region: eu-west"],
    busy: true,
  });

  // Reactive syncOptions updates value, text (string normalization), and busy
  inst.syncOptions({
    value: "ready",
    text: "All targets healthy",
    busy: false,
    accessibilityLabel: "Deployment Status",
    controller: ctrl,
  });
  expect(ctrl.getValue()).toBe("ready");
  expect(ctrl.getText()).toEqual(["All targets healthy"]);
  expect(ctrl.isBusy()).toBe(false);

  const agent = createAgent();
  const snap = agent.snapshot();
  const entry = snap.find((c) => c.label === "Deployment Status");
  expect(entry?.component).toBe("status");
  expect(entry?.value).toBe("ready");
  expect(entry?.text).toEqual(["All targets healthy"]);
  expect(entry?.actions).toEqual([]);

  // Read-only status rejects write actions cleanly
  const [res] = await agent.act([
    { ref: "Deployment Status", action: "setValue", args: ["hacked"] },
  ]);
  expect(res.ok).toBe(false);
  expect(res.error).toBe("unsupported-action");

  inst.destroy();
  expect(ctrl.getValue()).toBe(undefined);
});

test("createParts projects all 4 new primitives cleanly without DOM globals", () => {
  const Switch = createParts(switchControl);
  const Select = createParts(select, { content: "overlay" });
  const Disclosure = createParts(disclosure);
  const Status = createParts(status);

  expect(typeof Switch.Root).toBe("function");
  expect(typeof Switch.Thumb).toBe("function");
  expect(typeof Select.Root).toBe("function");
  expect(typeof Select.Trigger).toBe("function");
  expect(typeof Select.Value).toBe("function");
  expect(typeof Select.Group).toBe("function");
  expect(typeof Select.Content).toBe("function");
  expect(typeof Select.Option).toBe("function");
  expect(typeof Disclosure.Root).toBe("function");
  expect(typeof Disclosure.Trigger).toBe("function");
  expect(typeof Disclosure.Content).toBe("function");
  expect(typeof Status.Root).toBe("function");
  expect(typeof Status.Message).toBe("function");
});

test("desktop primitives: slider, numberField, accordion, tree, and composed commandPalette", async () => {
  const agent = createAgent();

  // 1. Slider & NumberField clamping/snapping + Agent Bridge
  const sl = slider.create({
    id: "dp-slider",
    min: 0,
    max: 100,
    step: 10,
    defaultValue: 90,
    accessibilityLabel: "Volume",
  });
  const nf = numberField.create({
    id: "dp-num",
    min: 1,
    max: 10,
    step: 1,
    defaultValue: 2,
    accessibilityLabel: "Replicas",
  });

  const acc = accordion.create({
    id: "dp-acc",
    type: "multiple",
    accessibilityLabel: "Details",
  });

  const tr = tree.create({
    id: "dp-tree",
    accessibilityLabel: "Project Tree",
  });
  const unbindSrc = tr.bindRef(
    tr.part("item", { value: "src", label: "src", hasChildren: true }),
    createMockViewRef("src")
  );
  const unbindMain = tr.bindRef(
    tr.part("item", { value: "main", label: "main.ts", parent: "src" }),
    createMockViewRef("main")
  );

  const invoked: string[] = [];
  const cp = commandPalette.create({
    id: "dp-cp",
    accessibilityLabel: "Quick Open",
    onSelect: (k) => invoked.push(k),
  });
  const unbindSet = cp.bindRef(
    cp.part("item", { value: "settings", label: "Open Settings" }),
    createMockViewRef("settings")
  );
  const unbindGp = cp.bindRef(
    cp.part("item", { value: "git-push", label: "Git Push" }),
    createMockViewRef("git-push")
  );

  try {
    const r = await agent.actBatch([
      { ref: "Volume", action: "increment" },
      { ref: "Volume", action: "increment" },
      { ref: "Replicas", action: "decrement" },
      { ref: "Details", action: "expand", args: ["sec-a"] },
      { ref: "Details", action: "expand", args: ["sec-b"] },
      { ref: "Quick Open", action: "open" },
      { ref: "Quick Open", action: "setQuery", args: ["gp"] },
      { ref: "Quick Open", action: "select", args: ["git-push"] },
    ]);
    if (!r.ok) {
      throw new Error("actBatch failed: " + JSON.stringify(r.results));
    }
    expect(r.ok).toBe(true);
    expect(sl.api.getValue()).toBe(100);
    expect(nf.api.getValue()).toBe(1);
    expect(acc.api.getExpanded()).toEqual(["sec-a", "sec-b"]);
    expect(invoked).toEqual(["git-push"]);
    expect(cp.api.isOpen()).toBe(false);

    // Tree keyboard: ArrowRight expands collapsed parent; ArrowLeft on leaf jumps to parent
    const srcPart = tr.part("item", { value: "src", label: "src", hasChildren: true });
    const mainPart = tr.part("item", { value: "main", label: "main.ts", parent: "src" });
    expect(tr.slots.item.state!(tr.store.get(), mainPart).visible).toBe(false);
    tr.slots.item.bindings!(tr.store.get(), srcPart).onKeyDown?.(
      createKeyEvent("ArrowRight")
    );
    expect(tr.api.getExpanded()).toEqual(["src"]);
    expect(tr.slots.item.state!(tr.store.get(), mainPart).visible).toBe(true);
    tr.slots.item.bindings!(tr.store.get(), mainPart).onKeyDown?.(
      createKeyEvent("ArrowLeft")
    );
    expect(tr.api.getFocused()).toBe("src");

    // Verify native nsh 0.9.0 AccessibilityRole alignment across TSX primitives
    expect(sl.slots.thumb.bindings!(sl.store.get(), sl.part("thumb", {})).role).toBe("adjustable");
    expect(nf.slots.input.bindings!(nf.store.get(), nf.part("input", {})).role).toBe("spinbutton");
    expect(acc.slots.root.bindings!(acc.store.get(), acc.part("root", {})).role).toBe("group");
    expect(tr.slots.root.bindings!(tr.store.get(), tr.part("root", {})).role).toBe("tree");
    expect(tr.slots.item.bindings!(tr.store.get(), srcPart).role).toBe("treeitem");
  } finally {
    unbindGp();
    unbindSet();
    cp.destroy();
    unbindMain();
    unbindSrc();
    tr.destroy();
    acc.destroy();
    nf.destroy();
    sl.destroy();
  }
});

test("overlay & data primitives: popover, tooltip, and table/dataGrid support hover/focus, sorting, multi-select, and native roles", async () => {
  expect(dataGrid).toBe(table);
  const agent = createAgent();

  const pop = popover.create({
    id: "ov-pop",
    accessibilityLabel: "Inspector Popover",
  });
  const tip = tooltip.create({
    id: "ov-tip",
    accessibilityLabel: "Shortcut Hint",
    text: "Press Cmd+K",
  });
  const tbl = table.create({
    id: "dg-jobs",
    role: "grid",
    selectionMode: "multiple",
    accessibilityLabel: "Build Jobs",
  });
  const unbindR1 = tbl.bindRef(
    tbl.part("row", { value: "r1", label: "Build", order: 0 }),
    createMockViewRef("r1")
  );
  const unbindR2 = tbl.bindRef(
    tbl.part("row", { value: "r2", label: "Locked", disabled: true, order: 1 }),
    createMockViewRef("r2")
  );
  const unbindR3 = tbl.bindRef(
    tbl.part("row", { value: "r3", label: "Deploy", order: 2 }),
    createMockViewRef("r3")
  );

  try {
    // Tooltip opens on hover/focus and dismisses on Escape
    const tipTrigger = tip.part("trigger", {});
    tip.slots.trigger.bindings!(tip.store.get(), tipTrigger).onMouseEnter?.(
      {} as never
    );
    expect(tip.api.isOpen()).toBe(true);
    tip.slots.trigger.bindings!(tip.store.get(), tipTrigger).onKeyDown?.(
      createKeyEvent("Escape")
    );
    expect(tip.api.isOpen()).toBe(false);

    // Column sort cycles asc -> desc -> null
    const colName = tbl.part("columnHeader", { value: "name", label: "Name" });
    tbl.slots.columnHeader.press!(colName, undefined);
    expect(tbl.api.getSortBy()).toBe("name");
    expect(tbl.api.getSortDirection()).toBe("asc");
    tbl.slots.columnHeader.press!(colName, undefined);
    expect(tbl.api.getSortDirection()).toBe("desc");
    tbl.slots.columnHeader.press!(colName, undefined);
    expect(tbl.api.getSortBy()).toBe(null);
    expect(tbl.api.getSortDirection()).toBe(null);

    // Agent Bridge actions work across Popover, Tooltip, and Table
    const batch = await agent.actBatch([
      { ref: "Inspector Popover", action: "open" },
      { ref: "Shortcut Hint", action: "open" },
      { ref: "Build Jobs", action: "sort", args: ["name", "asc"] },
      { ref: "Build Jobs", action: "toggleRow", args: ["r1"] },
      { ref: "Build Jobs", action: "toggleRow", args: ["r3"] },
    ]);
    expect(batch.ok).toBe(true);
    expect(pop.api.isOpen()).toBe(true);
    expect(tip.api.isOpen()).toBe(true);
    expect(tbl.api.getSelectedRows()).toEqual(["r1", "r3"]);

    // Verify native nsh 0.9.0 roles on Table/DataGrid & Popover
    expect(tbl.slots.root.bindings!(tbl.store.get(), tbl.part("root", {})).role).toBe("grid");
    expect(tbl.slots.headerGroup.bindings!(tbl.store.get(), tbl.part("headerGroup", {})).role).toBe("rowgroup");
    expect(tbl.slots.columnHeader.bindings!(tbl.store.get(), colName).role).toBe("columnheader");
    expect(tbl.slots.row.bindings!(tbl.store.get(), tbl.part("row", { value: "r1" })).role).toBe("row");
    expect(tbl.slots.cell.bindings!(tbl.store.get(), tbl.part("cell", {})).role).toBe("cell");
    expect(pop.slots.content.bindings!(pop.store.get(), pop.part("content", {})).role).toBe("dialog");
  } finally {
    unbindR3();
    unbindR2();
    unbindR1();
    tbl.destroy();
    tip.destroy();
    pop.destroy();
  }
});
