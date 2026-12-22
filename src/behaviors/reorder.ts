import type { Bounds, PanActivation, PanEvent } from "nsh";
import type { ChangeSource } from "../kernel/details";

/**
 * Pure helper returning a new array with the item at `from` moved to `to`.
 */
export function arrayMove<T>(list: readonly T[], from: number, to: number): T[] {
  if (
    from < 0 ||
    to < 0 ||
    from >= list.length ||
    to >= list.length ||
    from === to
  ) {
    return [...list];
  }
  const next = [...list];
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item);
  return next;
}

export type ReorderReason = "keyboard" | "drag" | "imperative" | "agent";
export type ReorderAxis = "vertical" | "horizontal";

export interface DragDeltaOptions {
  /** Axis along which items are laid out (default: `"vertical"`). */
  axis?: ReorderAxis;
  /** Size of one item slot along the axis in points (default: `44`). */
  itemExtent?: number;
  /** Minimum drag distance in points before crossing into an adjacent slot (default: `itemExtent * 0.5`). */
  threshold?: number;
}

/**
 * Converts a pan gesture translation `{ x, y }` into a signed index delta,
 * returning `0` when the gesture stayed within the activation threshold.
 */
export function computeDragDelta(
  translation: { x: number; y: number },
  options: DragDeltaOptions = {}
): number {
  const axis = options.axis ?? "vertical";
  const itemExtent = Math.max(1, options.itemExtent ?? 44);
  const threshold = options.threshold ?? itemExtent * 0.5;
  const offset = axis === "horizontal" ? translation.x : translation.y;
  const absOffset = Math.abs(offset);
  if (absOffset < threshold) {
    return 0;
  }
  const steps = Math.max(1, Math.round(absOffset / itemExtent));
  return offset > 0 ? steps : -steps;
}

/**
 * Computes the destination slot index for variable-size items along the drag axis
 * using the pointer offset against each item's current center midpoint.
 */
export function dropIndex(
  pointerOffset: number,
  itemMidpoints: readonly number[],
  fromIndex: number
): number {
  const n = itemMidpoints.length;
  if (n === 0 || !Number.isFinite(pointerOffset)) return Math.max(0, fromIndex);
  const from = Math.max(0, Math.min(n - 1, fromIndex));
  if (pointerOffset >= itemMidpoints[from]) {
    let target = from;
    for (let i = from + 1; i < n; i++) {
      if (pointerOffset >= itemMidpoints[i]) {
        target = i;
      } else {
        break;
      }
    }
    return target;
  }
  let target = from;
  for (let i = from - 1; i >= 0; i--) {
    if (pointerOffset <= itemMidpoints[i]) {
      target = i;
    } else {
      break;
    }
  }
  return target;
}

export const DEFAULT_RIPPLE_BASE_DISPLACEMENT = 10;
export const CARD_RIPPLE_BASE_DISPLACEMENT = 8;
export const DEFAULT_RIPPLE_DECAY = 0.7;
export const DEFAULT_RIPPLE_STAGGER_MS = 24;

export interface RippleConfig {
  baseDisplacement?: number;
  decay?: number;
  staggerMs?: number;
  maxDistance?: number;
}

export interface RippleOffset {
  displacement: number;
  delayMs: number;
  layer: number;
}

/**
 * Computes unsigned neighbor ripple displacement `base * decay^layer` (Kubai 005).
 */
export function rippleDisplacement(
  layer: number,
  baseDisplacement = DEFAULT_RIPPLE_BASE_DISPLACEMENT,
  decay = DEFAULT_RIPPLE_DECAY
): number {
  if (!Number.isFinite(baseDisplacement) || baseDisplacement <= 0 || layer < 0) {
    return 0;
  }
  const safeDecay = Number.isFinite(decay)
    ? Math.max(0, Math.min(1, decay))
    : DEFAULT_RIPPLE_DECAY;
  return baseDisplacement * Math.pow(safeDecay, Math.floor(layer));
}

/**
 * Computes neighbor ripple stagger delay `staggerMs * layer` (Kubai 005).
 */
export function rippleDelayMs(
  layer: number,
  staggerMs = DEFAULT_RIPPLE_STAGGER_MS
): number {
  if (layer <= 0 || staggerMs <= 0) return 0;
  return Math.floor(layer) * staggerMs;
}

/**
 * Computes signed neighbor ripple displacement & stagger delay for `itemIndex`
 * relative to an insertion gap at `insertionIndex` (Kubai 005).
 */
export function computeNeighborRipple(
  itemIndex: number,
  insertionIndex: number,
  config: RippleConfig = {}
): RippleOffset | null {
  const sign = itemIndex < insertionIndex ? -1 : 1;
  const layer =
    itemIndex < insertionIndex
      ? insertionIndex - 1 - itemIndex
      : itemIndex - insertionIndex;
  if (config.maxDistance !== undefined && layer > config.maxDistance) {
    return null;
  }
  const magnitude = rippleDisplacement(
    layer,
    config.baseDisplacement ?? DEFAULT_RIPPLE_BASE_DISPLACEMENT,
    config.decay ?? DEFAULT_RIPPLE_DECAY
  );
  return {
    displacement: sign * magnitude,
    delayMs: rippleDelayMs(layer, config.staggerMs ?? DEFAULT_RIPPLE_STAGGER_MS),
    layer,
  };
}

/**
 * Computes ripple offsets for every item in a list of `itemCount` items.
 */
export function computeListRipples(
  itemCount: number,
  insertionIndex: number,
  draggedIndex?: number,
  config: RippleConfig = {}
): RippleOffset[] {
  if (itemCount <= 0) return [];
  const gap = Math.max(0, Math.min(itemCount, insertionIndex));
  if (
    draggedIndex !== undefined &&
    (gap === draggedIndex || gap === draggedIndex + 1)
  ) {
    return Array.from({ length: itemCount }, () => ({
      displacement: 0,
      delayMs: 0,
      layer: 0,
    }));
  }
  return Array.from({ length: itemCount }, (_, idx) => {
    if (idx === draggedIndex) {
      return { displacement: 0, delayMs: 0, layer: 0 };
    }
    return (
      computeNeighborRipple(idx, gap, config) ?? {
        displacement: 0,
        delayMs: 0,
        layer: 0,
      }
    );
  });
}

export interface ReorderDraft {
  activeKey: string;
  fromIndex: number;
  toIndex: number;
  order: string[];
}

export interface ReorderOptions {
  /** Reads the committed item key order. */
  keys: () => readonly string[];
  /** Axis along which items reorder during pan gestures (default: `"vertical"`). */
  axis?: ReorderAxis;
  /** Item extent (height for vertical, width for horizontal) in points (default: `44`). */
  itemExtent?: number | (() => number);
  /** Optional live layout bounds per key for variable-height/width midpoint targeting. */
  itemBounds?: () => ReadonlyMap<string, Bounds>;
  /** Drag distance threshold in points before moving an item (default: `itemExtent * 0.5`). */
  threshold?: number;
  /** Called during live preview / drafting (or on immediate step). */
  onDraft?: (draft: ReorderDraft | null) => void;
  /** Called when a reorder commits with the new key order. */
  onCommit: (
    nextKeys: string[],
    details: { from: number; to: number; reason: ReorderReason; source: ChangeSource }
  ) => void;
}

export interface Reorder {
  draft(): ReorderDraft | null;
  start(key: string): ReorderDraft | null;
  moveTo(index: number): ReorderDraft | null;
  moveBy(delta: number): ReorderDraft | null;
  commit(reason?: ReorderReason): boolean;
  cancel(): void;
  /** Immediately moves `key` by `delta` (e.g. Alt+ArrowUp/Down or button action). */
  step(key: string, delta: number, reason?: ReorderReason): boolean;
  /** Immediately moves `key` to `toIndex`. */
  moveKeyTo(key: string, toIndex: number, reason?: ReorderReason): boolean;
  /** Begins a drag reorder draft from an NSH `onPanStart` event. */
  onPanStart(key: string, event?: PanEvent): ReorderDraft | null;
  /** Updates the active drag draft from an intermediate translation offset. */
  onPanMove(event: Pick<PanEvent, "translation">): ReorderDraft | null;
  /** Resolves and commits (or cancels) the active drag reorder from an NSH `onPanEnd` event. */
  onPanEnd(event: PanEvent): boolean;
  /** Recommended NSH `panActivation` config for the configured reorder axis. */
  panActivation(): PanActivation;
}

/**
 * Pure reorder state machine supporting both draft-based drag/keyboard grabs,
 * NSH native pan gestures (`onPanStart`/`onPanEnd`), and direct one-shot
 * reordering for cross-platform lists (touch/mouse/keyboard/agent).
 */
export function createReorder(options: ReorderOptions): Reorder {
  let currentDraft: ReorderDraft | null = null;
  const axis: ReorderAxis = options.axis ?? "vertical";

  const readItemExtent = (): number => {
    const raw =
      typeof options.itemExtent === "function"
        ? options.itemExtent()
        : options.itemExtent;
    return raw && raw > 0 ? raw : 44;
  };

  const setDraft = (next: ReorderDraft | null) => {
    currentDraft = next;
    options.onDraft?.(next);
  };

  const resolveDraftTarget = (translation: { x: number; y: number }): number | null => {
    if (!currentDraft) return null;
    const boundsMap = options.itemBounds?.();
    if (boundsMap && boundsMap.size > 0) {
      const midpoints: number[] = [];
      let allPresent = true;
      for (const k of currentDraft.order) {
        const b = boundsMap.get(k);
        if (!b) {
          allPresent = false;
          break;
        }
        const mid =
          axis === "horizontal"
            ? b.origin.x + b.size.width * 0.5
            : b.origin.y + b.size.height * 0.5;
        midpoints.push(mid);
      }
      if (allPresent && midpoints.length === currentDraft.order.length) {
        const activeIdx = currentDraft.order.indexOf(currentDraft.activeKey);
        if (activeIdx >= 0) {
          const offset = axis === "horizontal" ? translation.x : translation.y;
          const activeMid = midpoints[activeIdx];
          return dropIndex(activeMid + offset, midpoints, activeIdx);
        }
      }
    }
    const delta = computeDragDelta(translation, {
      axis,
      itemExtent: readItemExtent(),
      threshold: options.threshold,
    });
    return delta === 0 && !currentDraft ? null : currentDraft.fromIndex + delta;
  };

  const reorder: Reorder = {
    draft() {
      return currentDraft;
    },

    start(key) {
      const list = [...options.keys()];
      const fromIndex = list.indexOf(key);
      if (fromIndex < 0) return null;
      const next: ReorderDraft = {
        activeKey: key,
        fromIndex,
        toIndex: fromIndex,
        order: list,
      };
      setDraft(next);
      return next;
    },

    moveTo(index) {
      if (!currentDraft) return null;
      const clamped = Math.max(
        0,
        Math.min(currentDraft.order.length - 1, index)
      );
      const currentIdx = currentDraft.order.indexOf(currentDraft.activeKey);
      if (currentIdx < 0 || clamped === currentIdx) return currentDraft;

      const nextOrder = arrayMove(currentDraft.order, currentIdx, clamped);
      const next: ReorderDraft = {
        ...currentDraft,
        toIndex: clamped,
        order: nextOrder,
      };
      setDraft(next);
      return next;
    },

    moveBy(delta) {
      if (!currentDraft) return null;
      const currentIdx = currentDraft.order.indexOf(currentDraft.activeKey);
      if (currentIdx < 0) return null;
      return reorder.moveTo(currentIdx + delta);
    },

    commit(reason = "drag") {
      if (!currentDraft) return false;
      const { fromIndex, toIndex, order } = currentDraft;
      setDraft(null);
      if (fromIndex === toIndex) return false;
      const source: ChangeSource =
        reason === "keyboard"
          ? "keyboard"
          : reason === "drag"
            ? "pointer"
            : reason === "agent"
              ? "agent"
              : "programmatic";
      options.onCommit(order, { from: fromIndex, to: toIndex, reason, source });
      return true;
    },

    cancel() {
      if (!currentDraft) return;
      setDraft(null);
    },

    step(key, delta, reason = "keyboard") {
      const list = [...options.keys()];
      const from = list.indexOf(key);
      if (from < 0) return false;
      const to = Math.max(0, Math.min(list.length - 1, from + delta));
      if (to === from) return false;
      const next = arrayMove(list, from, to);
      const source: ChangeSource =
        reason === "keyboard"
          ? "keyboard"
          : reason === "drag"
            ? "pointer"
            : reason === "agent"
              ? "agent"
              : "programmatic";
      options.onCommit(next, { from, to, reason, source });
      return true;
    },

    moveKeyTo(key, toIndex, reason = "imperative") {
      const list = [...options.keys()];
      const from = list.indexOf(key);
      if (from < 0) return false;
      const to = Math.max(0, Math.min(list.length - 1, toIndex));
      if (to === from) return false;
      const next = arrayMove(list, from, to);
      const source: ChangeSource =
        reason === "keyboard"
          ? "keyboard"
          : reason === "drag"
            ? "pointer"
            : reason === "agent"
              ? "agent"
              : "programmatic";
      options.onCommit(next, { from, to, reason, source });
      return true;
    },

    onPanStart(key, _event) {
      return reorder.start(key);
    },

    onPanMove(event) {
      if (!currentDraft) return null;
      const target = resolveDraftTarget(event.translation);
      return target === null ? currentDraft : reorder.moveTo(target);
    },

    onPanEnd(event) {
      if (!currentDraft) return false;
      if (event.cancelled) {
        reorder.cancel();
        return false;
      }
      const target = resolveDraftTarget(event.translation);
      if (target === null || target === currentDraft.fromIndex) {
        reorder.cancel();
        return false;
      }
      reorder.moveTo(target);
      return reorder.commit("drag");
    },

    panActivation() {
      return axis === "horizontal"
        ? { activeOffsetX: 8, failOffsetY: 16 }
        : { activeOffsetY: 8, failOffsetX: 16 };
    },
  };

  return reorder;
}
