import {
  type ChangeDetails,
  type ChangeOptions,
  createChangeDetails,
  resolveSource,
} from "./details";
import type { PrimitiveContext } from "./types";
import { watchers } from "./watchers";

function capitalize(key: string): string {
  return key.length === 0 ? key : key[0].toUpperCase() + key.slice(1);
}

/**
 * Creates a controlled-aware state mutator for a primitive's `api(context)`.
 *
 * When `options()[key] !== undefined` (controlled mode), `on<Key>Change(next, details)`
 * is called without mutating internal store state directly (the parent owns it).
 * When uncontrolled, `on<Key>Change(next, details)` runs first; unless `details.cancel()`
 * was called, the store is updated and `watchers.change` is notified.
 */
export function createChange<
  Options extends Record<string, any>,
  State extends Record<string, any>,
  Reason extends string = string,
>(context: PrimitiveContext<Options, State, string>) {
  return function change<K extends keyof State & string>(
    key: K,
    next: State[K],
    options: ChangeOptions<Reason> = {}
  ): boolean {
    const previous = context.store.get()[key];
    const reason = (options.reason ?? "imperative") as Reason;
    const source = resolveSource(reason, options.source);
    const details = createChangeDetails(reason, source, options.event);

    const opts = context.options() as unknown as Record<string, unknown>;
    const controlled = opts[key] !== undefined;
    const callbackName = `on${capitalize(key)}Change`;
    const callback = opts[callbackName] as
      | ((value: State[K], details: ChangeDetails<Reason>) => void)
      | undefined;

    callback?.(next, details);

    if (details.canceled) {
      watchers.cancel?.(context.id, key, source);
      return false;
    }

    if (!controlled) {
      context.store.set({ [key]: next } as unknown as Partial<State>);
    }

    watchers.change?.(context.id, key, next, details, previous);
    return true;
  };
}

/**
 * Creates a commit reporter for stepped interactions (like dragging sliders or reordering)
 * that commit a final value once the gesture completes.
 */
export function createCommit<
  Options extends Record<string, any>,
  State extends Record<string, any>,
  Reason extends string = string,
>(context: PrimitiveContext<Options, State, string>) {
  return function commit<K extends keyof State & string>(
    key: K,
    value: State[K],
    options: ChangeOptions<Reason> = {}
  ): void {
    const reason = (options.reason ?? "commit") as Reason;
    const source = resolveSource(reason, options.source);
    const details = createChangeDetails(reason, source, options.event);
    const opts = context.options() as unknown as Record<string, unknown>;
    const callbackName = `on${capitalize(key)}Commit`;
    const callback = opts[callbackName] as
      | ((val: State[K], details: ChangeDetails<Reason>) => void)
      | undefined;

    callback?.(value, details);
    watchers.commit?.(context.id, key, value, { reason, source });
  };
}
