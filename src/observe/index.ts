import {
  type ObserveOptions,
  type ObservedChange,
  addObserveListener,
} from "../agent/registry";

/**
 * Subscribes to every semantic state change across all visible mounted `nsh-ui-sdk`
 * primitives (and `WithAgent` components), automatically redacting secret fields
 * and skipping `hidden` scopes.
 */
export function observe(
  listener: (change: ObservedChange) => void,
  options?: ObserveOptions
): () => void {
  return addObserveListener(listener, options);
}

export type { ObserveOptions, ObservedChange };
