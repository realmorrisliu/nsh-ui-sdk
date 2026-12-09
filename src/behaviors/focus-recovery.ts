import type { ViewRef } from "nsh";
import type { Part } from "../kernel/types";

export type FocusRestoreModality = "keyboard" | "pointer";
export type FocusRestorePolicy = "always" | "keyboard";

export interface FocusRecoveryOptions {
  /** Primary fallback target to focus when a bound slot unmounts while holding focus. */
  fallback: () => ViewRef | undefined;
  /**
   * Ordered secondary fallback resolvers tried when `fallback()` returns
   * `undefined` (for example, when the original overlay trigger unmounted).
   */
  fallbacks?: readonly (() => ViewRef | undefined)[];
  /** Optional predicate to skip recovery (e.g. when closing externally or still open). */
  when?: () => boolean;
  /**
   * Controls whether pointer-initiated dismissals restore focus.
   * - `"always"` (default): restore focus regardless of input modality.
   * - `"keyboard"`: restore focus for keyboard / unknown modality, skip when
   *   the active dismissal modality is `"pointer"`.
   */
  restoreOn?: FocusRestorePolicy;
  /** Optional hook invoked immediately after a fallback target is focused. */
  onRecover?: (target: ViewRef) => void;
}

export interface FocusRecovery {
  /** Attach to a slot's `bind` hook; tracks focus & recovers on unmount. */
  bind(ref: ViewRef, part: Part<any, any, any>): () => void;
  /** Convenience `onFocus`/`onBlur` bindings scoped to `part.mapKey`. */
  bindings(part: Part<any, any, any>): { onFocus: () => void; onBlur: () => void };
  /**
   * Manually recover focus to the first available fallback target.
   * Returns `true` if a target was found and focused, `false` if skipped or none available.
   */
  recover(options?: { modality?: FocusRestoreModality }): boolean;
  /** Cancels any microtask-deferred recovery queued by a recent unmount. */
  cancelPending(): void;
  /** Records the current interaction modality (`"keyboard"` or `"pointer"`). */
  noteModality(modality: FocusRestoreModality): void;
  /** Resolves the first currently available fallback `ViewRef` without focusing it. */
  resolveTarget(): ViewRef | undefined;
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
 * First-class focus recovery built purely on public NSH focus APIs (`ViewRef.focus()`,
 * `onFocus` / `onBlur`).
 *
 * Restores keyboard focus to a primary or chained fallback `ViewRef` (such as a
 * SearchField's input after its Clear button vanishes, or a Dialog's trigger or
 * ancestor container after dismissal) when the focused control unmounts.
 *
 * Handles:
 * - Multi-part isolation (unmounting an unfocused sibling never steals focus)
 * - Stale-cleanup protection when a part remounts with the same `mapKey`
 * - Ordered fallback chains when the primary trigger has itself unmounted
 * - Same-tick microtask deferral & deduplication so intentional focus moves
 *   (including nested overlays) win over unmount recovery
 * - Optional `"keyboard"` vs `"always"` modality policy
 */
export function createFocusRecovery(
  options: FocusRecoveryOptions
): FocusRecovery {
  let focusedKey: string | null = null;
  let lastModality: FocusRestoreModality = "keyboard";
  let bindSeq = 0;
  let recoveryGen = 0;
  const boundTokens = new Map<string, number>();

  const resolveTarget = (): ViewRef | undefined => {
    const primary = options.fallback();
    if (primary) return primary;
    if (options.fallbacks) {
      for (const candidate of options.fallbacks) {
        const ref = candidate();
        if (ref) return ref;
      }
    }
    return undefined;
  };

  const recover = (recoverOpts?: { modality?: FocusRestoreModality }): boolean => {
    if (options.when && !options.when()) return false;
    const policy = options.restoreOn ?? "always";
    const modality = recoverOpts?.modality ?? lastModality;
    if (policy === "keyboard" && modality === "pointer") {
      recoveryGen++;
      return false;
    }
    const target = resolveTarget();
    if (!target) return false;
    // Clear tracked focus and bump generation so a same-tick unmount of the
    // previously focused slot does not trigger a duplicate focus() call.
    focusedKey = null;
    recoveryGen++;
    target.focus();
    options.onRecover?.(target);
    return true;
  };

  const noteFocus = (focused: boolean, part?: Part<any, any, any>) => {
    const key = part ? part.mapKey : "__manual__";
    if (focused) {
      focusedKey = key;
      // Intentional focus transfer supersedes any queued unmount recovery.
      recoveryGen++;
      return;
    }
    if (!part || focusedKey === key || focusedKey === "__manual__") {
      focusedKey = null;
    }
  };

  const noteModality = (modality: FocusRestoreModality) => {
    lastModality = modality;
  };

  const cancelPending = () => {
    recoveryGen++;
  };

  return {
    recover,
    cancelPending,
    noteModality,
    resolveTarget,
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
      const token = ++bindSeq;
      boundTokens.set(mapKey, token);

      return () => {
        // Guard against stale cleanup when the same mapKey already remounted.
        if (boundTokens.get(mapKey) !== token) {
          return;
        }
        boundTokens.delete(mapKey);

        const shouldRecover =
          focusedKey === mapKey ||
          (focusedKey === "__manual__" && boundTokens.size === 0);
        if (!shouldRecover) return;

        focusedKey = null;
        const scheduledGen = ++recoveryGen;
        const scheduledModality = lastModality;
        // Defer recovery so an intentional focus transfer on the same tick wins.
        scheduleMicrotask(() => {
          if (focusedKey === null && recoveryGen === scheduledGen) {
            recover({ modality: scheduledModality });
          }
        });
      };
    },
  };
}
