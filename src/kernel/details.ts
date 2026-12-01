/**
 * Origin of a state transition in `nsh-ui-sdk`.
 */
export type ChangeSource =
  | "pointer"
  | "keyboard"
  | "programmatic"
  | "agent"
  | "virtual";

/**
 * Context passed to `on<Key>Change` and `on<Key>Commit` handlers.
 * Calling `cancel()` prevents uncontrolled state writes and tells internal
 * behaviors (such as selection anchors or popup lifecycles) to abort.
 */
export interface ChangeDetails<Reason extends string = string> {
  readonly reason: Reason;
  readonly source: ChangeSource;
  readonly event?: unknown;
  readonly canceled: boolean;
  cancel(): void;
}

export interface ChangeOptions<Reason extends string = string> {
  reason?: Reason;
  source?: ChangeSource;
  event?: unknown;
}

const sourceStack: ChangeSource[] = [];

/**
 * Executes `fn` while attributing any triggered state changes to `source`
 * (for example, `"agent"` inside `agent.act()`).
 */
export function withSource<T>(source: ChangeSource, fn: () => T): T {
  sourceStack.push(source);
  try {
    return fn();
  } finally {
    sourceStack.pop();
  }
}

export function currentSource(): ChangeSource | undefined {
  return sourceStack.length > 0
    ? sourceStack[sourceStack.length - 1]
    : undefined;
}

const KEYBOARD_REASONS = new Set([
  "keyboard",
  "escape-key",
  "list-navigation",
  "typeahead",
  "arrow-key",
  "enter-key",
  "space-key",
  "tab-key",
  "input-change",
]);

const POINTER_REASONS = new Set([
  "press",
  "item-press",
  "trigger-press",
  "press-outside",
  "backdrop-press",
  "hover",
  "drag",
  "swipe",
  "long-press",
]);

export function resolveSource(
  reason: string,
  explicit?: ChangeSource
): ChangeSource {
  const active = currentSource();
  if (active) return active;
  if (explicit) return explicit;
  if (KEYBOARD_REASONS.has(reason)) return "keyboard";
  if (POINTER_REASONS.has(reason)) return "pointer";
  return "programmatic";
}

export function createChangeDetails<Reason extends string>(
  reason: Reason,
  source: ChangeSource,
  event?: unknown
): ChangeDetails<Reason> {
  let canceled = false;
  return {
    reason,
    source,
    event,
    get canceled() {
      return canceled;
    },
    cancel() {
      canceled = true;
    },
  };
}

const DISMISSAL_REASONS = new Set([
  "escape-key",
  "cancel",
  "press-outside",
  "backdrop-press",
  "swipe",
  "focus-out",
]);

/**
 * Whether a change reason represents an external dismissal gesture.
 */
export function isDismissal(reason: string): boolean {
  return DISMISSAL_REASONS.has(reason);
}
