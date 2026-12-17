import type {
  Bounds,
  KeyEvent,
  LayoutAnimationAnimation,
  PanEvent,
  Point,
  RevealOptions,
  ViewRef,
} from "nsh";
import { subscribePart } from "../kernel/selects";
import type { PrimitiveInstance } from "../kernel/types";

export interface MockViewRef extends ViewRef {
  readonly label?: string;
  focused: boolean;
  focusCount: number;
  blurCount: number;
  revealCount: number;
  lastRevealOptions?: RevealOptions;
}

/**
 * Creates a lightweight headless `ViewRef` mock for testing focus, blur, and reveal
 * without mounting a native window.
 */
export function createMockViewRef(label?: string): MockViewRef {
  const ref: MockViewRef = {
    label,
    focused: false,
    focusCount: 0,
    blurCount: 0,
    revealCount: 0,
    lastRevealOptions: undefined,
    focus() {
      ref.focused = true;
      ref.focusCount++;
    },
    blur() {
      ref.focused = false;
      ref.blurCount++;
    },
    clearSelection() {},
    selectAll() {},
    async measure(): Promise<{ bounds: Bounds; pagePosition: Point } | null> {
      return {
        bounds: { origin: { x: 0, y: 0 }, size: { width: 100, height: 44 } },
        pagePosition: { x: 0, y: 0 },
      };
    },
    reveal(options?: RevealOptions) {
      ref.revealCount++;
      ref.lastRevealOptions = options;
    },
    animateLayout(_transition?: LayoutAnimationAnimation) {},
  };
  return ref;
}

/**
 * Builds an NSH `KeyEvent` payload for headless keyboard tests.
 */
export function createKeyEvent(
  key: string,
  modifiers: Partial<KeyEvent["modifiers"]> = {}
): KeyEvent {
  // Include `isComposing: false` via a non-fresh binding so this stays type-compatible
  // with both NSH 0.9 (without `isComposing`) and NSH 0.10+ (where it is required).
  const event = {
    key,
    code: key.length === 1 ? `Key${key.toUpperCase()}` : key,
    modifiers: {
      shift: false,
      control: false,
      alt: false,
      platform: false,
      altGraph: false,
      ...modifiers,
    },
    repeat: false,
    isComposing: false,
    defaultPrevented: false,
    timestamp: 0,
    cancelled: false,
  };
  return event;
}

/**
 * Builds an NSH `PanEvent` payload for headless drag/pan gesture tests.
 */
export function createPanEvent(
  translation: Point,
  extra: Partial<Omit<PanEvent, "translation">> = {}
): PanEvent {
  return {
    cancelled: extra.cancelled ?? false,
    origin: extra.origin ?? { x: 0, y: 0 },
    translation,
    velocity: extra.velocity ?? { x: 0, y: 0 },
    ...(extra.value ? { value: extra.value } : {}),
  };
}

export interface RovingContractSpec {
  /** Slot name participating in roving focus (e.g. `"tab"`, `"item"`). */
  slot: string;
  /** Ordered items to mount; include at least one disabled item between enabled ones to verify skip. */
  items: readonly { value: string; label?: string; disabled?: boolean; order?: number }[];
  /** Optional arrow key to advance focus (auto-detected from `captureKeys` if omitted). */
  nextKey?: string;
}

export interface DismissContractSpec {
  /** Opens the popup/overlay layer before testing dismissal. */
  open: () => void;
  /** Reads whether the popup/overlay layer is currently open. */
  isOpen: () => boolean;
  /** Slot emitting `onCancel` (default: `"content"`). */
  slot?: string;
  /** Slot emitting `onKeyDown` for Escape (default: `"trigger"`). */
  keySlot?: string;
  /** Dismissal mechanism to verify: `"cancel"`, `"escape"`, or `"both"` (default: `"cancel"`). */
  mode?: "cancel" | "escape" | "both";
}

export interface SelectsContractSpec {
  /** Slot declaring `selects` (e.g. `"tab"`, `"item"`). */
  slot: string;
  /** Items to subscribe (must include `from`, `to`, and `unaffectedValue`). */
  items: readonly { value: string; label?: string }[];
  /** Store state key to transition (e.g. `"highlighted"`, `"value"`, `"focused"`). */
  stateKey: string;
  /** Starting state value before transition. */
  from: string;
  /** Target state value after transition. */
  to: string;
  /** Item key that should receive 0 notifications on `from -> to`. */
  unaffectedValue: string;
}

export interface CheckPatternOptions {
  roving?: RovingContractSpec;
  dismiss?: DismissContractSpec;
  selects?: SelectsContractSpec;
}

export interface PatternCheckResult {
  ok: boolean;
  passed: string[];
  failures: string[];
}

/**
 * Verifies single tab-stop roving focus and disabled-item skipping on a primitive instance.
 */
export function checkRovingFocus(
  instance: PrimitiveInstance,
  spec: RovingContractSpec
): PatternCheckResult {
  const passed: string[] = [];
  const failures: string[] = [];
  const slotDef = instance.slots[spec.slot];
  if (!slotDef) {
    return {
      ok: false,
      passed,
      failures: [`roving: slot "${spec.slot}" does not exist on "${instance.name}"`],
    };
  }

  const mounted: {
    item: RovingContractSpec["items"][number];
    part: ReturnType<PrimitiveInstance["part"]>;
    ref: MockViewRef;
    unbind: () => void;
  }[] = [];

  try {
    for (let i = 0; i < spec.items.length; i++) {
      const item = spec.items[i];
      const part = instance.part(spec.slot, {
        value: item.value,
        label: item.label ?? item.value,
        disabled: item.disabled,
        order: item.order ?? i,
      } as any);
      const ref = createMockViewRef(item.value);
      const unbind = instance.bindRef(part, ref);
      mounted.push({ item, part, ref, unbind });
    }

    const readFocusableKeys = () => {
      const state = instance.store.get();
      const focusable: string[] = [];
      const disabledFocusable: string[] = [];
      for (const m of mounted) {
        const b = slotDef.bindings ? slotDef.bindings(state, m.part) : {};
        if (b.focusable === true) {
          focusable.push(m.item.value);
          if (m.item.disabled) {
            disabledFocusable.push(m.item.value);
          }
        }
      }
      return { focusable, disabledFocusable };
    };

    const initial = readFocusableKeys();
    if (initial.disabledFocusable.length > 0) {
      failures.push(
        `roving: disabled item(s) marked focusable: ${initial.disabledFocusable.join(", ")}`
      );
    }
    if (initial.focusable.length !== 1) {
      failures.push(
        `roving: expected exactly 1 focusable tab-stop, got ${initial.focusable.length} (${initial.focusable.join(", ")})`
      );
    } else {
      passed.push("roving:single-tab-stop");
    }

    const enabled = mounted
      .map((m, idx) => ({ m, idx, order: m.item.order ?? idx }))
      .filter(({ m }) => !m.item.disabled)
      .sort((a, b) => (a.order !== b.order ? a.order - b.order : a.idx - b.idx))
      .map(({ m }) => m);
    if (enabled.length >= 2 && initial.focusable.length === 1) {
      const activeKey = initial.focusable[0];
      const activeEntry = mounted.find((m) => m.item.value === activeKey)!;
      const activeIdx = enabled.findIndex((m) => m.item.value === activeKey);
      const expectedNext = enabled[(activeIdx + 1) % enabled.length];

      const binding = slotDef.bindings
        ? slotDef.bindings(instance.store.get(), activeEntry.part)
        : {};
      const capture = binding.captureKeys;
      const autoKey =
        Array.isArray(capture) && capture.includes("down") && !capture.includes("right")
          ? "ArrowDown"
          : "ArrowRight";
      const nextKey = spec.nextKey ?? autoKey;

      binding.onKeyDown?.(createKeyEvent(nextKey));

      const after = readFocusableKeys();
      if (after.disabledFocusable.length > 0) {
        failures.push(
          `roving: disabled item became focusable after ${nextKey}: ${after.disabledFocusable.join(", ")}`
        );
      }
      if (after.focusable.length !== 1) {
        failures.push(
          `roving: expected 1 focusable tab-stop after ${nextKey}, got ${after.focusable.length}`
        );
      } else if (after.focusable[0] !== expectedNext.item.value) {
        failures.push(
          `roving: expected ${nextKey} to move focus to "${expectedNext.item.value}", got "${after.focusable[0]}"`
        );
      } else {
        passed.push("roving:disabled-item-skip");
      }
    }
  } finally {
    for (const m of mounted) {
      m.unbind();
    }
  }

  return { ok: failures.length === 0, passed, failures };
}

/**
 * Verifies Escape / `onCancel` dismissal on a popup primitive instance.
 */
export function checkEscapeDismissal(
  instance: PrimitiveInstance,
  spec: DismissContractSpec
): PatternCheckResult {
  const passed: string[] = [];
  const failures: string[] = [];
  const mode = spec.mode ?? "cancel";
  const contentSlotName = spec.slot ?? "content";
  const keySlotName = spec.keySlot ?? "trigger";

  if (mode === "cancel" || mode === "both") {
    const contentSlot = instance.slots[contentSlotName];
    if (!contentSlot) {
      failures.push(`dismiss: slot "${contentSlotName}" not found`);
    } else {
      spec.open();
      if (!spec.isOpen()) {
        failures.push("dismiss: open() did not open popup before onCancel check");
      } else {
        const part = instance.part(contentSlotName, {});
        const binding = contentSlot.bindings
          ? contentSlot.bindings(instance.store.get(), part)
          : {};
        if (!binding.onCancel) {
          failures.push(`dismiss: slot "${contentSlotName}" has no onCancel binding`);
        } else {
          binding.onCancel();
          if (spec.isOpen()) {
            failures.push("dismiss: onCancel() did not dismiss popup");
          } else {
            passed.push("dismiss:onCancel");
          }
        }
      }
    }
  }

  if (mode === "escape" || mode === "both") {
    const keySlot = instance.slots[keySlotName];
    if (!keySlot) {
      failures.push(`dismiss: slot "${keySlotName}" not found`);
    } else {
      spec.open();
      if (!spec.isOpen()) {
        failures.push("dismiss: open() did not open popup before Escape check");
      } else {
        const part = instance.part(keySlotName, {});
        const binding = keySlot.bindings
          ? keySlot.bindings(instance.store.get(), part)
          : {};
        if (!binding.onKeyDown) {
          failures.push(`dismiss: slot "${keySlotName}" has no onKeyDown binding`);
        } else {
          binding.onKeyDown(createKeyEvent("Escape"));
          if (spec.isOpen()) {
            failures.push("dismiss: Escape key did not dismiss popup");
          } else {
            passed.push("dismiss:escape-key");
          }
        }
      }
    }
  }

  return { ok: failures.length === 0, passed, failures };
}

/**
 * Verifies O(1) `selects` notification isolation: transitioning `stateKey` from `from`
 * to `to` notifies affected parts while sending 0 notifications to `unaffectedValue`.
 */
export function checkSelectsIsolation(
  instance: PrimitiveInstance,
  spec: SelectsContractSpec
): PatternCheckResult {
  const passed: string[] = [];
  const failures: string[] = [];
  const slotDef = instance.slots[spec.slot];
  if (!slotDef) {
    return {
      ok: false,
      passed,
      failures: [`selects: slot "${spec.slot}" does not exist on "${instance.name}"`],
    };
  }
  if (!slotDef.selects) {
    return {
      ok: false,
      passed,
      failures: [`selects: slot "${spec.slot}" does not declare a selects spec`],
    };
  }

  const unsubs: (() => void)[] = [];
  const counts = new Map<string, number>();

  try {
    // Seed initial value before counting
    instance.store.set({ [spec.stateKey]: spec.from } as Record<string, unknown>);

    for (const item of spec.items) {
      const part = instance.part(spec.slot, {
        value: item.value,
        label: item.label ?? item.value,
      } as any);
      counts.set(item.value, 0);
      const unsub = subscribePart(instance.store, part, slotDef.selects, () => {
        counts.set(item.value, (counts.get(item.value) ?? 0) + 1);
      });
      unsubs.push(unsub);
    }

    instance.store.set({ [spec.stateKey]: spec.to } as Record<string, unknown>);

    const fromHits = counts.get(spec.from) ?? 0;
    const toHits = counts.get(spec.to) ?? 0;
    const unaffectedHits = counts.get(spec.unaffectedValue) ?? 0;

    if (fromHits < 1) {
      failures.push(
        `selects: previous value part "${spec.from}" received ${fromHits} notifications (expected >= 1)`
      );
    }
    if (toHits < 1) {
      failures.push(
        `selects: next value part "${spec.to}" received ${toHits} notifications (expected >= 1)`
      );
    }
    if (unaffectedHits !== 0) {
      failures.push(
        `selects: unaffected part "${spec.unaffectedValue}" received ${unaffectedHits} notifications (expected 0)`
      );
    }
    if (failures.length === 0) {
      passed.push("selects:o1-isolation");
    }
  } finally {
    for (const unsub of unsubs) {
      unsub();
    }
  }

  return { ok: failures.length === 0, passed, failures };
}

/**
 * Verifies headless UI primitive contracts (single tab-stop roving focus,
 * disabled-item skip, Escape dismissal, and `selects` O(1) notification isolation).
 */
export function checkPattern(
  instance: PrimitiveInstance,
  options: CheckPatternOptions
): PatternCheckResult {
  const passed: string[] = [];
  const failures: string[] = [];

  if (options.roving) {
    const res = checkRovingFocus(instance, options.roving);
    passed.push(...res.passed);
    failures.push(...res.failures);
  }

  if (options.dismiss) {
    const res = checkEscapeDismissal(instance, options.dismiss);
    passed.push(...res.passed);
    failures.push(...res.failures);
  }

  if (options.selects) {
    const res = checkSelectsIsolation(instance, options.selects);
    passed.push(...res.passed);
    failures.push(...res.failures);
  }

  return {
    ok: failures.length === 0,
    passed,
    failures,
  };
}

/**
 * Convenience assertion wrapper around `checkPattern` that throws a descriptive
 * error if any configured contract fails.
 */
export function assertPattern(
  instance: PrimitiveInstance,
  options: CheckPatternOptions
): PatternCheckResult {
  const result = checkPattern(instance, options);
  if (!result.ok) {
    throw new Error(
      `nsh-ui-sdk/testing checkPattern failed for "${instance.name}":\n- ${result.failures.join("\n- ")}`
    );
  }
  return result;
}
