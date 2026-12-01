import type { AgentItem } from "../kernel/types";

export const REDACTED = "[redacted]";

export type AgentErrorCode =
  | "not-found"
  | "disabled"
  | "unsupported-action"
  | `invalid-option:${string}`
  | "confirmation-denied"
  | "denied"
  | "canceled"
  | "did-not-take";

export interface AgentActionRequest {
  ref: string;
  component: string;
  label?: string;
  section?: string;
  action: string;
  args: unknown[];
  confirm?: string;
}

export type AllowCallback = (
  action: AgentActionRequest
) => boolean | Promise<boolean>;

export interface ResolvedAction {
  action: string;
  args: unknown[];
}

export function redactValue(value: unknown, secret: boolean): unknown {
  return secret ? REDACTED : value;
}

/**
 * Resolves a requested action name against a component's native `actions` list,
 * falling back to canonical protocol synonyms (`open`/`show`, `close`/`hide`,
 * `toggle`, `select`) when the native action is not present.
 */
export function resolveActionSynonym(
  requestedAction: string,
  rawArgs: readonly unknown[],
  availableActions: readonly string[],
  state: Record<string, unknown>
): ResolvedAction | null {
  if (availableActions.includes(requestedAction)) {
    return { action: requestedAction, args: [...rawArgs] };
  }

  switch (requestedAction) {
    case "open":
    case "show":
      if (availableActions.includes("setOpen")) {
        return { action: "setOpen", args: [true] };
      }
      return null;

    case "close":
    case "hide":
      if (availableActions.includes("setOpen")) {
        return { action: "setOpen", args: [false] };
      }
      return null;

    case "toggle":
      if (availableActions.includes("setOpen")) {
        return { action: "setOpen", args: [!Boolean(state.open)] };
      }
      if (availableActions.includes("setChecked")) {
        return { action: "setChecked", args: [!Boolean(state.checked)] };
      }
      if (availableActions.includes("setPressed")) {
        return { action: "setPressed", args: [!Boolean(state.pressed)] };
      }
      return null;

    case "select":
      if (availableActions.includes("setValue")) {
        return { action: "setValue", args: [...rawArgs] };
      }
      return null;

    default:
      return null;
  }
}

export function validateClosedItem(
  closed: boolean | undefined,
  items: readonly AgentItem[] | undefined,
  action: string,
  args: readonly unknown[]
): `invalid-option:${string}` | null {
  if (!closed || !items) return null;
  if (action !== "setValue" && action !== "select") return null;
  const target = args[0];
  if (target === null || target === undefined) return null;
  const needle = String(target);
  const needleLower = needle.toLowerCase();
  const found = items.some(
    (item) =>
      !item.disabled &&
      (item.value === needle || item.label.toLowerCase() === needleLower)
  );
  if (!found) {
    return `invalid-option:${needle}`;
  }
  return null;
}

export function resolveClosedItemValue(
  items: readonly AgentItem[] | undefined,
  arg: unknown
): string | undefined {
  if (!items || arg === null || arg === undefined) return undefined;
  const needle = String(arg);
  const byValue = items.find((item) => !item.disabled && item.value === needle);
  if (byValue) return byValue.value;
  const needleLower = needle.toLowerCase();
  const byLabel = items.find(
    (item) => !item.disabled && item.label.toLowerCase() === needleLower
  );
  return byLabel?.value;
}

export async function authorizeAction(
  request: AgentActionRequest,
  allow?: AllowCallback
): Promise<boolean> {
  if (request.confirm !== undefined) {
    if (!allow) return false;
    return Boolean(await allow(request));
  }
  if (allow) {
    return Boolean(await allow(request));
  }
  return true;
}
