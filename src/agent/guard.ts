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
  | "pending-approval"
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

export type AllowDecision =
  | boolean
  | "require-confirmation"
  | "require-host-approval";

export interface AllowContext {
  /** Aborts when the caller cancels `act()` or when `allowTimeoutMs` expires. */
  readonly signal: AbortSignal;
}

export type AllowCallback = (
  action: AgentActionRequest,
  context?: AllowContext
) => AllowDecision | Promise<AllowDecision>;

export type ConfirmTokenError = "malformed" | "expired" | "mismatch" | "replayed";

export interface ResolvedAction {
  action: string;
  args: unknown[];
}

const SHA256_INIT = [
  0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
  0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const SHA256_K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

function rotr(x: number, n: number): number {
  return ((x >>> n) | (x << (32 - n))) >>> 0;
}

function utf8Bytes(input: string): Uint8Array {
  const out: number[] = [];
  for (let i = 0; i < input.length; i++) {
    let cp = input.charCodeAt(i);
    if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < input.length) {
      const lo = input.charCodeAt(i + 1);
      if (lo >= 0xdc00 && lo <= 0xdfff) {
        cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
        i++;
      }
    }
    if (cp < 0x80) {
      out.push(cp);
    } else if (cp < 0x800) {
      out.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    } else if (cp < 0x10000) {
      out.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    } else {
      out.push(
        0xf0 | (cp >> 18),
        0x80 | ((cp >> 12) & 0x3f),
        0x80 | ((cp >> 6) & 0x3f),
        0x80 | (cp & 0x3f)
      );
    }
  }
  return new Uint8Array(out);
}

/** Standard FIPS 180-4 SHA-256 digest (pure JS, zero DOM/WebCrypto globals). */
export function sha256(data: Uint8Array): Uint8Array {
  const h = SHA256_INIT.slice();
  const rem = (data.length + 1) % 64;
  const padLen = rem <= 56 ? 56 - rem : 120 - rem;
  const padded = new Uint8Array(data.length + 1 + padLen + 8);
  padded.set(data, 0);
  padded[data.length] = 0x80;
  const bitLen = data.length * 8;
  const hi = Math.floor(bitLen / 0x100000000);
  const lo = bitLen >>> 0;
  const lenOff = padded.length - 8;
  padded[lenOff] = (hi >>> 24) & 0xff;
  padded[lenOff + 1] = (hi >>> 16) & 0xff;
  padded[lenOff + 2] = (hi >>> 8) & 0xff;
  padded[lenOff + 3] = hi & 0xff;
  padded[lenOff + 4] = (lo >>> 24) & 0xff;
  padded[lenOff + 5] = (lo >>> 16) & 0xff;
  padded[lenOff + 6] = (lo >>> 8) & 0xff;
  padded[lenOff + 7] = lo & 0xff;

  const w = new Uint32Array(64);
  for (let off = 0; off < padded.length; off += 64) {
    for (let i = 0; i < 16; i++) {
      const j = off + i * 4;
      w[i] =
        ((padded[j] << 24) |
          (padded[j + 1] << 16) |
          (padded[j + 2] << 8) |
          padded[j + 3]) >>>
        0;
    }
    for (let i = 16; i < 64; i++) {
      const s0 = (rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >>> 3)) >>> 0;
      const s1 = (rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >>> 10)) >>> 0;
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let [a, b, c, d, e, f, g, hh] = h;
    for (let i = 0; i < 64; i++) {
      const s1 = (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) >>> 0;
      const ch = ((e & f) ^ (~e & g)) >>> 0;
      const temp1 = (hh + s1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const s0 = (rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) >>> 0;
      const maj = ((a & b) ^ (a & c) ^ (b & c)) >>> 0;
      const temp2 = (s0 + maj) >>> 0;

      hh = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }
    h[0] = (h[0] + a) >>> 0;
    h[1] = (h[1] + b) >>> 0;
    h[2] = (h[2] + c) >>> 0;
    h[3] = (h[3] + d) >>> 0;
    h[4] = (h[4] + e) >>> 0;
    h[5] = (h[5] + f) >>> 0;
    h[6] = (h[6] + g) >>> 0;
    h[7] = (h[7] + hh) >>> 0;
  }

  const out = new Uint8Array(32);
  for (let i = 0; i < 8; i++) {
    out[i * 4] = (h[i] >>> 24) & 0xff;
    out[i * 4 + 1] = (h[i] >>> 16) & 0xff;
    out[i * 4 + 2] = (h[i] >>> 8) & 0xff;
    out[i * 4 + 3] = h[i] & 0xff;
  }
  return out;
}

/** Standard RFC 2104 HMAC-SHA256 authentication tag. */
export function hmacSha256(key: Uint8Array, data: Uint8Array): Uint8Array {
  const kBlock = new Uint8Array(64);
  if (key.length > 64) {
    kBlock.set(sha256(key), 0);
  } else {
    kBlock.set(key, 0);
  }
  const ipad = new Uint8Array(64 + data.length);
  for (let i = 0; i < 64; i++) ipad[i] = kBlock[i] ^ 0x36;
  ipad.set(data, 64);
  const inner = sha256(ipad);

  const opad = new Uint8Array(64 + 32);
  for (let i = 0; i < 64; i++) opad[i] = kBlock[i] ^ 0x5c;
  opad.set(inner, 64);
  return sha256(opad);
}

function bytesToHex(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i++) {
    s += bytes[i].toString(16).padStart(2, "0");
  }
  return s;
}

/** Standard RFC 2104 HMAC-SHA256 encoded as lowercase hex. */
export function hmacSha256Hex(
  key: Uint8Array | string,
  data: Uint8Array | string
): string {
  const k = typeof key === "string" ? utf8Bytes(key) : key;
  const d = typeof data === "string" ? utf8Bytes(data) : data;
  return bytesToHex(hmacSha256(k, d));
}

let customSecureRandom: ((out: Uint8Array) => void) | undefined;

/**
 * Configures an explicit host-provided CSPRNG filler for runtimes that do not
 * expose `globalThis.crypto.getRandomValues`. Passing `undefined` restores default lookup.
 */
export function setSecureRandomProvider(
  provider?: (out: Uint8Array) => void
): void {
  customSecureRandom = provider;
}

function secureRandomBytes(len: number): Uint8Array {
  const out = new Uint8Array(len);
  if (customSecureRandom) {
    customSecureRandom(out);
    return out;
  }
  const g = globalThis as {
    crypto?: { getRandomValues?: (arr: Uint8Array) => Uint8Array };
  };
  if (g.crypto?.getRandomValues) {
    g.crypto.getRandomValues(out);
    return out;
  }
  throw new Error(
    "nsh-ui-sdk: secure CSPRNG (crypto.getRandomValues or setSecureRandomProvider) is required to mint confirmation credentials"
  );
}

let processHmacKey: Uint8Array | undefined;
function getProcessHmacKey(): Uint8Array {
  if (!processHmacKey) {
    processHmacKey = secureRandomBytes(32);
  }
  return processHmacKey;
}

let nonceCounter = 1;

function nextConfirmNonceHex(): string {
  const raw = secureRandomBytes(16);
  const seq = nonceCounter++;
  raw[12] ^= (seq >>> 24) & 0xff;
  raw[13] ^= (seq >>> 16) & 0xff;
  raw[14] ^= (seq >>> 8) & 0xff;
  raw[15] ^= seq & 0xff;
  return bytesToHex(raw);
}

export function generateApprovalId(): string {
  return `apr_${nextConfirmNonceHex()}`;
}

export function canonicalJsonStringify(value: unknown): string {
  if (value === null || typeof value !== "object") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value
      .map((item) => (item === undefined ? "null" : canonicalJsonStringify(item)))
      .join(",")}]`;
  }
  const rec = value as Record<string, unknown>;
  const keys = Object.keys(rec)
    .filter((k) => rec[k] !== undefined)
    .sort();
  const entries = keys.map(
    (k) => `${JSON.stringify(k)}:${canonicalJsonStringify(rec[k])}`
  );
  return `{${entries.join(",")}}`;
}

function canonicalConfirmPayload(
  expirySecs: number,
  nonceHex: string,
  request: AgentActionRequest
): Uint8Array {
  const argsJson = canonicalJsonStringify(request.args ?? []);
  const prompt = request.confirm ?? "";
  return utf8Bytes(
    JSON.stringify([
      "ct2",
      expirySecs,
      nonceHex,
      request.ref,
      request.action,
      argsJson,
      prompt,
    ])
  );
}

export function mintConfirmTokenAt(
  request: AgentActionRequest,
  nowMs: number,
  ttlMs: number = DEFAULT_CONFIRM_TOKEN_TTL_MS,
  key?: Uint8Array,
  nonceHex?: string
): string {
  const activeKey = key ?? getProcessHmacKey();
  const ttlSecs = Math.max(1, Math.ceil(ttlMs / 1000));
  const nowSecs = Math.floor(nowMs / 1000);
  const expirySecs = nowSecs + ttlSecs;
  const nonce = (nonceHex ?? nextConfirmNonceHex()).toLowerCase();
  const tag = bytesToHex(
    hmacSha256(activeKey, canonicalConfirmPayload(expirySecs, nonce, request))
  );
  return `ct2.${expirySecs}.${nonce}.${tag}`;
}

export function mintConfirmToken(
  request: AgentActionRequest,
  ttlMs: number = DEFAULT_CONFIRM_TOKEN_TTL_MS
): string {
  return mintConfirmTokenAt(request, Date.now(), ttlMs, getProcessHmacKey());
}

export function verifyConfirmTokenAt(
  token: string,
  request: AgentActionRequest,
  nowMs: number,
  key?: Uint8Array
): { ok: true; nonce: string; expirySecs: number } | { ok: false; reason: ConfirmTokenError } {
  const parts = token.split(".");
  if (parts.length !== 4 || parts[0] !== "ct2") {
    return { ok: false, reason: "malformed" };
  }
  const expirySecs = Number(parts[1]);
  if (!Number.isInteger(expirySecs) || expirySecs < 0 || !/^[0-9]+$/.test(parts[1])) {
    return { ok: false, reason: "malformed" };
  }
  const nonceRaw = parts[2];
  if (!/^[0-9a-fA-F]{32}$/.test(nonceRaw)) {
    return { ok: false, reason: "malformed" };
  }
  const provided = parts[3];
  if (!/^[0-9a-fA-F]{64}$/.test(provided)) {
    return { ok: false, reason: "malformed" };
  }
  const nowSecs = Math.floor(nowMs / 1000);
  if (nowSecs > expirySecs) {
    return { ok: false, reason: "expired" };
  }
  const activeKey = key ?? getProcessHmacKey();
  const nonce = nonceRaw.toLowerCase();
  const expected = bytesToHex(
    hmacSha256(activeKey, canonicalConfirmPayload(expirySecs, nonce, request))
  );
  let diff = 0;
  const lower = provided.toLowerCase();
  for (let i = 0; i < expected.length; i++) {
    diff |= expected.charCodeAt(i) ^ lower.charCodeAt(i);
  }
  if (diff !== 0) {
    return { ok: false, reason: "mismatch" };
  }
  return { ok: true, nonce, expirySecs };
}

export function verifyConfirmToken(
  token: string,
  request: AgentActionRequest
): { ok: true; nonce: string; expirySecs: number } | { ok: false; reason: ConfirmTokenError } {
  return verifyConfirmTokenAt(token, request, Date.now(), getProcessHmacKey());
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
  allow?: AllowCallback,
  context?: AllowContext
): Promise<
  | "allow"
  | "deny"
  | "require-confirmation"
  | "require-host-approval"
  | "aborted"
> {
  if (context?.signal.aborted) {
    return "aborted";
  }
  const invokeAllow = async (cb: AllowCallback) => {
    const raw = cb(request, context);
    if (!context || !(raw instanceof Promise)) {
      return raw;
    }
    if (context.signal.aborted) {
      return "aborted" as const;
    }
    return new Promise<AllowDecision | "aborted">((resolve, reject) => {
      const onAbort = () => resolve("aborted");
      context.signal.addEventListener("abort", onAbort, { once: true });
      raw.then(
        (v) => {
          context.signal.removeEventListener("abort", onAbort);
          resolve(context.signal.aborted ? "aborted" : v);
        },
        (err) => {
          context.signal.removeEventListener("abort", onAbort);
          if (context.signal.aborted) {
            resolve("aborted");
          } else {
            reject(err);
          }
        }
      );
    });
  };
  if (request.confirm !== undefined) {
    if (!allow) return "deny";
    const res = await invokeAllow(allow);
    if (res === "aborted") return "aborted";
    if (res === "require-confirmation") return "require-confirmation";
    if (res === "require-host-approval") return "require-host-approval";
    return res ? "allow" : "deny";
  }
  if (allow) {
    const res = await invokeAllow(allow);
    if (res === "aborted") return "aborted";
    if (res === "require-confirmation") return "require-confirmation";
    if (res === "require-host-approval") return "require-host-approval";
    return res ? "allow" : "deny";
  }
  return "allow";
}

export async function authorizeAction(
  request: AgentActionRequest,
  allow?: AllowCallback,
  context?: AllowContext
): Promise<boolean> {
  return (await authorizeActionDecision(request, allow, context)) === "allow";
}
