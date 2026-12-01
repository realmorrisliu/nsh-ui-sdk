import type { PanActivation, PanEvent } from "nsh";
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
      const delta = computeDragDelta(event.translation, {
        axis,
        itemExtent: readItemExtent(),
        threshold: options.threshold,
      });
      return reorder.moveTo(currentDraft.fromIndex + delta);
    },

    onPanEnd(event) {
      if (!currentDraft) return false;
      if (event.cancelled) {
        reorder.cancel();
        return false;
      }
      const delta = computeDragDelta(event.translation, {
        axis,
        itemExtent: readItemExtent(),
        threshold: options.threshold,
      });
      if (delta === 0) {
        reorder.cancel();
        return false;
      }
      reorder.moveTo(currentDraft.fromIndex + delta);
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
