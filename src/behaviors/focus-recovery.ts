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
  /** Manually recover focus to the fallback ref. */
  recover(): void;
  /** Whether any bound element currently holds focus. */
  hasFocus(): boolean;
  /** Call from `onFocus` / `onBlur` if slots override focus tracking explicitly. */
  noteFocus(focused: boolean): void;
}

/**
 * Restores keyboard focus to a fallback `ViewRef` (such as a SearchField's
 * input after its Clear button vanishes) when the focused control unmounts.
 */
export function createFocusRecovery(
  options: FocusRecoveryOptions
): FocusRecovery {
  let focusedKey: string | null = null;

  const recover = () => {
    if (options.when && !options.when()) return;
    const target = options.fallback();
    target?.focus();
  };

  return {
    recover,
    hasFocus() {
      return focusedKey !== null;
    },
    noteFocus(focused) {
      if (!focused) {
        focusedKey = null;
      } else if (focusedKey === null) {
        focusedKey = "__manual__";
      }
    },
    bind(_ref, part) {
      // Note: NSH does not expose document.activeElement; track focus via
      // explicit slot `onFocus`/`onBlur` hooks or recover when bound part leaves.
      return () => {
        if (focusedKey === part.mapKey || focusedKey === "__manual__") {
          focusedKey = null;
          recover();
        }
      };
    },
  };
}
