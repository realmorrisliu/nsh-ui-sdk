import type { AgentItem } from "../kernel/types";

export const REDACTED = "[redacted]";
export const DEFAULT_CONFIRM_TOKEN_TTL_MS = 60_000;

export type AgentErrorCode =
  | "not-found"
  | "ambiguous"
  | "disabled"
  | "unsupported-action"
  | `invalid-option:${string}`
  | "confirmation-denied"
  | "confirmation-required"
  | "expectation-failed"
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

export type AllowDecision = boolean | "require-confirmation";

export type AllowCallback = (
  action: AgentActionRequest
) => AllowDecision | Promise<AllowDecision>;

export type ConfirmTokenError = "malformed" | "expired" | "mismatch";

export interface ResolvedAction {
  action: string;
  args: unknown[];
}

function createProcessMacKeys(): [number, number, number, number] {
  const randomSeed = () => Math.floor(Math.random() * 0x1_0000_0000) >>> 0;
  const g = globalThis as { crypto?: { getRandomValues?: (arr: Uint32Array) => Uint32Array } };
  if (g.crypto?.getRandomValues) {
    const buf = new Uint32Array(4);
    g.crypto.getRandomValues(buf);
    return [buf[0] >>> 0, buf[1] >>> 0, buf[2] >>> 0, buf[3] >>> 0];
  }
  const t = Date.now() >>> 0;
  return [
    (randomSeed() ^ t) >>> 0,
    (randomSeed() ^ Math.imul(t, 0x9e3779b1)) >>> 0,
    (randomSeed() ^ (t << 7)) >>> 0,
    (randomSeed() ^ 0xa5a55a5a) >>> 0,
  ];
}

const PROCESS_MAC_KEYS = createProcessMacKeys();

function computeMacHex(
  keys: readonly [number, number, number, number],
  payload: string
): string {
  let s0 = (0x736f6d65 ^ keys[0]) >>> 0;
  let s1 = (0x70736575 ^ keys[1]) >>> 0;
  let s2 = (0x646f7261 ^ keys[2]) >>> 0;
  let s3 = (0x6e646f6d ^ keys[3]) >>> 0;
  for (let i = 0; i < payload.length; i++) {
    const ch = payload.charCodeAt(i);
    s0 = (Math.imul(s0 ^ ch, 0x85ebca6b) + i) >>> 0;
    s1 = ((s1 << 13) | (s1 >>> 19)) ^ s0;
    s1 = Math.imul(s1, 0xc2b2ae35) >>> 0;
    s2 = (Math.imul(s2 ^ (ch + 17), 0x27d4eb2f) + s1) >>> 0;
    s3 = ((s3 << 7) | (s3 >>> 25)) ^ s2;
    s3 = Math.imul(s3 ^ keys[i & 3], 0x9e3779b1) >>> 0;
  }
  for (let round = 0; round < 4; round++) {
    s0 = Math.imul(s0 ^ s2 ^ payload.length, 0x85ebca6b) >>> 0;
    s1 = Math.imul(s1 ^ s3 ^ keys[1], 0xc2b2ae35) >>> 0;
    s2 = Math.imul(s2 ^ s0 ^ keys[2], 0x27d4eb2f) >>> 0;
    s3 = Math.imul(s3 ^ s1 ^ keys[3], 0x9e3779b1) >>> 0;
  }
  const hex = (n: number) => (n >>> 0).toString(16).padStart(8, "0");
  return `${hex(s0)}${hex(s1)}${hex(s2)}${hex(s3)}`;
}

function canonicalConfirmPayload(
  expirySecs: number,
  request: AgentActionRequest
): string {
  const argsJson = JSON.stringify(request.args ?? []);
  const prompt = request.confirm ?? "";
  return `ct1|${expirySecs}|${request.ref}|${request.action}|${argsJson}|${prompt}`;
}

export function mintConfirmTokenAt(
  request: AgentActionRequest,
  nowMs: number,
  ttlMs: number = DEFAULT_CONFIRM_TOKEN_TTL_MS,
  keys: readonly [number, number, number, number] = PROCESS_MAC_KEYS
): string {
  const ttlSecs = Math.max(1, Math.ceil(ttlMs / 1000));
  const nowSecs = Math.floor(nowMs / 1000);
  const expirySecs = nowSecs + ttlSecs;
  const tag = computeMacHex(keys, canonicalConfirmPayload(expirySecs, request));
  return `ct1.${expirySecs}.${tag}`;
}

export function mintConfirmToken(
  request: AgentActionRequest,
  ttlMs: number = DEFAULT_CONFIRM_TOKEN_TTL_MS
): string {
  return mintConfirmTokenAt(request, Date.now(), ttlMs, PROCESS_MAC_KEYS);
}

export function verifyConfirmTokenAt(
  token: string,
  request: AgentActionRequest,
  nowMs: number,
  keys: readonly [number, number, number, number] = PROCESS_MAC_KEYS
): { ok: true } | { ok: false; reason: ConfirmTokenError } {
  const parts = token.split(".");
  if (parts.length !== 3 || parts[0] !== "ct1") {
    return { ok: false, reason: "malformed" };
  }
  const expirySecs = Number(parts[1]);
  if (!Number.isInteger(expirySecs) || expirySecs < 0 || !/^[0-9]+$/.test(parts[1])) {
    return { ok: false, reason: "malformed" };
  }
  const provided = parts[2];
  if (!/^[0-9a-fA-F]{32}$/.test(provided)) {
    return { ok: false, reason: "malformed" };
  }
  const nowSecs = Math.floor(nowMs / 1000);
  if (nowSecs > expirySecs) {
    return { ok: false, reason: "expired" };
  }
  const expected = computeMacHex(
    keys,
    canonicalConfirmPayload(expirySecs, request)
  );
  let diff = 0;
  const lower = provided.toLowerCase();
  for (let i = 0; i < expected.length; i++) {
    diff |= expected.charCodeAt(i) ^ lower.charCodeAt(i);
  }
  if (diff !== 0) {
    return { ok: false, reason: "mismatch" };
  }
  return { ok: true };
}

export function verifyConfirmToken(
  token: string,
  request: AgentActionRequest
): { ok: true } | { ok: false; reason: ConfirmTokenError } {
  return verifyConfirmTokenAt(token, request, Date.now(), PROCESS_MAC_KEYS);
}

export function redactValue(value: unknown, secret: boolean): unknown {
  return secret ? REDACTED : value;
}

/**
 * Resolves a requested action name against a component's native `actions` list,
 * falling back to canonical protocol synonyms (`open`/`show`, `close`/`hide`,
 * `toggle`, `select`, `click`/`press`) when the native action is not present.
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
    case "click":
      if (availableActions.includes("press")) {
        return { action: "press", args: [...rawArgs] };
      }
      return null;

    case "press":
      if (availableActions.includes("click")) {
        return { action: "click", args: [...rawArgs] };
      }
      return null;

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

export async function authorizeActionDecision(
  request: AgentActionRequest,
  allow?: AllowCallback
): Promise<"allow" | "deny" | "require-confirmation"> {
  if (request.confirm !== undefined) {
    if (!allow) return "deny";
    const res = await allow(request);
    if (res === "require-confirmation") return "require-confirmation";
    return res ? "allow" : "deny";
  }
  if (allow) {
    const res = await allow(request);
    if (res === "require-confirmation") return "require-confirmation";
    return res ? "allow" : "deny";
  }
  return "allow";
}

export async function authorizeAction(
  request: AgentActionRequest,
  allow?: AllowCallback
): Promise<boolean> {
  return (await authorizeActionDecision(request, allow)) === "allow";
}
