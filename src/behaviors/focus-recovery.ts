import type { ViewRef } from "nsh";
import type { Part } from "../kernel/types";

export interface FocusRecoveryOptions {
  /** Fallback target to focus when a bound slot leaves while holding focus. */
  fallback: () => ViewRef | undefined;
  /** Optional predicate to skip recovery (e.g. when closing externally). */
  when?: () => boolean;
}

export interface FocusRecovery {
  /** Attach to a slot's `bind` hook; tracks focus & recovers on unmount. */
  bind(ref: ViewRef, part: Part<any, any, any>): () => void;
  /** Convenience `onFocus`/`onBlur` bindings scoped to `part.mapKey`. */
  bindings(part: Part<any, any, any>): { onFocus: () => void; onBlur: () => void };
  /** Manually recover focus to the fallback ref. */
  recover(): void;
  /** Whether any tracked element currently holds focus. */
  hasFocus(): boolean;
  /** Track focus transitions explicitly (pass `part` to isolate multi-part groups). */
  noteFocus(focused: boolean, part?: Part<any, any, any>): void;
}

function scheduleMicrotask(fn: () => void) {
  if (typeof queueMicrotask === "function") {
    queueMicrotask(fn);
  } else {
    Promise.resolve().then(fn);
  }
}

/**
 * Restores keyboard focus to a fallback `ViewRef` (such as a SearchField's
 * input after its Clear button vanishes) when the focused control unmounts.
 */
export function createFocusRecovery(
  options: FocusRecoveryOptions
): FocusRecovery {
  let focusedKey: string | null = null;
  const boundKeys = new Set<string>();

  const recover = () => {
    if (options.when && !options.when()) return;
    const target = options.fallback();
    target?.focus();
  };

  const noteFocus = (focused: boolean, part?: Part<any, any, any>) => {
    const key = part ? part.mapKey : "__manual__";
    if (focused) {
      focusedKey = key;
      return;
    }
    if (!part || focusedKey === key || focusedKey === "__manual__") {
      focusedKey = null;
    }
  };

  return {
    recover,
    hasFocus() {
      return focusedKey !== null;
    },
    noteFocus,
    bindings(part) {
      return {
        onFocus: () => noteFocus(true, part),
        onBlur: () => noteFocus(false, part),
      };
    },
    bind(_ref, part) {
      const mapKey = part.mapKey;
      boundKeys.add(mapKey);
      return () => {
        boundKeys.delete(mapKey);
        const shouldRecover =
          focusedKey === mapKey ||
          (focusedKey === "__manual__" && boundKeys.size === 0);
        if (!shouldRecover) return;
        focusedKey = null;
        // Defer recovery so an intentional focus transfer on the same tick wins.
        scheduleMicrotask(() => {
          if (focusedKey === null) {
            recover();
          }
        });
      };
    },
  };
}
