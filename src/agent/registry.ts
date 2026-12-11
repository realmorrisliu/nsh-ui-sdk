import type { ChangeDetails, ChangeSource } from "../kernel/details";
import { withSource } from "../kernel/details";
import { sameSlotState, sameValue } from "../kernel/store";
import type { AgentItem, PrimitiveInstance } from "../kernel/types";
import { watchEarlier, watchers } from "../kernel/watchers";
import {
  type AgentActionRequest,
  type AllowCallback,
  type ConfirmTokenError,
  DEFAULT_CONFIRM_TOKEN_TTL_MS,
  REDACTED,
  authorizeActionDecision,
  canonicalJsonStringify,
  generateApprovalId,
  mintConfirmToken,
  redactValue,
  resolveActionSynonym,
  resolveClosedItemValue,
  validateClosedItem,
  verifyConfirmToken,
} from "./guard";

export const PROTOCOL_VERSION = "nsh-agent/0.3";
export const SPEC_VERSION = "0.3.0";
export const MAX_SNAPSHOT_COMPONENTS = 100;

export interface AgentRevealBinding {
  /** Revealer `ref`, instance `id`, accessible `label`, or `PrimitiveInstance`. */
  revealer: string | PrimitiveInstance;
  /** Value passed to the revealer action (e.g. tab key `"security"`, or `true`). */
  value: unknown;
  /** Optional action override on the revealer (defaults to `"setValue"`, or `"setOpen"` for booleans). */
  action?: string;
}

export interface AgentScopeMeta {
  section?: string;
  row?: string;
  secret?: boolean;
  hidden?: boolean;
  confirm?: string;
  /** Single reveal binding (shorthand; normalized into `reveals`). */
  reveal?: AgentRevealBinding;
  /** Ordered chain of enclosing reveal bindings from outermost to innermost. */
  reveals?: AgentRevealBinding[];
}

export interface AgentComponent {
  ref: string;
  component: string;
  label?: string;
  testId?: string;
  section?: string;
  row?: string;
  confirm?: string;
  offPage?: boolean;
  reveals?: boolean;
  items?: AgentItem[];
  more?: number;
  text?: string[];
  actions: string[];
  [state: string]: unknown;
}

export interface AgentStep {
  ref: string;
  row?: string;
  action: string;
  args?: unknown[];
  confirmToken?: string;
  approvalId?: string;
}

export interface AgentStepResult {
  ok: boolean;
  ref: string;
  action: string;
  error?: string;
  detail?: string;
  confirmToken?: string;
  approvalId?: string;
  state?: Record<string, unknown>;
}

export interface SnapshotPageResult {
  components: AgentComponent[];
  more?: number;
}

export interface AgentActBatchResult {
  ok: boolean;
  stoppedAt?: number;
  appeared: string[];
  changes?: ObservedChange[];
  results: AgentStepResult[];
}

export interface ObservedChange {
  ref: string;
  component: string;
  id: string;
  label?: string;
  section?: string;
  key: string;
  value: unknown;
  previous: unknown;
  reason: string;
  source: ChangeSource;
}

export interface ObserveOptions {
  ref?: string;
  component?: string;
  section?: string;
}

export interface ExternalAgentTarget {
  id: string;
  /** True when the caller explicitly supplied `id` (used for stable offPage remount matching). */
  explicitId?: boolean;
  component: string;
  label?: () => string | undefined;
  testId?: string;
  state: () => Record<string, unknown>;
  actions: Record<string, (...args: any[]) => unknown>;
  items?: () => AgentItem[];
  closed?: boolean;
  reveals?: boolean;
  secret?: boolean;
  hidden?: boolean;
  confirm?: string;
  row?: string;
  disabled?: () => boolean;
  pending?: () => boolean;
  error?: () => string | null | undefined;
  revealBy?: string | PrimitiveInstance;
  revealValue?: unknown;
  revealAction?: string;
}

interface RegistryEntry {
  ref: string;
  id: string;
  explicitId: boolean;
  component: string;
  scope: AgentScopeMeta;
  instance?: PrimitiveInstance;
  external?: ExternalAgentTarget;
  /** Monotonic write token tying settle reconciliation to the owning invocation (reclaimed on unmount). */
  lastWriteToken: number;
  /** Per-key external/observer write tokens so an independent status event (e.g. `pending`) never blocks reconciliation of other keys (e.g. `value`). */
  externalWriteTokenByKey?: Map<string, number>;
}

interface ResolvedRevealLink {
  revealerRef?: string;
  revealerId?: string;
  revealerTarget?: string;
  value: unknown;
  action?: string;
}

export interface OffPageDescriptor {
  id?: string;
  component: string;
  label?: string;
  section?: string;
  row?: string;
  secret?: boolean;
  closed?: boolean;
  reveals?: boolean;
  confirm?: string;
  items?: AgentItem[];
  actions?: string[];
  scope?: AgentScopeMeta;
  revealBy?: string | PrimitiveInstance;
  revealValue?: unknown;
  revealAction?: string;
}

interface OffPageEntry {
  declaredToken?: number;
  ref: string;
  id: string;
  explicitId: boolean;
  component: string;
  label?: string;
  section?: string;
  row?: string;
  secret: boolean;
  closed: boolean;
  confirm?: string;
  disabled: boolean;
  items?: AgentItem[];
  revealChain: ResolvedRevealLink[];
  snapshot: AgentComponent;
}

interface ObserveSubscription {
  listener: (change: ObservedChange) => void;
  options?: ObserveOptions;
}

const VERB_PATTERN =
  /^(set[A-Z]|(open|close|toggle|select|clear|next|previous|first|last|show|hide|expand|collapse|increment|decrement|reset|submit|add|remove|move|reorder)([A-Z]|$))/;

const STATE_FIELDS = [
  "value",
  "values",
  "checked",
  "pressed",
  "open",
  "query",
  "order",
  "disabled",
  "pending",
  "error",
  "multiple",
  "placeholder",
  "min",
  "max",
  "step",
] as const;

const REDACTED_FIELDS = new Set([
  "value",
  "values",
  "query",
  "checked",
  "pressed",
]);

const MAX_SNAPSHOT_ITEMS = 25;

const scopeByInstance = new WeakMap<object, AgentScopeMeta>();
let activeScopeReader: (() => AgentScopeMeta) | undefined;

export function setScopeReader(reader: () => AgentScopeMeta) {
  activeScopeReader = reader;
}

function normalizeRevealList(meta?: AgentScopeMeta): AgentRevealBinding[] {
  if (!meta) return [];
  if (meta.reveals && meta.reveals.length > 0) {
    return [...meta.reveals];
  }
  if (meta.reveal) {
    return [meta.reveal];
  }
  return [];
}

function mergeScopeMeta(
  inherited: AgentScopeMeta,
  extra?: AgentScopeMeta
): AgentScopeMeta {
  const inheritedReveals = normalizeRevealList(inherited);
  const extraReveals = normalizeRevealList(extra);
  const combinedReveals =
    extraReveals.length > 0
      ? [...inheritedReveals, ...extraReveals]
      : inheritedReveals;

  return {
    section:
      inherited.section && extra?.section
        ? `${inherited.section} > ${extra.section}`
        : extra?.section ?? inherited.section,
    row: extra?.row ?? inherited.row,
    secret: extra?.secret ?? inherited.secret,
    hidden: extra?.hidden ?? inherited.hidden,
    confirm: extra?.confirm ?? inherited.confirm,
    ...(combinedReveals.length > 0
      ? {
          reveal: combinedReveals[combinedReveals.length - 1],
          reveals: combinedReveals,
        }
      : {}),
  };
}

let nextRefNum = 1;
let nextDeclToken = 1;
const entriesById = new Map<string, RegistryEntry>();
const entriesByRef = new Map<string, RegistryEntry>();
const offPageByRef = new Map<string, OffPageEntry>();
const observeSubscriptions = new Set<ObserveSubscription>();
const lastCommitById = new Map<string, number>();
const lastExternalChangeById = new Map<string, number>();
let commitSeq = 0;
let externalChangeSeq = 0;
let installed = false;

function readLabel(entry: RegistryEntry): string | undefined {
  if (entry.external) {
    return entry.external.label?.();
  }
  const inst = entry.instance;
  if (!inst) return undefined;
  const opts = inst.options() as Record<string, unknown>;
  if (typeof opts.accessibilityLabel === "string" && opts.accessibilityLabel) {
    return opts.accessibilityLabel;
  }
  if (typeof opts.label === "string" && opts.label) {
    return opts.label;
  }
  const custom = inst.agent?.label?.(opts, inst.store.get());
  if (custom) return custom;
  for (const part of inst.partsMap.values()) {
    const p = part.props as Record<string, unknown>;
    if (typeof p.accessibilityLabel === "string" && p.accessibilityLabel) {
      return p.accessibilityLabel;
    }
  }
  return undefined;
}

function isSecret(entry: RegistryEntry): boolean {
  if (entry.scope.secret) return true;
  if (entry.external?.secret) return true;
  const inst = entry.instance;
  if (inst?.agent?.secret) return true;
  const opts = inst?.options() as Record<string, unknown> | undefined;
  if (opts?.masked === true) return true;
  return false;
}

function isHidden(entry: RegistryEntry): boolean {
  if (entry.scope.hidden) return true;
  if (entry.external?.hidden) return true;
  const inst = entry.instance;
  if (inst?.agent?.shown && !inst.agent.shown(inst.store.get())) {
    return true;
  }
  return false;
}

function isDisabled(entry: RegistryEntry): boolean {
  if (entry.external) {
    if (entry.external.disabled) {
      return Boolean(entry.external.disabled());
    }
    return entry.external.state().disabled === true;
  }
  const inst = entry.instance;
  if (!inst) return false;
  const opts = inst.options() as Record<string, unknown>;
  const state = inst.store.get() as Record<string, unknown>;
  return Boolean(opts.disabled ?? state.disabled);
}

function isRevealer(entry: RegistryEntry): boolean {
  if (entry.external?.reveals) return true;
  if (entry.instance?.agent?.reveals) return true;
  return false;
}

function listActions(entry: RegistryEntry): string[] {
  if (isDisabled(entry)) return [];
  if (entry.external) {
    return Object.keys(entry.external.actions);
  }
  const inst = entry.instance;
  if (!inst) return [];
  if (inst.agent?.actions) {
    return [...inst.agent.actions];
  }
  const api = inst.api as Record<string, unknown>;
  return Object.keys(api).filter(
    (k) => k !== "internal" && typeof api[k] === "function" && VERB_PATTERN.test(k)
  );
}

function readItems(entry: RegistryEntry): AgentItem[] | undefined {
  if (entry.external) {
    return entry.external.items?.();
  }
  const inst = entry.instance;
  if (!inst) return undefined;
  const state = inst.store.get() as Record<string, unknown>;
  if (inst.agent?.items) {
    return inst.agent.items(inst.api, state);
  }
  if (Array.isArray(state.items)) {
    return state.items as AgentItem[];
  }
  return undefined;
}

function readRawState(entry: RegistryEntry): Record<string, unknown> {
  if (entry.external) {
    const out: Record<string, unknown> = { ...entry.external.state() };
    // Merge external status providers into raw state so setter verification (e.g.
    // `setPending(false)` / `setError("")`) sees the same effective status values
    // that snapshots project (while `serializeEntry` omits falsy/empty status keys).
    if (entry.external.pending) {
      out.pending = Boolean(entry.external.pending());
    }
    if (entry.external.error) {
      const err = entry.external.error();
      out.error = err !== undefined ? err : null;
    }
    return out;
  }
  if (entry.instance) {
    const state = entry.instance.store.get() as Record<string, unknown>;
    const opts = entry.instance.options() as Record<string, unknown>;
    const out: Record<string, unknown> = { ...state };
    if (!("pending" in out) && opts.pending !== undefined) {
      out.pending = opts.pending;
    }
    if (!("error" in out) && opts.error !== undefined) {
      out.error = opts.error;
    }
    return out;
  }
  return {};
}

const RESERVED_COMPONENT_FIELDS = new Set([
  "ref",
  "component",
  "label",
  "testId",
  "section",
  "row",
  "confirm",
  "offPage",
  "reveals",
  "items",
  "more",
  "text",
  "actions",
]);

function extractRedactedState(comp: AgentComponent): Record<string, unknown> | undefined {
  const out: Record<string, unknown> = {};
  let count = 0;
  for (const [k, v] of Object.entries(comp)) {
    if (!RESERVED_COMPONENT_FIELDS.has(k) && v !== undefined) {
      out[k] = v;
      count++;
    }
  }
  return count > 0 ? out : undefined;
}

function readTestId(entry: RegistryEntry): string | undefined {
  if (entry.external?.testId) {
    const trimmed = entry.external.testId.trim();
    return trimmed || undefined;
  }
  if (entry.instance) {
    const opts = entry.instance.options() as Record<string, unknown>;
    const raw =
      typeof opts.testID === "string"
        ? opts.testID
        : typeof opts.testId === "string"
          ? opts.testId
          : undefined;
    if (raw && raw.trim()) return raw.trim();
  }
  return undefined;
}

function serializeEntry(
  entry: RegistryEntry,
  includeItems = true
): AgentComponent {
  const secret = isSecret(entry);
  const label = readLabel(entry);
  const testId = readTestId(entry);
  const items = includeItems ? readItems(entry) : undefined;
  const actions = listActions(entry);

  const out: AgentComponent = {
    ref: entry.ref,
    component: entry.component,
    ...(label ? { label } : {}),
    ...(testId ? { testId } : {}),
    ...(entry.scope.section ? { section: entry.scope.section } : {}),
    ...(entry.scope.row ? { row: entry.scope.row } : {}),
    ...(entry.scope.confirm ? { confirm: entry.scope.confirm } : {}),
    ...(isRevealer(entry) ? { reveals: true } : {}),
    actions,
  };

  if (entry.external) {
    const st = entry.external.state();
    for (const [k, v] of Object.entries(st)) {
      if (v !== undefined) {
        if (k === "text" && Array.isArray(v)) {
          out.text = secret ? [REDACTED] : [...v];
        } else if (k === "pending") {
          if (v === true) out.pending = true;
        } else if (k === "error") {
          if (typeof v === "string" && v.length > 0) out.error = v;
        } else if (!RESERVED_COMPONENT_FIELDS.has(k)) {
          out[k] = REDACTED_FIELDS.has(k) ? redactValue(v, secret) : v;
        }
      }
    }
    if (entry.external.pending) {
      if (entry.external.pending()) {
        out.pending = true;
      } else {
        delete out.pending;
      }
    }
    if (entry.external.error) {
      const errMsg = entry.external.error();
      if (typeof errMsg === "string" && errMsg.length > 0) {
        out.error = errMsg;
      } else {
        delete out.error;
      }
    }
    if (isDisabled(entry)) {
      out.disabled = true;
    } else {
      delete out.disabled;
    }
  } else if (entry.instance) {
    const inst = entry.instance;
    const state = inst.store.get() as Record<string, unknown>;
    const opts = inst.options() as Record<string, unknown>;

    for (const key of STATE_FIELDS) {
      const val = key in state ? state[key] : opts[key];
      if (val !== undefined) {
        if (key === "pending") {
          if (val === true) out.pending = true;
        } else if (key === "error") {
          if (typeof val === "string" && val.length > 0) out.error = val;
        } else {
          out[key] = REDACTED_FIELDS.has(key) ? redactValue(val, secret) : val;
        }
      }
    }

    const text = inst.agent?.text?.(state, inst.api);
    if (text && text.length > 0) {
      out.text = secret ? [REDACTED] : [...text];
    }
  }

  if (items && items.length > 0) {
    out.items = items.slice(0, MAX_SNAPSHOT_ITEMS);
    if (items.length > MAX_SNAPSHOT_ITEMS) {
      out.more = items.length - MAX_SNAPSHOT_ITEMS;
    }
  }

  return out;
}

function cloneSnapshot(snap: AgentComponent): AgentComponent {
  return {
    ...snap,
    actions: [...snap.actions],
    ...(snap.items ? { items: snap.items.map((item) => ({ ...item })) } : {}),
    ...(snap.text ? { text: [...snap.text] } : {}),
  };
}

function resolveRevealerLive(
  target: string | PrimitiveInstance | undefined,
  revealerId?: string,
  revealerRef?: string
): RegistryEntry | undefined {
  if (target && typeof target === "object" && "id" in target) {
    const byInst = entriesById.get(target.id);
    if (byInst && !isHidden(byInst)) return byInst;
  }
  if (revealerId) {
    const byId = entriesById.get(revealerId);
    if (byId && !isHidden(byId)) return byId;
  }
  if (revealerRef) {
    const byRef = entriesByRef.get(revealerRef);
    if (byRef && !isHidden(byRef)) return byRef;
  }
  if (typeof target === "string") {
    const byRef = entriesByRef.get(target);
    if (byRef && !isHidden(byRef)) return byRef;
    const byId = entriesById.get(target);
    if (byId && !isHidden(byId)) return byId;
    const needle = target.trim().toLowerCase();
    for (const entry of entriesByRef.values()) {
      if (isHidden(entry)) continue;
      const label = readLabel(entry);
      if (label && label.trim().toLowerCase() === needle) {
        return entry;
      }
    }
  }
  return undefined;
}

function revealerExists(link: ResolvedRevealLink): boolean {
  if (resolveRevealerLive(link.revealerTarget, link.revealerId, link.revealerRef)) {
    return true;
  }
  if (link.revealerRef && offPageByRef.has(link.revealerRef)) {
    return true;
  }
  for (const off of offPageByRef.values()) {
    if (link.revealerId && off.id === link.revealerId) return true;
    if (
      link.revealerTarget &&
      (off.ref === link.revealerTarget ||
        off.id === link.revealerTarget ||
        off.label?.trim().toLowerCase() === link.revealerTarget.trim().toLowerCase())
    ) {
      return true;
    }
  }
  return false;
}

function snapshotRevealChain(scope: AgentScopeMeta): ResolvedRevealLink[] {
  const bindings = normalizeRevealList(scope);
  return bindings.map((binding) => {
    const live = resolveRevealerLive(binding.revealer);
    if (live) {
      return {
        revealerRef: live.ref,
        revealerId: live.id,
        revealerTarget:
          typeof binding.revealer === "string" ? binding.revealer : undefined,
        value: binding.value,
        action: binding.action,
      };
    }
    if (typeof binding.revealer === "object") {
      return {
        revealerId: binding.revealer.id,
        value: binding.value,
        action: binding.action,
      };
    }
    return {
      revealerTarget: binding.revealer,
      value: binding.value,
      action: binding.action,
    };
  });
}

function sameRevealLink(a: ResolvedRevealLink, b: ResolvedRevealLink): boolean {
  if (!sameValue(a.value, b.value)) return false;
  if (a.revealerRef && b.revealerRef) return a.revealerRef === b.revealerRef;
  if (a.revealerId && b.revealerId) return a.revealerId === b.revealerId;
  if (a.revealerTarget && b.revealerTarget) {
    return (
      a.revealerTarget.trim().toLowerCase() ===
      b.revealerTarget.trim().toLowerCase()
    );
  }
  return false;
}

function sameRevealChain(
  a: readonly ResolvedRevealLink[],
  b: readonly ResolvedRevealLink[]
): boolean {
  if (a.length === 0 || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (!sameRevealLink(a[i], b[i])) return false;
  }
  return true;
}

function findMatchingOffPage(
  component: string,
  id: string,
  explicitId: boolean,
  label: string | undefined,
  section: string | undefined,
  revealChain: readonly ResolvedRevealLink[]
): OffPageEntry | undefined {
  if (revealChain.length === 0 || offPageByRef.size === 0) return undefined;

  for (const off of offPageByRef.values()) {
    if (off.component !== component) continue;
    if (!sameRevealChain(off.revealChain, revealChain)) continue;
    if (explicitId || off.explicitId) {
      if (explicitId && off.explicitId && off.id === id) {
        return off;
      }
      continue;
    }
    if ((off.label ?? "") === (label ?? "") && (off.section ?? "") === (section ?? "")) {
      return off;
    }
  }
  return undefined;
}

function reconcileOffPageOnMount(entry: RegistryEntry) {
  const revealChain = snapshotRevealChain(entry.scope);
  if (revealChain.length === 0) return;

  const matched = findMatchingOffPage(
    entry.component,
    entry.id,
    entry.explicitId,
    readLabel(entry),
    entry.scope.section,
    revealChain
  );
  if (!matched) return;

  offPageByRef.delete(matched.ref);
  if (matched.ref !== entry.ref && !entriesByRef.has(matched.ref)) {
    entriesByRef.delete(entry.ref);
    entry.ref = matched.ref;
    entriesByRef.set(entry.ref, entry);
  }
}

function purgeOffPageDependingOn(
  revealerId: string,
  revealerRef: string,
  revealerLabel?: string
) {
  const labelNeedle = revealerLabel?.trim().toLowerCase();
  const toPurge: OffPageEntry[] = [];
  for (const off of offPageByRef.values()) {
    const depends = off.revealChain.some((link) => {
      if (link.revealerId && link.revealerId === revealerId) return true;
      if (link.revealerRef && link.revealerRef === revealerRef) return true;
      if (link.revealerTarget) {
        if (link.revealerTarget === revealerId || link.revealerTarget === revealerRef) {
          return true;
        }
        if (labelNeedle && link.revealerTarget.trim().toLowerCase() === labelNeedle) {
          return true;
        }
      }
      return false;
    });
    if (depends) {
      toPurge.push(off);
    }
  }
  for (const off of toPurge) {
    offPageByRef.delete(off.ref);
    purgeOffPageDependingOn(off.id, off.ref, off.label);
  }
}

function handleEntryUnmount(entry: RegistryEntry) {
  const currentById = entriesById.get(entry.id);
  if (currentById === entry) {
    entriesById.delete(entry.id);
  }
  const currentByRef = entriesByRef.get(entry.ref);
  if (currentByRef === entry) {
    entriesByRef.delete(entry.ref);
  }
  lastCommitById.delete(entry.id);
  lastExternalChangeById.delete(entry.id);

  if (activeTsxBatchCount > 0) {
    try {
      if (isSecret(entry)) {
        activeBatchUnmountedSecretRefs.add(entry.ref);
      }
    } catch {
      activeBatchUnmountedSecretRefs.add(entry.ref);
    }
    try {
      if (isHidden(entry)) {
        activeBatchUnmountedHiddenRefs.add(entry.ref);
      }
    } catch {
      activeBatchUnmountedHiddenRefs.add(entry.ref);
    }
  }
  const label = readLabel(entry);
  const revealChain = snapshotRevealChain(entry.scope);
  const immediateRevealer =
    revealChain.length > 0 ? revealChain[revealChain.length - 1] : undefined;

  if (!isHidden(entry) && immediateRevealer && revealerExists(immediateRevealer)) {
    const snap = serializeEntry(entry);
    snap.offPage = true;
    // Omit physical `testId` while retained off-page so `nsh test --attach` is never
    // handed a selector for an unmounted element; reclaimed automatically on remount.
    delete snap.testId;
    const rawItems = readItems(entry);
    offPageByRef.set(entry.ref, {
      ref: entry.ref,
      id: entry.id,
      explicitId: entry.explicitId,
      component: entry.component,
      label,
      section: entry.scope.section,
      row: entry.scope.row,
      secret: isSecret(entry),
      closed: Boolean(entry.external?.closed ?? entry.instance?.agent?.closed),
      confirm: entry.scope.confirm,
      disabled: isDisabled(entry),
      items: rawItems ? rawItems.map((item) => ({ ...item })) : undefined,
      revealChain,
      snapshot: snap,
    });
    return;
  }

  // Revealer itself tore down (not retained offPage) — cascade-purge dependent offPage stubs.
  purgeOffPageDependingOn(entry.id, entry.ref, label);
}

export function captureScopeFor(
  target: object,
  extra?: AgentScopeMeta
): AgentScopeMeta {
  const inherited = activeScopeReader ? activeScopeReader() : {};
  const merged = mergeScopeMeta(inherited, extra);
  scopeByInstance.set(target, merged);

  const maybeId = (target as { id?: unknown }).id;
  if (typeof maybeId === "string") {
    const existing = entriesById.get(maybeId);
    if (existing && existing.instance === target) {
      existing.scope = merged;
      reconcileOffPageOnMount(existing);
    }
  }
  return merged;
}

let nextWriteToken = 1;
let activeInvokeWriteToken: number | undefined;
let activeBatchCollector: ObservedChange[] | undefined;
const deferredObserverQueue: ObservedChange[] = [];
let deferredObserverDepth = 0;
let drainingDeferredObservers = false;
const deferredObserverPreSecrets = new Set<string>();
let deliveringToObservers = 0;
const activeSettleCollectors: Array<{
  collector: ObservedChange[];
  writeToken: number;
}> = [];
let executionTurnTail: Promise<void> = Promise.resolve();

/**
 * Strictly serializes ALL TSX invoke+settle execution turns (including any nested
 * `actBatch()` started synchronously from inside a non-async action handler, which
 * returns a Promise and runs cleanly on the very next turn once the outer settle finishes)
 * so two settle windows NEVER overlap and every microtask event attributes unambiguously.
 */
async function withExecutionTurn<T>(fn: () => Promise<T>): Promise<T> {
  const prev = executionTurnTail;
  let release!: () => void;
  executionTurnTail = new Promise<void>((resolve) => {
    release = resolve;
  });
  await prev;
  try {
    return await fn();
  } finally {
    release();
  }
}

function cloneObservedChange(change: ObservedChange): ObservedChange {
  let clonedVal: unknown;
  let clonedPrev: unknown;
  try {
    clonedVal = cloneStateValue(change.value);
  } catch {
    clonedVal = change.value;
  }
  try {
    clonedPrev = cloneStateValue(change.previous);
  } catch {
    clonedPrev = change.previous;
  }
  return {
    ...change,
    value: clonedVal,
    previous: clonedPrev,
  };
}

function deliverObservedChangeToSubscribers(
  change: ObservedChange,
  isolateErrors = false
) {
  if (observeSubscriptions.size === 0) return;
  // Isolate observer delivery from active batch capture / write tokens so writes
  // triggered synchronously by `observe()` subscribers are NEVER captured into or
  // reconciled as part of the original `actBatch()`.
  const savedCollector = activeBatchCollector;
  const savedToken = activeInvokeWriteToken;
  activeBatchCollector = undefined;
  activeInvokeWriteToken = undefined;
  deliveringToObservers++;
  try {
    for (const sub of [...observeSubscriptions]) {
      const opts = sub.options;
      if (opts) {
        if (opts.ref && change.ref !== opts.ref) continue;
        if (
          opts.component &&
          change.component.toLowerCase() !== opts.component.trim().toLowerCase()
        ) {
          continue;
        }
        if (
          opts.section &&
          !change.section?.toLowerCase().includes(opts.section.trim().toLowerCase())
        ) {
          continue;
        }
      }
      // Give each subscriber an independent cloned payload during deferred delivery so
      // in-place mutations by one subscriber cannot alter `actBatch().changes` or other listeners.
      const payload = isolateErrors ? cloneObservedChange(change) : change;
      if (isolateErrors) {
        try {
          sub.listener(payload);
        } catch {
          // Isolate throwing subscribers during deferred batch flush so a completed
          // mutation never fails or blocks subsequent subscribers.
        }
      } else {
        sub.listener(payload);
      }
    }
  } finally {
    deliveringToObservers = Math.max(0, deliveringToObservers - 1);
    activeBatchCollector = savedCollector;
    activeInvokeWriteToken = savedToken;
  }
}

function flushDeferredTsxObservers(
  queue: ObservedChange[],
  preSecretRefs?: ReadonlySet<string>
): void {
  if (drainingDeferredObservers || queue.length === 0) return;
  drainingDeferredObservers = true;
  try {
    // Drain FIFO so observer-triggered writes emitted while earlier queued events are
    // still pending are delivered strictly AFTER those earlier events (never out-of-order).
    while (queue.length > 0) {
      let ev = queue.shift()!;
      const live = entriesByRef.get(ev.ref);
      let hiddenNow = activeBatchUnmountedHiddenRefs.has(ev.ref);
      if (!hiddenNow && live) {
        try {
          hiddenNow = isHidden(live);
        } catch {
          hiddenNow = true;
        }
      }
      if (hiddenNow) continue;
      let secretNow =
        Boolean(preSecretRefs?.has(ev.ref)) ||
        activeBatchUnmountedSecretRefs.has(ev.ref) ||
        Boolean(offPageByRef.get(ev.ref)?.secret);
      if (!secretNow && live) {
        try {
          secretNow = isSecret(live);
        } catch {
          secretNow = true;
        }
      }
      if (secretNow) {
        ev = { ...ev, value: REDACTED, previous: REDACTED };
      }
      deliverObservedChangeToSubscribers(ev, true);
    }
  } finally {
    drainingDeferredObservers = false;
  }
}

function dispatchObservedChange(change: ObservedChange) {
  // Stamp the entry's write token on writes from outside the currently settling agent
  // invocation (any active invocation stamps its own token; non-agent writes or writes
  // emitted synchronously from an `observe()` listener stamp a fresh token so they are
  // never attributed to the original action; uniquely attributable `source === "agent"`
  // events emitted during microtask settle adopt the settling invocation's write token).
  // Top-level independent batches are serialized by `withExecutionTurn`, so multiple
  // active settle collectors only occur when a handler synchronously starts a nested
  // `actBatch()`. Choosing the collector with the highest `writeToken` always selects
  // the innermost nested invocation regardless of settle-entry push order.
  const settleTarget =
    deliveringToObservers === 0 &&
    !activeBatchCollector &&
    activeSettleCollectors.length > 0 &&
    change.source === "agent"
      ? activeSettleCollectors.reduce((innermost, candidate) =>
          candidate.writeToken > innermost.writeToken ? candidate : innermost
        )
      : undefined;
  const entry = entriesByRef.get(change.ref);
  if (entry) {
    if (deliveringToObservers > 0) {
      if (!entry.externalWriteTokenByKey) {
        entry.externalWriteTokenByKey = new Map();
      }
      entry.externalWriteTokenByKey.set(change.key, ++nextWriteToken);
    } else if (activeInvokeWriteToken !== undefined) {
      entry.lastWriteToken = activeInvokeWriteToken;
    } else if (settleTarget) {
      entry.lastWriteToken = settleTarget.writeToken;
    } else if (change.source !== "agent") {
      if (!entry.externalWriteTokenByKey) {
        entry.externalWriteTokenByKey = new Map();
      }
      entry.externalWriteTokenByKey.set(change.key, ++nextWriteToken);
    }
  }
  // Capture an independent snapshot into any active batch collector / shared FIFO
  // deferred observer queue BEFORE invoking public observers so in-place mutations or
  // observer writes cannot alter `actBatch().changes` or deferred subscriber payloads.
  const targetCollector =
    deliveringToObservers === 0
      ? (activeBatchCollector ?? settleTarget?.collector)
      : undefined;
  const deferToQueue = deliveringToObservers === 0 && deferredObserverDepth > 0;
  if (targetCollector) {
    targetCollector.push(cloneObservedChange(change));
  }
  // Defer observer delivery while any `actBatch` execution turn is active OR while the
  // deferred observer queue is draining so silent subscriber writes never leak into batch
  // diffs AND observer-triggered changes always drain strictly after earlier queued events.
  if (deferToQueue || drainingDeferredObservers) {
    deferredObserverQueue.push(cloneObservedChange(change));
    return;
  }
  deliverObservedChangeToSubscribers(change, false);
}

export function ensureRegistryInstalled() {
  if (installed) return;
  installed = true;

  watchers.add = (instance) => {
    const scope = scopeByInstance.get(instance) ?? captureScopeFor(instance);
    const revealChain = snapshotRevealChain(scope);
    const opts = instance.options() as Record<string, unknown>;
    const initialLabel =
      (typeof opts.accessibilityLabel === "string" && opts.accessibilityLabel) ||
      (typeof opts.label === "string" && opts.label) ||
      instance.agent?.label?.(opts, instance.store.get()) ||
      undefined;

    const matchedOffPage = findMatchingOffPage(
      instance.name,
      instance.id,
      false,
      initialLabel,
      scope.section,
      revealChain
    );

    const ref =
      matchedOffPage && !entriesByRef.has(matchedOffPage.ref)
        ? matchedOffPage.ref
        : `c${nextRefNum++}`;
    if (matchedOffPage) {
      offPageByRef.delete(matchedOffPage.ref);
    }

    const entry: RegistryEntry = {
      ref,
      id: instance.id,
      explicitId: false,
      component: instance.name,
      scope,
      instance,
      lastWriteToken: 0,
    };
    entriesById.set(instance.id, entry);
    entriesByRef.set(ref, entry);

    return () => {
      handleEntryUnmount(entry);
    };
  };

  watchers.change = (
    id: string,
    key: string,
    value: unknown,
    details: ChangeDetails,
    previous: unknown
  ) => {
    const entry = entriesById.get(id);
    if (!entry || isHidden(entry)) return;
    const secret = isSecret(entry);
    const change: ObservedChange = {
      ref: entry.ref,
      component: entry.component,
      id: entry.id,
      label: readLabel(entry),
      section: entry.scope.section,
      key,
      value: redactValue(value, secret),
      previous: redactValue(previous, secret),
      reason: details.reason,
      source: details.source,
    };
    dispatchObservedChange(change);
  };

  watchers.commit = (id: string) => {
    lastCommitById.set(id, ++commitSeq);
  };

  watchEarlier();
}

export function registerExternal(target: ExternalAgentTarget): () => void {
  ensureRegistryInstalled();
  const extraReveal: AgentRevealBinding | undefined =
    target.revealBy !== undefined
      ? {
          revealer: target.revealBy,
          value: target.revealValue,
          ...(target.revealAction ? { action: target.revealAction } : {}),
        }
      : undefined;

  const scope = captureScopeFor(target, {
    secret: target.secret,
    hidden: target.hidden,
    confirm: target.confirm,
    row: target.row,
    ...(extraReveal ? { reveal: extraReveal } : {}),
  });

  const revealChain = snapshotRevealChain(scope);
  const explicitId = Boolean(target.explicitId);
  const label = target.label?.();
  const matchedOffPage = findMatchingOffPage(
    target.component,
    target.id,
    explicitId,
    label,
    scope.section,
    revealChain
  );

  const ref =
    matchedOffPage && !entriesByRef.has(matchedOffPage.ref)
      ? matchedOffPage.ref
      : `c${nextRefNum++}`;
  if (matchedOffPage) {
    offPageByRef.delete(matchedOffPage.ref);
  }

  const entry: RegistryEntry = {
    ref,
    id: target.id,
    explicitId,
    component: target.component,
    scope,
    external: target,
    lastWriteToken: 0,
  };
  if (explicitId) {
    const prev = entriesById.get(target.id);
    if (prev && entriesByRef.get(prev.ref) === prev) {
      // Record outgoing entry's secret/hidden state before replacing it during an active
      // batch so batch scrub and deferred observer delivery respect its visibility/secrecy.
      if (activeTsxBatchCount > 0) {
        try {
          if (isSecret(prev)) {
            activeBatchUnmountedSecretRefs.add(prev.ref);
          }
        } catch {
          activeBatchUnmountedSecretRefs.add(prev.ref);
        }
        try {
          if (isHidden(prev)) {
            activeBatchUnmountedHiddenRefs.add(prev.ref);
          }
        } catch {
          activeBatchUnmountedHiddenRefs.add(prev.ref);
        }
      }
      entriesByRef.delete(prev.ref);
    }
  }
  entriesById.set(target.id, entry);
  entriesByRef.set(ref, entry);

  return () => {
    handleEntryUnmount(entry);
  };
}

function defaultActionsForComponent(component: string): string[] {
  switch (component.trim().toLowerCase()) {
    case "button":
    case "action":
    case "link":
      return ["click"];
    case "switch":
    case "checkbox":
    case "toggle":
      return ["setChecked", "toggle"];
    case "tabs":
    case "select":
    case "radio":
    case "segmented":
      return ["setValue"];
    case "input":
    case "textarea":
    case "search":
      return ["setValue", "clear"];
    case "combobox":
      return ["setQuery", "select", "clear"];
    case "disclosure":
    case "dialog":
    case "sheet":
    case "popover":
      return ["setOpen", "open", "close", "toggle"];
    default:
      return ["setValue", "click"];
  }
}

export function declareOffPage(descriptor: OffPageDescriptor): () => void {
  ensureRegistryInstalled();
  const inherited = activeScopeReader ? activeScopeReader() : {};
  const extraReveal: AgentRevealBinding | undefined =
    descriptor.revealBy !== undefined
      ? {
          revealer: descriptor.revealBy,
          value: descriptor.revealValue,
          ...(descriptor.revealAction ? { action: descriptor.revealAction } : {}),
        }
      : undefined;
  let scope = mergeScopeMeta(inherited, descriptor.scope);
  scope = mergeScopeMeta(scope, {
    ...(descriptor.section !== undefined ? { section: descriptor.section } : {}),
    ...(descriptor.row !== undefined ? { row: descriptor.row } : {}),
    ...(descriptor.secret !== undefined ? { secret: descriptor.secret } : {}),
    ...(descriptor.confirm !== undefined ? { confirm: descriptor.confirm } : {}),
    ...(extraReveal ? { reveal: extraReveal } : {}),
  });

  const revealChain = snapshotRevealChain(scope);
  const explicitId = Boolean(descriptor.id);
  const probeId = descriptor.id ?? "";

  if (explicitId) {
    const existingLive = entriesById.get(probeId);
    if (existingLive) {
      return () => {};
    }
  } else if (revealChain.length > 0) {
    for (const live of entriesByRef.values()) {
      if (
        !live.explicitId &&
        live.component === descriptor.component &&
        readLabel(live) === descriptor.label &&
        (live.scope.section ?? undefined) === (scope.section ?? undefined) &&
        sameRevealChain(snapshotRevealChain(live.scope), revealChain)
      ) {
        return () => {};
      }
    }
  }

  const matchedOff = findMatchingOffPage(
    descriptor.component,
    probeId,
    explicitId,
    descriptor.label,
    scope.section,
    revealChain
  );
  if (matchedOff) {
    return () => {};
  }

  const token = nextDeclToken++;
  const id = descriptor.id ?? `${descriptor.component}-offpage-${token}`;
  const ref = `c${nextRefNum++}`;
  const secret = Boolean(descriptor.secret ?? scope.secret);
  const items = descriptor.items && descriptor.items.length > 0
    ? descriptor.items.map((item) => ({ ...item }))
    : undefined;
  const actions =
    descriptor.actions && descriptor.actions.length > 0
      ? [...descriptor.actions]
      : defaultActionsForComponent(descriptor.component);

  const snapshot: AgentComponent = {
    ref,
    component: descriptor.component,
    ...(descriptor.label ? { label: descriptor.label } : {}),
    ...(scope.section ? { section: scope.section } : {}),
    ...(scope.row ? { row: scope.row } : {}),
    ...(scope.confirm ? { confirm: scope.confirm } : {}),
    offPage: true,
    ...(descriptor.reveals ? { reveals: true } : {}),
    ...(items
      ? {
          items: items.slice(0, MAX_SNAPSHOT_ITEMS),
          ...(items.length > MAX_SNAPSHOT_ITEMS
            ? { more: items.length - MAX_SNAPSHOT_ITEMS }
            : {}),
        }
      : {}),
    actions,
    ...(secret ? { value: REDACTED } : {}),
  };

  offPageByRef.set(ref, {
    declaredToken: token,
    ref,
    id,
    explicitId,
    component: descriptor.component,
    label: descriptor.label,
    section: scope.section,
    row: scope.row,
    secret,
    closed: Boolean(descriptor.closed),
    confirm: scope.confirm,
    disabled: false,
    items,
    revealChain,
    snapshot,
  });

  return () => {
    const current = offPageByRef.get(ref);
    if (current && current.declaredToken === token) {
      offPageByRef.delete(ref);
    }
  };
}

export function emitExternalChange(
  id: string,
  key: string,
  value: unknown,
  previous: unknown,
  reason = "change",
  source: ChangeSource = "pointer"
) {
  const entry = entriesById.get(id);
  if (!entry) return;
  lastExternalChangeById.set(id, ++externalChangeSeq);
  if (isHidden(entry)) return;
  const secret = isSecret(entry);
  const change: ObservedChange = {
    ref: entry.ref,
    component: entry.component,
    id: entry.id,
    label: readLabel(entry),
    section: entry.scope.section,
    key,
    value: redactValue(value, secret),
    previous: redactValue(previous, secret),
    reason,
    source,
  };
  dispatchObservedChange(change);
}

export function addObserveListener(
  listener: (change: ObservedChange) => void,
  options?: ObserveOptions
): () => void {
  ensureRegistryInstalled();
  const sub: ObserveSubscription = { listener, options };
  observeSubscriptions.add(sub);
  return () => {
    observeSubscriptions.delete(sub);
  };
}

type TargetMatch<T> =
  | { kind: "found"; value: T }
  | { kind: "ambiguous"; detail: string }
  | { kind: "not-found" };

function rowMatches(entryRow: string | undefined, rowFilter?: string): boolean {
  const filter = rowFilter?.trim();
  if (!filter) return true;
  return entryRow !== undefined && entryRow.trim().toLowerCase() === filter.toLowerCase();
}

function sectionMatchesExact(entrySection: string | undefined, secNeedle: string): boolean {
  return entrySection !== undefined && entrySection.trim().toLowerCase() === secNeedle;
}

function sectionMatchesFuzzy(entrySection: string | undefined, secNeedle: string): boolean {
  if (!entrySection) return false;
  const lower = entrySection.trim().toLowerCase();
  return lower === secNeedle || lower.endsWith(`> ${secNeedle}`) || lower.includes(secNeedle);
}

function formatAmbiguousCandidates(
  target: string,
  candidates: readonly { ref: string; section?: string; row?: string }[]
): string {
  const desc = candidates.map((c) => {
    const tags: string[] = [];
    if (c.section) tags.push(c.section);
    if (c.row) tags.push(`row=${c.row}`);
    return tags.length > 0 ? `${c.ref} (${tags.join(", ")})` : c.ref;
  });
  return `Multiple matches for "${target}": ${desc.join(", ")}`;
}

function splitSectionLabelTarget(target: string): { secNeedle: string; lblNeedle: string } | undefined {
  const sep = target.lastIndexOf(" > ");
  if (sep < 0) return undefined;
  const secNeedle = target.slice(0, sep).trim().toLowerCase();
  const lblNeedle = target.slice(sep + 3).trim().toLowerCase();
  if (!secNeedle || !lblNeedle) return undefined;
  return { secNeedle, lblNeedle };
}

function resolveLiveTarget(target: string, rowFilter?: string): TargetMatch<RegistryEntry> {
  // 1. Exact runtime `ref` match.
  const byRef = entriesByRef.get(target);
  if (byRef && !isHidden(byRef)) {
    return { kind: "found", value: byRef };
  }

  // 2. "Section > Label" path targeting.
  const path = splitSectionLabelTarget(target);
  if (path) {
    let matches: RegistryEntry[] = [];
    for (const entry of entriesByRef.values()) {
      if (isHidden(entry) || !rowMatches(entry.scope.row, rowFilter)) continue;
      const label = readLabel(entry);
      if (
        label &&
        label.trim().toLowerCase() === path.lblNeedle &&
        sectionMatchesExact(entry.scope.section, path.secNeedle)
      ) {
        matches.push(entry);
      }
    }
    if (matches.length === 0) {
      for (const entry of entriesByRef.values()) {
        if (isHidden(entry) || !rowMatches(entry.scope.row, rowFilter)) continue;
        const label = readLabel(entry);
        if (
          label &&
          label.trim().toLowerCase() === path.lblNeedle &&
          sectionMatchesFuzzy(entry.scope.section, path.secNeedle)
        ) {
          matches.push(entry);
        }
      }
    }
    if (matches.length === 1) {
      return { kind: "found", value: matches[0] };
    }
    if (matches.length > 1) {
      return {
        kind: "ambiguous",
        detail: formatAmbiguousCandidates(
          target,
          matches.map((e) => ({ ref: e.ref, section: e.scope.section, row: e.scope.row }))
        ),
      };
    }
  }

  // 3. Case-insensitive trimmed `label` match (with ambiguity check & optional row filter).
  const needle = target.trim().toLowerCase();
  const labelMatches: RegistryEntry[] = [];
  for (const entry of entriesByRef.values()) {
    if (isHidden(entry) || !rowMatches(entry.scope.row, rowFilter)) continue;
    const label = readLabel(entry);
    if (label && label.trim().toLowerCase() === needle) {
      labelMatches.push(entry);
    }
  }
  if (labelMatches.length === 1) {
    return { kind: "found", value: labelMatches[0] };
  }
  if (labelMatches.length > 1) {
    return {
      kind: "ambiguous",
      detail: formatAmbiguousCandidates(
        target,
        labelMatches.map((e) => ({ ref: e.ref, section: e.scope.section, row: e.scope.row }))
      ),
    };
  }

  // 4. Exact instance `id` fallback.
  const byId = entriesById.get(target);
  if (byId && !isHidden(byId) && rowMatches(byId.scope.row, rowFilter)) {
    return { kind: "found", value: byId };
  }

  return { kind: "not-found" };
}

function resolveOffPageTarget(target: string, rowFilter?: string): TargetMatch<OffPageEntry> {
  // 1. Exact runtime `ref` match.
  const byRef = offPageByRef.get(target);
  if (byRef) {
    return { kind: "found", value: byRef };
  }

  // 2. "Section > Label" path targeting.
  const path = splitSectionLabelTarget(target);
  if (path) {
    let matches: OffPageEntry[] = [];
    for (const entry of offPageByRef.values()) {
      if (!rowMatches(entry.row, rowFilter)) continue;
      if (
        entry.label &&
        entry.label.trim().toLowerCase() === path.lblNeedle &&
        sectionMatchesExact(entry.section, path.secNeedle)
      ) {
        matches.push(entry);
      }
    }
    if (matches.length === 0) {
      for (const entry of offPageByRef.values()) {
        if (!rowMatches(entry.row, rowFilter)) continue;
        if (
          entry.label &&
          entry.label.trim().toLowerCase() === path.lblNeedle &&
          sectionMatchesFuzzy(entry.section, path.secNeedle)
        ) {
          matches.push(entry);
        }
      }
    }
    if (matches.length === 1) {
      return { kind: "found", value: matches[0] };
    }
    if (matches.length > 1) {
      return {
        kind: "ambiguous",
        detail: formatAmbiguousCandidates(
          target,
          matches.map((e) => ({ ref: e.ref, section: e.section, row: e.row }))
        ),
      };
    }
  }

  // 3. Case-insensitive trimmed `label` match.
  const needle = target.trim().toLowerCase();
  const labelMatches: OffPageEntry[] = [];
  for (const entry of offPageByRef.values()) {
    if (!rowMatches(entry.row, rowFilter)) continue;
    if (entry.label && entry.label.trim().toLowerCase() === needle) {
      labelMatches.push(entry);
    }
  }
  if (labelMatches.length === 1) {
    return { kind: "found", value: labelMatches[0] };
  }
  if (labelMatches.length > 1) {
    return {
      kind: "ambiguous",
      detail: formatAmbiguousCandidates(
        target,
        labelMatches.map((e) => ({ ref: e.ref, section: e.section, row: e.row }))
      ),
    };
  }

  // 4. Exact instance `id` fallback.
  for (const entry of offPageByRef.values()) {
    if (entry.id === target && rowMatches(entry.row, rowFilter)) {
      return { kind: "found", value: entry };
    }
  }

  return { kind: "not-found" };
}

function evaluateExpectStep(
  step: AgentStep,
  targetComp?: AgentComponent
): AgentStepResult {
  const args = step.args ?? [];
  let pairs: [string, unknown][];
  if (
    args.length === 1 &&
    args[0] !== null &&
    typeof args[0] === "object" &&
    !Array.isArray(args[0]) &&
    Object.keys(args[0] as Record<string, unknown>).length > 0
  ) {
    pairs = Object.entries(args[0] as Record<string, unknown>);
  } else if (args.length === 2 && typeof args[0] === "string") {
    pairs = [[args[0], args[1]]];
  } else {
    return {
      ok: false,
      ref: step.ref,
      action: step.action,
      error: "invalid-expect-args",
      detail: "expect requires { key: expected } or [key, expected]",
    };
  }

  if (!targetComp) {
    if (pairs.length === 1 && pairs[0][0] === "visible" && pairs[0][1] === false) {
      return { ok: true, ref: step.ref, action: step.action };
    }
    return { ok: false, ref: step.ref, action: step.action, error: "not-found" };
  }

  for (const [key, expected] of pairs) {
    let actual: unknown;
    if (key === "visible") {
      actual = targetComp.offPage !== true;
    } else if (key === "disabled") {
      actual = targetComp.disabled ?? false;
    } else if (key === "pending") {
      actual = targetComp.pending ?? false;
    } else if (key === "offPage") {
      actual = targetComp.offPage === true;
    } else {
      actual = key in targetComp ? targetComp[key] : null;
    }
    if (!sameValue(actual, expected)) {
      return {
        ok: false,
        ref: targetComp.ref,
        action: step.action,
        error: "expectation-failed",
        detail: `Expected ${key}=${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`,
      };
    }
  }

  return { ok: true, ref: targetComp.ref, action: step.action };
}

async function settleTick(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  if (typeof setTimeout === "function") {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

interface VisibleInvokeSnapshot {
  entry: RegistryEntry;
  comp: AgentComponent;
  state: Record<string, unknown>;
  raw: Record<string, unknown>;
  secret: boolean;
}

function snapshotJsonNativeValue(
  value: unknown,
  seen: Set<object> = new Set()
): { ok: true; value: unknown } | { ok: false } {
  if (
    value === null ||
    typeof value === "boolean" ||
    typeof value === "string"
  ) {
    return { ok: true, value };
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? { ok: true, value } : { ok: false };
  }
  if (typeof value !== "object") {
    return { ok: false };
  }
  if (seen.has(value)) {
    return { ok: false };
  }
  seen.add(value);
  try {
    if (Array.isArray(value)) {
      const arr: unknown[] = [];
      for (let i = 0; i < value.length; i++) {
        if (!(i in value)) return { ok: false };
        const el = snapshotJsonNativeValue(value[i], seen);
        if (!el.ok) return { ok: false };
        arr.push(el.value);
      }
      return { ok: true, value: arr };
    }
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) {
      return { ok: false };
    }
    if (Object.getOwnPropertySymbols(value).length > 0) {
      return { ok: false };
    }
    if (typeof (value as { toJSON?: unknown }).toJSON === "function") {
      return { ok: false };
    }
    const rec = value as Record<string, unknown>;
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(rec)) {
      const child = snapshotJsonNativeValue(rec[key], seen);
      if (!child.ok) return { ok: false };
      // Define as an own data property so own keys named `"__proto__"` are copied
      // verbatim rather than invoking `Object.prototype.__proto__`'s setter.
      Object.defineProperty(out, key, {
        value: child.value,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }
    return { ok: true, value: out };
  } finally {
    seen.delete(value);
  }
}

function cloneStateValue(
  value: unknown,
  seen: Map<object, unknown> = new Map()
): unknown {
  if (value === null || typeof value !== "object") {
    return value;
  }
  if (value instanceof Date) {
    return new Date(value.getTime());
  }
  if (value instanceof RegExp) {
    return new RegExp(value.source, value.flags);
  }
  if (value instanceof ArrayBuffer) {
    return value.slice(0);
  }
  if (ArrayBuffer.isView(value)) {
    const buf = new ArrayBuffer(value.byteLength);
    new Uint8Array(buf).set(
      new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
    );
    const Ctor = value.constructor as new (b: ArrayBuffer) => ArrayBufferView;
    return new Ctor(buf);
  }
  if (seen.has(value)) {
    return seen.get(value);
  }
  if (value instanceof Map) {
    const out = new Map<unknown, unknown>();
    seen.set(value, out);
    for (const [k, v] of value.entries()) {
      out.set(cloneStateValue(k, seen), cloneStateValue(v, seen));
    }
    return out;
  }
  if (value instanceof Set) {
    const out = new Set<unknown>();
    seen.set(value, out);
    for (const v of value.values()) {
      out.add(cloneStateValue(v, seen));
    }
    return out;
  }
  if (typeof (value as { toJSON?: unknown }).toJSON === "function") {
    try {
      const jsonVal = (value as { toJSON: () => unknown }).toJSON();
      if (jsonVal === value) {
        return undefined;
      }
      return cloneStateValue(jsonVal, seen);
    } catch {
      return undefined;
    }
  }
  if (Array.isArray(value)) {
    const arr: unknown[] = [];
    seen.set(value, arr);
    for (let i = 0; i < value.length; i++) {
      arr.push(cloneStateValue(value[i], seen));
    }
    return arr;
  }
  const out: Record<string, unknown> = {};
  seen.set(value, out);
  for (const k of Object.keys(value as Record<string, unknown>)) {
    try {
      const v = (value as Record<string, unknown>)[k];
      Object.defineProperty(out, k, {
        value: cloneStateValue(v, seen),
        enumerable: true,
        writable: true,
        configurable: true,
      });
    } catch {
      // Skip properties with throwing getters instead of aborting dispatch or action batches.
    }
  }
  return out;
}

function extractDiffState(comp: AgentComponent): Record<string, unknown> {
  const state = cloneStateValue(
    extractRedactedState(comp) ?? {}
  ) as Record<string, unknown>;
  if (comp.text !== undefined) {
    state.text = cloneStateValue(comp.text);
  }
  return state;
}

function snapshotVisibleRedactedStates(): Map<string, VisibleInvokeSnapshot> {
  const out = new Map<string, VisibleInvokeSnapshot>();
  for (const entry of entriesByRef.values()) {
    try {
      if (isHidden(entry)) continue;
      const secret = isSecret(entry);
      const comp = serializeEntry(entry, false);
      const state = extractDiffState(comp);
      // Only clone public serialized keys from raw state (never touching private store fields
      // that aren't exposed in snapshots, and only needed when `secret` redacts `state`).
      const raw: Record<string, unknown> = {};
      if (secret) {
        const liveRaw = readRawState(entry);
        for (const key of Object.keys(state)) {
          if (key in liveRaw) {
            raw[key] = cloneStateValue(liveRaw[key]);
          }
        }
      }
      out.set(entry.ref, { entry, comp, state, raw, secret });
    } catch {
      // Isolate diff capture failures per control so a throwing unrelated sibling
      // state provider cannot abort a completed action batch.
    }
  }
  return out;
}

let activeTsxBatchCount = 0;
const activeBatchUnmountedSecretRefs = new Set<string>();
const activeBatchUnmountedHiddenRefs = new Set<string>();

function scrubTsxBatchSecrets(
  batchChanges: ObservedChange[],
  startIdx: number,
  preSecretRefs?: ReadonlySet<string>
): void {
  const secretRefs = new Set<string>(preSecretRefs ?? []);
  const hiddenRefs = new Set<string>(activeBatchUnmountedHiddenRefs);
  // Check visibility & secrecy across live entries, retained offPage entries,
  // and any newly masked controls that unmounted during an active batch.
  for (const entry of entriesByRef.values()) {
    try {
      if (isHidden(entry)) {
        hiddenRefs.add(entry.ref);
      }
    } catch {
      // Treat controls whose hidden predicate throws as hidden (fail-closed).
      hiddenRefs.add(entry.ref);
    }
    try {
      if (isSecret(entry)) {
        secretRefs.add(entry.ref);
      }
    } catch {
      // If reading a control's secrecy predicate throws during scrub, fail closed on it.
      secretRefs.add(entry.ref);
    }
  }
  for (const off of offPageByRef.values()) {
    if (off.secret) {
      secretRefs.add(off.ref);
    }
  }
  for (const ref of activeBatchUnmountedSecretRefs) {
    secretRefs.add(ref);
  }
  if (hiddenRefs.size === 0 && secretRefs.size === 0) return;
  for (let i = batchChanges.length - 1; i >= startIdx; i--) {
    const ref = batchChanges[i].ref;
    if (hiddenRefs.has(ref)) {
      batchChanges.splice(i, 1);
      continue;
    }
    if (secretRefs.has(ref)) {
      batchChanges[i] = {
        ...batchChanges[i],
        value: REDACTED,
        previous: REDACTED,
      };
    }
  }
}

function cloneSeenPairs(
  seen: Map<object, Set<object>>
): Map<object, Set<object>> {
  const copy = new Map<object, Set<object>>();
  for (const [k, v] of seen.entries()) {
    copy.set(k, new Set(v));
  }
  return copy;
}

function deepSameValue(
  a: unknown,
  b: unknown,
  seen: Map<object, Set<object>> = new Map()
): boolean {
  if (sameValue(a, b)) return true;
  if (
    a === null ||
    b === null ||
    typeof a !== "object" ||
    typeof b !== "object"
  ) {
    return false;
  }
  if (a instanceof Date || b instanceof Date) {
    return (
      a instanceof Date && b instanceof Date && sameValue(a.getTime(), b.getTime())
    );
  }
  if (a instanceof RegExp || b instanceof RegExp) {
    return (
      a instanceof RegExp &&
      b instanceof RegExp &&
      a.source === b.source &&
      a.flags === b.flags
    );
  }
  if (a instanceof ArrayBuffer || b instanceof ArrayBuffer) {
    if (!(a instanceof ArrayBuffer) || !(b instanceof ArrayBuffer)) {
      return false;
    }
    if (a.byteLength !== b.byteLength) return false;
    const av = new Uint8Array(a);
    const bv = new Uint8Array(b);
    for (let i = 0; i < av.length; i++) {
      if (av[i] !== bv[i]) return false;
    }
    return true;
  }
  if (ArrayBuffer.isView(a) || ArrayBuffer.isView(b)) {
    if (
      !ArrayBuffer.isView(a) ||
      !ArrayBuffer.isView(b) ||
      a.constructor !== b.constructor ||
      a.byteLength !== b.byteLength
    ) {
      return false;
    }
    const av = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
    const bv = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
    for (let i = 0; i < av.length; i++) {
      if (av[i] !== bv[i]) return false;
    }
    return true;
  }
  let paired = seen.get(a);
  if (paired?.has(b)) return true;
  if (!paired) {
    paired = new Set();
    seen.set(a, paired);
  }
  paired.add(b);
  if (a instanceof Map || b instanceof Map) {
    if (!(a instanceof Map) || !(b instanceof Map) || a.size !== b.size) {
      return false;
    }
    // Compare in JavaScript iteration order so insertion-order reorders emit diffs.
    const aEntries = [...a.entries()];
    const bEntries = [...b.entries()];
    for (let i = 0; i < aEntries.length; i++) {
      if (
        !deepSameValue(aEntries[i][0], bEntries[i][0], seen) ||
        !deepSameValue(aEntries[i][1], bEntries[i][1], seen)
      ) {
        return false;
      }
    }
    return true;
  }
  if (a instanceof Set || b instanceof Set) {
    if (!(a instanceof Set) || !(b instanceof Set) || a.size !== b.size) {
      return false;
    }
    // Compare in JavaScript iteration order so insertion-order reorders emit diffs.
    const aVals = [...a.values()];
    const bVals = [...b.values()];
    for (let i = 0; i < aVals.length; i++) {
      if (!deepSameValue(aVals[i], bVals[i], seen)) {
        return false;
      }
    }
    return true;
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) {
      return false;
    }
    for (let i = 0; i < a.length; i++) {
      if (!deepSameValue(a[i], b[i], seen)) return false;
    }
    return true;
  }
  const aRec = a as Record<string, unknown>;
  const bRec = b as Record<string, unknown>;
  const aKeys = Object.keys(aRec);
  const bKeys = Object.keys(bRec);
  if (aKeys.length !== bKeys.length) return false;
  for (const k of aKeys) {
    if (!Object.prototype.hasOwnProperty.call(bRec, k)) return false;
    if (!deepSameValue(aRec[k], bRec[k], seen)) return false;
  }
  return true;
}

function finalizeTsxInvokeChanges(
  beforeVisibleStates: Map<string, VisibleInvokeSnapshot>,
  invokeChangeStart: number,
  batchChanges: ObservedChange[],
  writeToken: number,
  reconcileReported = false
): Map<string, Set<string>> {
  const afterVisibleStates = snapshotVisibleRedactedStates();
  const observedPublicKeys = new Map<string, Set<string>>();
  for (const [ref, after] of afterVisibleStates) {
    observedPublicKeys.set(ref, new Set(Object.keys(after.state)));
  }
  const preSecretRefs = new Set<string>();
  for (const [ref, before] of beforeVisibleStates) {
    if (before.secret) preSecretRefs.add(ref);
  }
  scrubTsxBatchSecrets(batchChanges, invokeChangeStart, preSecretRefs);

  for (const [ref, after] of afterVisibleStates) {
    // Skip controls already claimed by a newer nested invocation so parent batches
    // never duplicate transitions already recorded by an inner `actBatch()`.
    if ((after.entry.lastWriteToken ?? 0) > writeToken) continue;
    const before = beforeVisibleStates.get(ref);
    if (!before) continue;
    const secretEvent = before.secret || after.secret;
    // Synthesize changes ONLY for keys present in the public serialized projection
    // (`before.state` / `after.state`), keeping private primitive store fields private.
    const keys = new Set([
      ...Object.keys(before.state),
      ...Object.keys(after.state),
    ]);
    let entryMutated = false;
    for (const key of keys) {
      if (RESERVED_COMPONENT_FIELDS.has(key) && key !== "text") continue;
      if ((after.entry.externalWriteTokenByKey?.get(key) ?? 0) > writeToken) {
        continue;
      }
      const rawPrev =
        key in before.raw
          ? before.raw[key]
          : key in before.state
            ? before.state[key]
            : null;
      const rawNext =
        key in after.raw
          ? after.raw[key]
          : key in after.state
            ? after.state[key]
            : null;
      const normalizeDiffEndpoint = (
        k: string,
        stateObj: Record<string, unknown>
      ): unknown => {
        if (k === "pending" || k === "disabled") {
          return stateObj[k] === true;
        }
        if (k === "error") {
          return typeof stateObj.error === "string" && stateObj.error.length > 0
            ? stateObj.error
            : null;
        }
        return k in stateObj && stateObj[k] !== undefined ? stateObj[k] : null;
      };
      const serPrev = normalizeDiffEndpoint(key, before.state);
      const serNext = normalizeDiffEndpoint(key, after.state);
      const nextVal = secretEvent ? REDACTED : serNext;
      let lastReported: ObservedChange | undefined;
      for (let i = batchChanges.length - 1; i >= invokeChangeStart; i--) {
        const c = batchChanges[i];
        if (c.ref === ref && c.key === key) {
          lastReported = c;
          break;
        }
      }
      if (lastReported) {
        // Defer reconciliation of explicitly emitted keys until after `settleTick()` on
        // successful calls, but reconcile immediately on failure (`reconcileReported = true`)
        // so rolled-back failed/canceled handlers report accurate final state.
        if (!reconcileReported || deepSameValue(lastReported.value, nextVal)) {
          continue;
        }
        entryMutated = true;
        const synthesized: ObservedChange = {
          ref,
          component: after.comp.component,
          id: after.entry.id,
          ...(after.comp.label ? { label: after.comp.label } : {}),
          ...(after.comp.section ? { section: after.comp.section } : {}),
          key,
          value: nextVal,
          previous: secretEvent
            ? REDACTED
            : lastReported.value === undefined
              ? null
              : cloneStateValue(lastReported.value),
          reason: "agent-action",
          source: "agent",
        };
        batchChanges.push(synthesized);
        if (deferredObserverDepth > 0) {
          deferredObserverQueue.push(cloneObservedChange(synthesized));
        }
      } else {
        const rawChangedForSecret =
          secretEvent && !deepSameValue(rawPrev ?? null, rawNext ?? null);
        if (deepSameValue(serPrev, serNext) && !rawChangedForSecret) continue;
        entryMutated = true;
        const prevVal = secretEvent ? REDACTED : serPrev;
        const synthesized: ObservedChange = {
          ref,
          component: after.comp.component,
          id: after.entry.id,
          ...(after.comp.label ? { label: after.comp.label } : {}),
          ...(after.comp.section ? { section: after.comp.section } : {}),
          key,
          value: nextVal,
          previous: prevVal,
          reason: "agent-action",
          source: "agent",
        };
        batchChanges.push(synthesized);
        if (deferredObserverDepth > 0) {
          deferredObserverQueue.push(cloneObservedChange(synthesized));
        }
      }
    }
    if (entryMutated && (after.entry.lastWriteToken ?? 0) < writeToken) {
      after.entry.lastWriteToken = writeToken;
    }
  }
  return observedPublicKeys;
}

function reconcileSettledEntryChanges(
  entry: RegistryEntry,
  beforeVisibleStates: Map<string, VisibleInvokeSnapshot>,
  myWriteToken: number,
  invokeChangeStart: number,
  batchChanges: ObservedChange[],
  observedPublicKeys?: ReadonlyMap<string, ReadonlySet<string>>
): void {
  if (
    entry.lastWriteToken !== myWriteToken ||
    entriesById.get(entry.id) !== entry
  ) {
    return;
  }
  const beforeTarget = beforeVisibleStates.get(entry.ref);
  if (!beforeTarget) {
    return;
  }
  try {
    if (isHidden(entry)) {
      return;
    }
    const afterRaw = readRawState(entry);
    const afterSecret = isSecret(entry);
    const afterComp = serializeEntry(entry, false);
    const afterState = extractDiffState(afterComp);
    const secretEvent = beforeTarget.secret || afterSecret;
    if (secretEvent) {
      for (let i = invokeChangeStart; i < batchChanges.length; i++) {
        if (batchChanges[i].ref === entry.ref) {
          batchChanges[i] = {
            ...batchChanges[i],
            value: REDACTED,
            previous: REDACTED,
          };
        }
      }
    }
    const keys = new Set([
      ...Object.keys(beforeTarget.state),
      ...Object.keys(afterState),
    ]);
    // Include any public snapshot key observed in the intermediate post-invoke snapshot
    // (e.g. transient `pending: true` or temporary `value` that cleared during settle),
    // without inventing removals for custom event-only keys not backed by snapshots.
    const observedForRef = observedPublicKeys?.get(entry.ref);
    if (observedForRef) {
      for (let i = invokeChangeStart; i < batchChanges.length; i++) {
        const ev = batchChanges[i];
        if (ev.ref === entry.ref && observedForRef.has(ev.key)) {
          keys.add(ev.key);
        }
      }
    }
    for (const key of keys) {
      if (RESERVED_COMPONENT_FIELDS.has(key) && key !== "text") continue;
      if ((entry.externalWriteTokenByKey?.get(key) ?? 0) > myWriteToken) {
        continue;
      }
      const rawPrev =
        key in beforeTarget.raw
          ? beforeTarget.raw[key]
          : key in beforeTarget.state
            ? beforeTarget.state[key]
            : null;
      const rawNext =
        key in afterRaw
          ? afterRaw[key]
          : key in afterState
            ? afterState[key]
            : null;
      const normalizeDiffEndpoint = (
        k: string,
        stateObj: Record<string, unknown>
      ): unknown => {
        if (k === "pending" || k === "disabled") {
          return stateObj[k] === true;
        }
        if (k === "error") {
          return typeof stateObj.error === "string" && stateObj.error.length > 0
            ? stateObj.error
            : null;
        }
        return k in stateObj && stateObj[k] !== undefined
          ? cloneStateValue(stateObj[k])
          : null;
      };
      const serPrev = normalizeDiffEndpoint(key, beforeTarget.state);
      const serNext = normalizeDiffEndpoint(key, afterState);
      const nextVal = secretEvent ? REDACTED : serNext;
      let lastReported: ObservedChange | undefined;
      for (let i = batchChanges.length - 1; i >= invokeChangeStart; i--) {
        const c = batchChanges[i];
        if (c.ref === entry.ref && c.key === key) {
          lastReported = c;
          break;
        }
      }
      if (lastReported) {
        if (deepSameValue(lastReported.value, nextVal)) {
          continue;
        }
        const reconciled: ObservedChange = {
          ref: entry.ref,
          component: afterComp.component,
          id: entry.id,
          ...(afterComp.label ? { label: afterComp.label } : {}),
          ...(afterComp.section ? { section: afterComp.section } : {}),
          key,
          value: nextVal,
          previous: secretEvent
            ? REDACTED
            : lastReported.value === undefined
              ? null
              : cloneStateValue(lastReported.value),
          reason: "agent-action",
          source: "agent",
        };
        batchChanges.push(reconciled);
        if (deferredObserverDepth > 0) {
          deferredObserverQueue.push(cloneObservedChange(reconciled));
        }
      } else {
        const rawChangedForSecret =
          secretEvent && !deepSameValue(rawPrev ?? null, rawNext ?? null);
        if (deepSameValue(serPrev, serNext) && !rawChangedForSecret) {
          continue;
        }
        const prevVal = secretEvent ? REDACTED : cloneStateValue(serPrev);
        const reconciled: ObservedChange = {
          ref: entry.ref,
          component: afterComp.component,
          id: entry.id,
          ...(afterComp.label ? { label: afterComp.label } : {}),
          ...(afterComp.section ? { section: afterComp.section } : {}),
          key,
          value: nextVal,
          previous: prevVal,
          reason: "agent-action",
          source: "agent",
        };
        batchChanges.push(reconciled);
        if (deferredObserverDepth > 0) {
          deferredObserverQueue.push(cloneObservedChange(reconciled));
        }
      }
    }
  } catch {
    // Isolate per-control state/item provider failures during post-settle reconciliation
    // so an unrelated throwing sibling cannot reject a completed action batch.
  }
}

async function expandRevealChain(
  chain: readonly ResolvedRevealLink[],
  options: AgentActOptions,
  batchChanges?: ObservedChange[]
): Promise<boolean> {
  for (const link of chain) {
    const revealer = resolveRevealerLive(
      link.revealerTarget,
      link.revealerId,
      link.revealerRef
    );
    if (!revealer || isDisabled(revealer)) {
      return false;
    }

    const revealAction =
      link.action ?? (typeof link.value === "boolean" ? "setOpen" : "setValue");
    const available = listActions(revealer);
    const currentState = readRawState(revealer);
    let resolved = resolveActionSynonym(
      revealAction,
      [link.value],
      available,
      currentState
    );
    if (!resolved) {
      return false;
    }
    const revClosed = Boolean(
      revealer.external?.closed ?? revealer.instance?.agent?.closed
    );
    const revItems = readItems(revealer);
    if (
      validateClosedItem(revClosed, revItems, resolved.action, resolved.args)
    ) {
      return false;
    }
    if (
      revClosed &&
      (resolved.action === "setValue" || resolved.action === "select")
    ) {
      const canonical = resolveClosedItemValue(revItems, resolved.args[0]);
      if (canonical !== undefined) {
        resolved = { action: resolved.action, args: [canonical, ...resolved.args.slice(1)] };
      }
    }

    const stateKey =
      resolved.action === "setOpen"
        ? "open"
        : resolved.action === "setValue"
          ? "value"
          : undefined;
    const alreadyRevealed =
      stateKey !== undefined &&
      stateKey in currentState &&
      sameValue(currentState[stateKey], resolved.args[0]);

    if (!alreadyRevealed) {
      // Authorize EVERY automatic reveal mutation independently:
      // - Confirm-gated revealers NEVER auto-expand silently.
      // - Any host `allow` policy MUST explicitly allow the revealer's own action
      //   (child credentials never bypass revealer policy).
      const revConfirm = revealer.scope.confirm;
      if (revConfirm) {
        return false;
      }
      if (options.allow) {
        const revReq: AgentActionRequest = {
          ref: revealer.ref,
          component: revealer.component,
          label: readLabel(revealer),
          section: revealer.scope.section,
          action: resolved.action,
          args: resolved.args,
          confirm: revConfirm,
        };
        const decision = await options.allow(revReq);
        if (decision !== true) {
          return false;
        }
        // Revalidate the revealer after awaiting async `allow` so an unmounted,
        // hidden, disabled, or confirm-gated revealer is never invoked post-await.
        if (
          entriesById.get(revealer.id) !== revealer ||
          isHidden(revealer) ||
          isDisabled(revealer) ||
          revealer.scope.confirm
        ) {
          return false;
        }
        const freshActions = listActions(revealer);
        const freshState = readRawState(revealer);
        let freshResolved = resolveActionSynonym(
          revealAction,
          [link.value],
          freshActions,
          freshState
        );
        if (!freshResolved) {
          return false;
        }
        const freshItems = readItems(revealer);
        if (
          validateClosedItem(
            revClosed,
            freshItems,
            freshResolved.action,
            freshResolved.args
          )
        ) {
          return false;
        }
        if (
          revClosed &&
          (freshResolved.action === "setValue" ||
            freshResolved.action === "select")
        ) {
          const canonical = resolveClosedItemValue(
            freshItems,
            freshResolved.args[0]
          );
          if (canonical !== undefined) {
            freshResolved = {
              action: freshResolved.action,
              args: [canonical, ...freshResolved.args.slice(1)],
            };
          }
        }
        if (
          freshResolved.action !== resolved.action ||
          !deepSameValue(freshResolved.args, resolved.args)
        ) {
          return false;
        }
        resolved = freshResolved;
      }
      let authorizedRevAction = resolved.action;
      let authorizedRevArgs = [...resolved.args];
      let reauthorizedRev = false;
      while (true) {
        const turnOutcome = await withExecutionTurn(
          async (): Promise<
            | { kind: "done"; ok: boolean }
            | { kind: "reauth"; req: AgentActionRequest }
          > => {
            // Revalidate revealer & resolve fresh args once this execution turn starts so
            // concurrent batches never invoke an unmounted, hidden, disabled, confirm-gated,
            // or policy-drifted revealer.
            if (
              entriesById.get(revealer.id) !== revealer ||
              isHidden(revealer) ||
              isDisabled(revealer) ||
              revealer.scope.confirm
            ) {
              return { kind: "done", ok: false };
            }
            const turnActions = listActions(revealer);
            const turnState = readRawState(revealer);
            let turnResolved = resolveActionSynonym(
              revealAction,
              [link.value],
              turnActions,
              turnState
            );
            if (!turnResolved) {
              return { kind: "done", ok: false };
            }
            const turnClosed = Boolean(
              revealer.external?.closed ?? revealer.instance?.agent?.closed
            );
            const turnItems = readItems(revealer);
            if (
              validateClosedItem(
                turnClosed,
                turnItems,
                turnResolved.action,
                turnResolved.args
              )
            ) {
              return { kind: "done", ok: false };
            }
            if (
              turnClosed &&
              (turnResolved.action === "setValue" ||
                turnResolved.action === "select")
            ) {
              const canonical = resolveClosedItemValue(
                turnItems,
                turnResolved.args[0]
              );
              if (canonical !== undefined) {
                turnResolved = {
                  action: turnResolved.action,
                  args: [canonical, ...turnResolved.args.slice(1)],
                };
              }
            }
            const turnStateKey =
              turnResolved.action === "setOpen"
                ? "open"
                : turnResolved.action === "setValue"
                  ? "value"
                  : undefined;
            if (
              turnStateKey !== undefined &&
              turnStateKey in turnState &&
              sameValue(turnState[turnStateKey], turnResolved.args[0])
            ) {
              return { kind: "done", ok: true };
            }
            // If `allow` authorized a specific action/args and the resolved revealer
            // invocation changed before this turn started, release the turn and reauthorize
            // outside `withExecutionTurn` (preventing deadlock if `allow` awaits `act()`).
            if (
              options.allow &&
              (turnResolved.action !== authorizedRevAction ||
                !deepSameValue(turnResolved.args, authorizedRevArgs))
            ) {
              if (reauthorizedRev) {
                return { kind: "done", ok: false };
              }
              return {
                kind: "reauth",
                req: {
                  ref: revealer.ref,
                  component: revealer.component,
                  label: readLabel(revealer),
                  section: revealer.scope.section,
                  action: turnResolved.action,
                  args: [...turnResolved.args],
                  confirm: revealer.scope.confirm,
                },
              };
            }

            let ok = true;
            const revealWriteToken = ++nextWriteToken;
            const revealBefore = batchChanges
              ? snapshotVisibleRedactedStates()
              : undefined;
            const revealChangeStart = batchChanges ? batchChanges.length : 0;
            if (batchChanges) {
              deferredObserverDepth++;
              if (revealBefore) {
                for (const [ref, snap] of revealBefore) {
                  if (snap.secret) deferredObserverPreSecrets.add(ref);
                }
              }
            }
            try {
              const prevCollector = activeBatchCollector;
              activeBatchCollector = batchChanges;
              const prevToken = activeInvokeWriteToken;
              activeInvokeWriteToken = revealWriteToken;
              revealer.lastWriteToken = revealWriteToken;
              try {
                withSource("agent", () => {
                  try {
                    if (revealer.external) {
                      const fn = revealer.external.actions[turnResolved.action];
                      if (fn(...turnResolved.args) === false) ok = false;
                    } else if (revealer.instance) {
                      const api = revealer.instance.api as Record<
                        string,
                        (...a: any[]) => unknown
                      >;
                      if (
                        api[turnResolved.action](...turnResolved.args) === false
                      )
                        ok = false;
                    }
                  } catch {
                    ok = false;
                  }
                });
              } finally {
                activeInvokeWriteToken = prevToken;
                activeBatchCollector = prevCollector;
              }
              let revealObservedPublicKeys: Map<string, Set<string>> | undefined;
              if (batchChanges && revealBefore) {
                revealObservedPublicKeys = finalizeTsxInvokeChanges(
                  revealBefore,
                  revealChangeStart,
                  batchChanges,
                  revealWriteToken,
                  !ok
                );
              }
              if (!ok) return { kind: "done", ok: false };
              if (batchChanges) {
                const settleEntry = {
                  collector: batchChanges,
                  writeToken: revealWriteToken,
                };
                activeSettleCollectors.push(settleEntry);
                try {
                  await settleTick();
                } finally {
                  const idx = activeSettleCollectors.lastIndexOf(settleEntry);
                  if (idx >= 0) activeSettleCollectors.splice(idx, 1);
                }
              } else {
                await settleTick();
              }
              if (batchChanges && revealBefore) {
                const reconciledRefs = new Set<string>([revealer.ref]);
                reconcileSettledEntryChanges(
                  revealer,
                  revealBefore,
                  revealWriteToken,
                  revealChangeStart,
                  batchChanges,
                  revealObservedPublicKeys
                );
                for (let i = revealChangeStart; i < batchChanges.length; i++) {
                  const sibRef = batchChanges[i].ref;
                  if (reconciledRefs.has(sibRef)) continue;
                  reconciledRefs.add(sibRef);
                  const sibEntry = entriesByRef.get(sibRef);
                  if (sibEntry) {
                    reconcileSettledEntryChanges(
                      sibEntry,
                      revealBefore,
                      revealWriteToken,
                      revealChangeStart,
                      batchChanges,
                      revealObservedPublicKeys
                    );
                  }
                }
                const revealSecrets = new Set<string>();
                for (const [ref, snap] of revealBefore) {
                  if (snap.secret) revealSecrets.add(ref);
                }
                scrubTsxBatchSecrets(
                  batchChanges,
                  revealChangeStart,
                  revealSecrets
                );
              }
              return { kind: "done", ok: true };
            } finally {
              if (batchChanges) {
                deferredObserverDepth = Math.max(0, deferredObserverDepth - 1);
                if (deferredObserverDepth === 0) {
                  const preSecrets = new Set(deferredObserverPreSecrets);
                  deferredObserverPreSecrets.clear();
                  flushDeferredTsxObservers(deferredObserverQueue, preSecrets);
                }
              }
            }
          }
        );
        if (turnOutcome.kind === "done") {
          if (!turnOutcome.ok) return false;
          break;
        }
        // Reauthorize outside `withExecutionTurn`, then loop to reacquire the turn and
        // revalidate mounted/visible/enabled/closed/canonical args before invoking.
        const reDecision = await options.allow!(turnOutcome.req);
        if (reDecision !== true) {
          return false;
        }
        authorizedRevAction = turnOutcome.req.action;
        authorizedRevArgs = [...turnOutcome.req.args];
        reauthorizedRev = true;
      }
    }
  }
  return true;
}

interface MutationCheck {
  verifiable: boolean;
  key?: string;
  isIdempotent: boolean;
  expectCleared?: boolean;
}

function inferStateMutation(
  resolvedAction: string,
  finalArgs: readonly unknown[],
  beforeState: Record<string, unknown>,
  entry: RegistryEntry
): MutationCheck {
  const setMatch = /^set([A-Z].*)$/.exec(resolvedAction);
  if (setMatch) {
    const key = setMatch[1][0].toLowerCase() + setMatch[1].slice(1);
    const isTracked =
      key in beforeState ||
      Boolean(entry.instance?.controlledKeys.includes(key));
    if (isTracked) {
      return {
        verifiable: true,
        key,
        isIdempotent:
          key in beforeState && sameValue(beforeState[key], finalArgs[0]),
      };
    }
  }

  if (resolvedAction === "select" && "value" in beforeState) {
    return {
      verifiable: true,
      key: "value",
      isIdempotent: sameValue(beforeState.value, finalArgs[0]),
    };
  }

  if (
    resolvedAction === "clearSelection" &&
    ("value" in beforeState ||
      Boolean(entry.instance?.controlledKeys.includes("value")))
  ) {
    const cur = beforeState.value;
    return {
      verifiable: true,
      key: "value",
      isIdempotent: cur === null || cur === undefined,
      expectCleared: true,
    };
  }

  if ((resolvedAction === "open" || resolvedAction === "show") && "open" in beforeState) {
    return {
      verifiable: true,
      key: "open",
      isIdempotent: beforeState.open === true,
    };
  }

  if ((resolvedAction === "close" || resolvedAction === "hide") && "open" in beforeState) {
    return {
      verifiable: true,
      key: "open",
      isIdempotent: beforeState.open === false,
    };
  }

  if (resolvedAction === "toggle") {
    const key =
      "open" in beforeState
        ? "open"
        : "checked" in beforeState
          ? "checked"
          : "pressed" in beforeState
            ? "pressed"
            : undefined;
    if (key) {
      return { verifiable: true, key, isIdempotent: false };
    }
  }

  if (resolvedAction === "clear") {
    const key =
      "value" in beforeState
        ? "value"
        : "query" in beforeState
          ? "query"
          : "values" in beforeState
            ? "values"
            : undefined;
    if (key) {
      const cur = beforeState[key];
      const isIdempotent =
        cur === "" ||
        cur === null ||
        (Array.isArray(cur) && cur.length === 0);
      return { verifiable: true, key, isIdempotent };
    }
  }

  if (resolvedAction === "reorder" && "order" in beforeState) {
    return {
      verifiable: true,
      key: "order",
      isIdempotent: sameValue(beforeState.order, finalArgs[0]),
    };
  }

  if (
    (resolvedAction === "move" ||
      resolvedAction === "moveUp" ||
      resolvedAction === "moveDown") &&
    Array.isArray(beforeState.order)
  ) {
    const order = beforeState.order as unknown[];
    const idx = order.indexOf(finalArgs[0]);
    const isIdempotent =
      (resolvedAction === "move" && idx >= 0 && idx === finalArgs[1]) ||
      (resolvedAction === "moveUp" && idx === 0) ||
      (resolvedAction === "moveDown" && idx === order.length - 1);
    return { verifiable: true, key: "order", isIdempotent };
  }

  return { verifiable: false, isIdempotent: false };
}

export type ConfirmRequestHook = (
  action: AgentActionRequest,
  confirmToken: string
) => void;

export type HostApprovalHook = (
  approvalId: string,
  action: AgentActionRequest
) => void;

export type ApprovalStatus = "pending" | "approved" | "denied";

export interface PendingApprovalInfo {
  id: string;
  request: AgentActionRequest;
  expiresAtSecs: number;
  status: ApprovalStatus;
}

export interface AgentSnapshotOptions {
  section?: string;
  includeOffPage?: boolean;
  /** Maximum top-level components to return (default `100`; `0` means unlimited). */
  limit?: number;
}

export interface AgentQueryOptions {
  within?: string;
  text?: string;
  component?: string;
  section?: string;
  includeOffPage?: boolean;
  /** When `true`, invokes any host-registered read-only `onClosedProbe` hook to lazily declare cold-start `offPage` controls without mutating live UI state. */
  closed?: boolean;
}

export interface AgentQueryResult {
  components: AgentComponent[];
  items?: AgentItem[];
}

export interface AgentActOptions {
  allow?: AllowCallback;
  /** When `true`, continue executing remaining steps after a failure instead of fail-fast. */
  continueOnError?: boolean;
  /** Override registry-level stateless two-phase `confirmToken` mode for this batch. */
  twoPhaseConfirm?: boolean;
  /** Override `confirmToken` expiry TTL (ms) for minted tokens in this batch. */
  confirmTokenTtlMs?: number;
  /** Optional confirmation request hook invoked when minting a `confirmToken`. */
  onConfirmRequest?: ConfirmRequestHook;
  /** Optional host approval hook invoked when an out-of-band `approvalId` is created. */
  onHostApprovalRequest?: HostApprovalHook;
}

export interface Agent {
  snapshot(options?: AgentSnapshotOptions): AgentComponent[];
  snapshotPage(options?: AgentSnapshotOptions): SnapshotPageResult;
  query(options?: AgentQueryOptions): AgentQueryResult;
  declareOffPage(descriptor: OffPageDescriptor): () => void;
  act(
    steps: AgentStep[],
    options?: AgentActOptions
  ): Promise<AgentStepResult[]>;
  actBatch(
    steps: AgentStep[],
    options?: AgentActOptions
  ): Promise<AgentActBatchResult>;
  subscribe(
    listener: (change: ObservedChange) => void,
    options?: ObserveOptions
  ): () => void;
  setTwoPhaseConfirm(enabled: boolean, ttlMs?: number): void;
  onConfirmRequest(hook?: ConfirmRequestHook): void;
  onHostApprovalRequest(hook?: HostApprovalHook): void;
  onClosedProbe(hook?: () => void): void;
  approveRequest(approvalId: string): boolean;
  denyRequest(approvalId: string): boolean;
  pendingApprovals(): PendingApprovalInfo[];
}

function tokenErrorDetail(reason: ConfirmTokenError): string {
  switch (reason) {
    case "expired":
      return "Confirmation token expired";
    case "malformed":
      return "Malformed confirmation token";
    case "mismatch":
      return "Confirmation token does not match requested action or arguments";
    case "replayed":
      return "Confirmation token has already been used";
  }
}

interface HostApprovalRecord {
  info: PendingApprovalInfo;
  argsJson: string;
  originalArgsJson: string;
  row?: string;
}

// Shared across all `createAgent()` handles because they share the same target registry
// and process HMAC key (prevents cross-handle token replay).
const sharedConsumedConfirmNonces = new Map<string, number>();
const sharedHostApprovals = new Map<string, HostApprovalRecord>();

function deepCloneActionRequest(req: AgentActionRequest): {
  cloned: AgentActionRequest;
  argsJson: string;
  originalArgsJson: string;
} {
  const argsJson = canonicalJsonStringify(req.args ?? []);
  const originalArgsJson = JSON.stringify(req.args ?? []);
  const clonedArgs = JSON.parse(originalArgsJson) as unknown[];
  return {
    cloned: {
      ref: req.ref,
      component: req.component,
      ...(req.label !== undefined ? { label: req.label } : {}),
      ...(req.section !== undefined ? { section: req.section } : {}),
      action: req.action,
      args: clonedArgs,
      ...(req.confirm !== undefined ? { confirm: req.confirm } : {}),
    },
    argsJson,
    originalArgsJson,
  };
}

function pruneSharedExpiredApprovals(nowSecs: number): void {
  for (const [id, rec] of sharedHostApprovals) {
    if (rec.info.expiresAtSecs < nowSecs) sharedHostApprovals.delete(id);
  }
}

export function createAgentRegistryApi(): Agent {
  ensureRegistryInstalled();
  let twoPhaseConfirm = false;
  let confirmTokenTtlMs = DEFAULT_CONFIRM_TOKEN_TTL_MS;
  let confirmRequestHook: ConfirmRequestHook | undefined;
  let hostApprovalHook: HostApprovalHook | undefined;
  let closedProbeHook: (() => void) | undefined;

  function verifyAndConsumeConfirmToken(
    token: string,
    authReq: AgentActionRequest
  ): { ok: true } | { ok: false; reason: ConfirmTokenError } {
    const v = verifyConfirmToken(token, authReq);
    if (!v.ok) return v;
    const nowSecs = Math.floor(Date.now() / 1000);
    for (const [nonce, exp] of sharedConsumedConfirmNonces) {
      if (exp < nowSecs) sharedConsumedConfirmNonces.delete(nonce);
    }
    if (sharedConsumedConfirmNonces.has(v.nonce)) {
      return { ok: false, reason: "replayed" };
    }
    sharedConsumedConfirmNonces.set(v.nonce, v.expirySecs);
    return { ok: true };
  }

  async function executeStep(
    step: AgentStep,
    options: AgentActOptions,
    batchChanges?: ObservedChange[]
  ): Promise<AgentStepResult> {
    const rowFilter = step.row?.trim() ? step.row.trim() : undefined;
    const liveMatch = resolveLiveTarget(step.ref, rowFilter);
    if (liveMatch.kind === "ambiguous") {
      return {
        ok: false,
        ref: step.ref,
        action: step.action,
        error: "ambiguous",
        detail: liveMatch.detail,
      };
    }

    let liveEntry = liveMatch.kind === "found" ? liveMatch.value : undefined;
    let offPageEntry: OffPageEntry | undefined;
    if (!liveEntry) {
      const offMatch = resolveOffPageTarget(step.ref, rowFilter);
      if (offMatch.kind === "ambiguous") {
        return {
          ok: false,
          ref: step.ref,
          action: step.action,
          error: "ambiguous",
          detail: offMatch.detail,
        };
      }
      if (offMatch.kind === "found") {
        offPageEntry = offMatch.value;
      }
    }

    if (step.action === "expect") {
      const comp = liveEntry
        ? serializeEntry(liveEntry)
        : offPageEntry
          ? cloneSnapshot(offPageEntry.snapshot)
          : undefined;
      return evaluateExpectStep(step, comp);
    }

    if (!liveEntry && !offPageEntry) {
      return {
        ok: false,
        ref: step.ref,
        action: step.action,
        error: "not-found",
      };
    }

    const targetRef = liveEntry ? liveEntry.ref : offPageEntry!.ref;
    const targetComponent = liveEntry
      ? liveEntry.component
      : offPageEntry!.component;
    const targetLabel = liveEntry ? readLabel(liveEntry) : offPageEntry!.label;
    const targetSection = liveEntry
      ? liveEntry.scope.section
      : offPageEntry!.section;
    const targetRow = liveEntry ? liveEntry.scope.row : offPageEntry!.row;
    const targetConfirm = liveEntry
      ? liveEntry.scope.confirm
      : offPageEntry!.confirm;
    const targetDisabled = liveEntry
      ? isDisabled(liveEntry)
      : offPageEntry!.disabled;

    if (targetDisabled) {
      return {
        ok: false,
        ref: targetRef,
        action: step.action,
        error: "disabled",
      };
    }

    const rawArgs = step.args ?? [];
    const availableActions = liveEntry
      ? listActions(liveEntry)
      : offPageEntry!.snapshot.actions;
    const currentState = liveEntry
      ? readRawState(liveEntry)
      : (offPageEntry!.snapshot as Record<string, unknown>);

    let resolved = resolveActionSynonym(
      step.action,
      rawArgs,
      availableActions,
      currentState
    );
    if (!resolved) {
      return {
        ok: false,
        ref: targetRef,
        action: step.action,
        error: "unsupported-action",
      };
    }

    const targetItems = liveEntry ? readItems(liveEntry) : offPageEntry!.items;
    const targetClosed = liveEntry
      ? Boolean(liveEntry.external?.closed ?? liveEntry.instance?.agent?.closed)
      : offPageEntry!.closed;

    const closedErr = validateClosedItem(
      targetClosed,
      targetItems,
      resolved.action,
      resolved.args
    );
    if (closedErr) {
      return {
        ok: false,
        ref: targetRef,
        action: step.action,
        error: closedErr,
      };
    }

    const authArgs = [...resolved.args];
    if (
      targetClosed &&
      (resolved.action === "setValue" || resolved.action === "select")
    ) {
      const canonical = resolveClosedItemValue(targetItems, authArgs[0]);
      if (canonical !== undefined) {
        authArgs[0] = canonical;
      }
    }

    let activeAuthReq: AgentActionRequest = {
      ref: targetRef,
      component: targetComponent,
      label: targetLabel,
      section: targetSection,
      action: resolved.action,
      args: authArgs,
      confirm: targetConfirm,
    };
    let activeAuthRow = targetRow;
    // Build ONE immutable JSON-native request snapshot LAZILY only on guarded
    // confirmation/approval flows so unguarded in-process actions keep non-JSON
    // arguments (and properties with throwing getters) completely opaque.
    // `approvedArgsJson` uses canonical sorted-key JSON for credential signing & comparison,
    // while `approvedOriginalArgsJson` preserves the caller's original property order for
    // invoking the handler once approved.
    const snapshotGuardedRequest = (
      req: AgentActionRequest
    ):
      | {
          ok: true;
          argsJson: string;
          originalArgsJson: string;
          snapshotReq: AgentActionRequest;
        }
      | { ok: false } => {
      try {
        // Read every argument property ONCE into an immutable plain JSON-native snapshot,
        // then derive BOTH the canonical credential string AND the original-order payload
        // from that single snapshot so stateful getters cannot diverge across reads.
        const snap = snapshotJsonNativeValue(req.args);
        if (!snap.ok) return { ok: false };
        const argsJson = canonicalJsonStringify(snap.value);
        const originalArgsJson = JSON.stringify(snap.value);
        return {
          ok: true,
          argsJson,
          originalArgsJson,
          snapshotReq: {
            ...req,
            args: JSON.parse(originalArgsJson) as unknown[],
          },
        };
      } catch {
        return { ok: false };
      }
    };

    const effectiveTwoPhase = options.twoPhaseConfirm ?? twoPhaseConfirm;
    const effectiveTtl = options.confirmTokenTtlMs ?? confirmTokenTtlMs;
    const effectiveHook = options.onConfirmRequest ?? confirmRequestHook;
    const effectiveHostHook = options.onHostApprovalRequest ?? hostApprovalHook;

    const evaluateAllowPolicy = async (
      req: AgentActionRequest,
      row: string | undefined
    ): Promise<
      | {
          ok: true;
          approvalBound: boolean;
          approvedArgsJson?: string;
          approvedValidatedArgs?: unknown[];
        }
      | { ok: false; result: AgentStepResult }
    > => {
      const decision = await authorizeActionDecision(req, options.allow!);
      if (decision === "deny") {
        return {
          ok: false,
          result: {
            ok: false,
            ref: req.ref,
            action: step.action,
            error:
              req.confirm !== undefined ? "confirmation-denied" : "denied",
          },
        };
      }
      if (decision === "require-host-approval") {
        const guarded = snapshotGuardedRequest(req);
        if (!guarded.ok) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: "Host approval requires strictly JSON-native arguments",
            },
          };
        }
        const { argsJson, snapshotReq } = guarded;
        const nowSecs = Math.floor(Date.now() / 1000);
        pruneSharedExpiredApprovals(nowSecs);
        const prompt = snapshotReq.confirm ?? "Host approval required";
        if (step.approvalId !== undefined) {
          const rec = sharedHostApprovals.get(step.approvalId);
          if (!rec) {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "confirmation-denied",
                detail: "Approval request not found, expired, or already used",
              },
            };
          }
          if (
            rec.info.request.ref !== snapshotReq.ref ||
            rec.info.request.component !== snapshotReq.component ||
            rec.info.request.label !== snapshotReq.label ||
            rec.info.request.section !== snapshotReq.section ||
            rec.row !== row ||
            rec.info.request.action !== snapshotReq.action ||
            rec.argsJson !== argsJson ||
            rec.info.request.confirm !== snapshotReq.confirm
          ) {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "confirmation-denied",
                detail:
                  "Approval request does not match reviewed target, action, or arguments",
              },
            };
          }
          if (rec.info.status === "pending") {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "pending-approval",
                approvalId: step.approvalId,
                detail: prompt,
              },
            };
          }
          if (rec.info.status === "denied") {
            sharedHostApprovals.delete(step.approvalId);
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "confirmation-denied",
                detail: "Host denied approval",
              },
            };
          }
          sharedHostApprovals.delete(step.approvalId);
          return {
            ok: true,
            approvalBound: true,
            approvedArgsJson: argsJson,
            // Execute with the exact original-order argument snapshot stored when the
            // host approved the request (never letting a retry's property order diverge
            // from what the host approval hook reviewed).
            approvedValidatedArgs: JSON.parse(
              rec.originalArgsJson
            ) as unknown[],
          };
        }
        const MAX_PENDING_HOST_APPROVALS = 64;
        const MAX_APPROVAL_ARGS_BYTES = 64 * 1024;
        if (argsJson.length > MAX_APPROVAL_ARGS_BYTES) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: "Host approval request arguments exceed size limit",
            },
          };
        }
        for (const [existingId, rec] of sharedHostApprovals.entries()) {
          if (
            rec.info.status === "pending" &&
            rec.info.request.ref === snapshotReq.ref &&
            rec.info.request.component === snapshotReq.component &&
            rec.info.request.label === snapshotReq.label &&
            rec.info.request.section === snapshotReq.section &&
            rec.row === row &&
            rec.info.request.action === snapshotReq.action &&
            rec.argsJson === argsJson &&
            rec.info.request.confirm === snapshotReq.confirm
          ) {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "pending-approval",
                approvalId: existingId,
                detail: prompt,
              },
            };
          }
        }
        // Only active (`pending` / `approved`) entries consume approval prompt capacity;
        // prune denied records if total map size exceeds 2x the active cap.
        let activeApprovalCount = 0;
        for (const rec of sharedHostApprovals.values()) {
          if (rec.info.status !== "denied") activeApprovalCount++;
        }
        if (activeApprovalCount >= MAX_PENDING_HOST_APPROVALS) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: "Too many pending host approval requests",
            },
          };
        }
        if (sharedHostApprovals.size >= MAX_PENDING_HOST_APPROVALS * 2) {
          for (const [id, rec] of sharedHostApprovals.entries()) {
            if (rec.info.status === "denied") {
              sharedHostApprovals.delete(id);
            }
          }
        }
        let approvalId: string;
        try {
          approvalId = generateApprovalId();
        } catch (err) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: err instanceof Error ? err.message : String(err),
            },
          };
        }
        const ttlSecs = Math.max(1, Math.ceil(effectiveTtl / 1000));
        const {
          cloned,
          argsJson: storedArgsJson,
          originalArgsJson,
        } = deepCloneActionRequest(snapshotReq);
        sharedHostApprovals.set(approvalId, {
          info: {
            id: approvalId,
            request: cloned,
            expiresAtSecs: nowSecs + ttlSecs,
            status: "pending",
          },
          argsJson: storedArgsJson,
          originalArgsJson,
          row,
        });
        effectiveHostHook?.(approvalId, deepCloneActionRequest(cloned).cloned);
        return {
          ok: false,
          result: {
            ok: false,
            ref: req.ref,
            action: step.action,
            error: "pending-approval",
            approvalId,
            detail: prompt,
          },
        };
      }
      if (decision === "require-confirmation") {
        const guarded = snapshotGuardedRequest(req);
        if (!guarded.ok) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: "Confirmation requires strictly JSON-native arguments",
            },
          };
        }
        const { argsJson, originalArgsJson, snapshotReq } = guarded;
        if (step.confirmToken !== undefined) {
          let v: { ok: true } | { ok: false; reason: ConfirmTokenError };
          try {
            v = verifyAndConsumeConfirmToken(step.confirmToken, snapshotReq);
          } catch (err) {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "confirmation-denied",
                detail: err instanceof Error ? err.message : String(err),
              },
            };
          }
          if (!v.ok) {
            return {
              ok: false,
              result: {
                ok: false,
                ref: req.ref,
                action: step.action,
                error: "confirmation-denied",
                detail: tokenErrorDetail(v.reason),
              },
            };
          }
          return {
            ok: true,
            approvalBound: true,
            approvedArgsJson: argsJson,
            approvedValidatedArgs: JSON.parse(originalArgsJson) as unknown[],
          };
        }
        let token: string;
        try {
          token = mintConfirmToken(snapshotReq, effectiveTtl);
        } catch (err) {
          return {
            ok: false,
            result: {
              ok: false,
              ref: req.ref,
              action: step.action,
              error: "confirmation-denied",
              detail: err instanceof Error ? err.message : String(err),
            },
          };
        }
        effectiveHook?.(deepCloneActionRequest(snapshotReq).cloned, token);
        return {
          ok: false,
          result: {
            ok: false,
            ref: req.ref,
            action: step.action,
            error: "confirmation-required",
            confirmToken: token,
            detail: snapshotReq.confirm ?? "Confirmation required",
          },
        };
      }
      return { ok: true, approvalBound: false };
    };

    let approvalBound = false;
    let approvedArgsJson: string | undefined;
    let approvedValidatedArgs: unknown[] | undefined;
    if (options.allow) {
      const initialAuth = await evaluateAllowPolicy(
        activeAuthReq,
        activeAuthRow
      );
      if (!initialAuth.ok) {
        return initialAuth.result;
      }
      approvalBound = initialAuth.approvalBound;
      approvedArgsJson = initialAuth.approvedArgsJson;
      approvedValidatedArgs = initialAuth.approvedValidatedArgs;
    } else if (activeAuthReq.confirm !== undefined) {
      if (step.confirmToken !== undefined) {
        const guarded = snapshotGuardedRequest(activeAuthReq);
        if (!guarded.ok) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Confirmation requires strictly JSON-native arguments",
          };
        }
        let v: { ok: true } | { ok: false; reason: ConfirmTokenError };
        try {
          v = verifyAndConsumeConfirmToken(
            step.confirmToken,
            guarded.snapshotReq
          );
        } catch (err) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: err instanceof Error ? err.message : String(err),
          };
        }
        if (!v.ok) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: tokenErrorDetail(v.reason),
          };
        }
        approvalBound = true;
        approvedArgsJson = guarded.argsJson;
        approvedValidatedArgs = JSON.parse(
          guarded.originalArgsJson
        ) as unknown[];
      } else if (effectiveTwoPhase) {
        const guarded = snapshotGuardedRequest(activeAuthReq);
        if (!guarded.ok) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Confirmation requires strictly JSON-native arguments",
          };
        }
        let token: string;
        try {
          token = mintConfirmToken(guarded.snapshotReq, effectiveTtl);
        } catch (err) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: err instanceof Error ? err.message : String(err),
          };
        }
        effectiveHook?.(
          deepCloneActionRequest(guarded.snapshotReq).cloned,
          token
        );
        return {
          ok: false,
          ref: targetRef,
          action: step.action,
          error: "confirmation-required",
          confirmToken: token,
          detail: guarded.snapshotReq.confirm || "Confirmation required",
        };
      } else {
        return {
          ok: false,
          ref: targetRef,
          action: step.action,
          error: "confirmation-denied",
        };
      }
    }

    // Re-validate live target across async authorization to close TOCTOU races.
    if (liveEntry) {
      if (entriesById.get(liveEntry.id) !== liveEntry || isHidden(liveEntry)) {
        return {
          ok: false,
          ref: targetRef,
          action: step.action,
          error: "not-found",
        };
      }
      if (isDisabled(liveEntry)) {
        return {
          ok: false,
          ref: liveEntry.ref,
          action: step.action,
          error: "disabled",
        };
      }
      const freshActions = listActions(liveEntry);
      const freshState = readRawState(liveEntry);
      const freshResolved = resolveActionSynonym(
        step.action,
        rawArgs,
        freshActions,
        freshState
      );
      if (!freshResolved) {
        return {
          ok: false,
          ref: liveEntry.ref,
          action: step.action,
          error: "unsupported-action",
        };
      }
      const freshItems = readItems(liveEntry);
      const freshClosed = Boolean(
        liveEntry.external?.closed ?? liveEntry.instance?.agent?.closed
      );
      const freshClosedErr = validateClosedItem(
        freshClosed,
        freshItems,
        freshResolved.action,
        freshResolved.args
      );
      if (freshClosedErr) {
        return {
          ok: false,
          ref: liveEntry.ref,
          action: step.action,
          error: freshClosedErr,
        };
      }
      resolved = freshResolved;
    }

    // If target was offPage, expand its revealer chain outermost -> innermost.
    if (!liveEntry && offPageEntry) {
      const expanded = await expandRevealChain(
        offPageEntry.revealChain,
        options,
        batchChanges
      );
      if (!expanded) {
        return {
          ok: false,
          ref: offPageEntry.ref,
          action: step.action,
          error: "not-found",
        };
      }

      // Re-resolve live entry (reclaimed ref first, then identity fallback).
      liveEntry = entriesByRef.get(offPageEntry.ref);
      if (!liveEntry) {
        for (const candidate of entriesByRef.values()) {
          if (isHidden(candidate)) continue;
          if (candidate.component !== offPageEntry.component) continue;
          if (
            (readLabel(candidate) ?? "") === (offPageEntry.label ?? "") &&
            (candidate.scope.section ?? "") === (offPageEntry.section ?? "")
          ) {
            const candChain = snapshotRevealChain(candidate.scope);
            if (sameRevealChain(candChain, offPageEntry.revealChain)) {
              offPageByRef.delete(offPageEntry.ref);
              liveEntry = candidate;
              break;
            }
          }
        }
      }

      if (!liveEntry || isHidden(liveEntry)) {
        return {
          ok: false,
          ref: offPageEntry.ref,
          action: step.action,
          error: "not-found",
        };
      }

      if (isDisabled(liveEntry)) {
        return {
          ok: false,
          ref: liveEntry.ref,
          action: step.action,
          error: "disabled",
        };
      }

      // Re-resolve against live state (e.g. `toggle` flips actual live state).
      const liveActions = listActions(liveEntry);
      const liveState = readRawState(liveEntry);
      resolved = resolveActionSynonym(
        step.action,
        rawArgs,
        liveActions,
        liveState
      );
      if (!resolved) {
        return {
          ok: false,
          ref: liveEntry.ref,
          action: step.action,
          error: "unsupported-action",
        };
      }
    }

    const entry = liveEntry!;
    let expectedAuthRef = activeAuthReq.ref;
    let expectedAuthComponent = activeAuthReq.component;
    let expectedAuthLabel = activeAuthReq.label;
    let expectedAuthSection = activeAuthReq.section;
    let expectedAuthRow = activeAuthRow;
    let expectedAuthAction = activeAuthReq.action;
    let expectedAuthArgs = [...activeAuthReq.args];
    let expectedAuthConfirm = activeAuthReq.confirm;
    let reauthorizedStep = false;

    while (true) {
      const turnOutcome = await withExecutionTurn(
        async (): Promise<
          | { kind: "result"; result: AgentStepResult }
          | { kind: "reauth"; req: AgentActionRequest; row?: string }
        > => {
          // Revalidate mounted/visible/disabled/action/args/closed/approval at the exact start
          // of this execution turn so actions queued behind another settling batch NEVER invoke
          // unmounted targets or stale state-dependent synonyms (like concurrent `toggle` calls),
          // and `beforeState` is always captured immediately before invocation.
          if (entriesById.get(entry.id) !== entry || isHidden(entry)) {
            return {
              kind: "result",
              result: {
                ok: false,
                ref: entry.ref,
                action: step.action,
                error: "not-found",
              },
            };
          }
          if (isDisabled(entry)) {
            return {
              kind: "result",
              result: {
                ok: false,
                ref: entry.ref,
                action: step.action,
                error: "disabled",
              },
            };
          }
          const turnActions = listActions(entry);
          const beforeState = readRawState(entry);
          const turnResolved = resolveActionSynonym(
            step.action,
            rawArgs,
            turnActions,
            beforeState
          );
          if (!turnResolved) {
            return {
              kind: "result",
              result: {
                ok: false,
                ref: entry.ref,
                action: step.action,
                error: "unsupported-action",
              },
            };
          }
          const liveItems = readItems(entry);
          const liveClosed = Boolean(
            entry.external?.closed ?? entry.instance?.agent?.closed
          );
          const finalArgs = [...turnResolved.args];
          const liveClosedErr = validateClosedItem(
            liveClosed,
            liveItems,
            turnResolved.action,
            finalArgs
          );
          if (liveClosedErr) {
            return {
              kind: "result",
              result: {
                ok: false,
                ref: entry.ref,
                action: step.action,
                error: liveClosedErr,
              },
            };
          }
          if (
            liveClosed &&
            (turnResolved.action === "setValue" ||
              turnResolved.action === "select")
          ) {
            const canonical = resolveClosedItemValue(liveItems, finalArgs[0]);
            if (canonical !== undefined) {
              finalArgs[0] = canonical;
            }
          }

          // Ensure post-reveal / post-async / post-queue live resolution still matches approval
          // (and fail closed if the target gained a new `confirm` requirement while queued).
          if (approvalBound) {
            let finalArgsJson: string | undefined;
            try {
              const finalSnap = snapshotJsonNativeValue(finalArgs);
              if (finalSnap.ok) {
                finalArgsJson = canonicalJsonStringify(finalSnap.value);
              }
            } catch {
              finalArgsJson = undefined;
            }
            if (
              entry.ref !== activeAuthReq.ref ||
              entry.component !== activeAuthReq.component ||
              readLabel(entry) !== activeAuthReq.label ||
              entry.scope.section !== activeAuthReq.section ||
              entry.scope.row !== activeAuthRow ||
              turnResolved.action !== activeAuthReq.action ||
              approvedArgsJson === undefined ||
              finalArgsJson !== approvedArgsJson ||
              entry.scope.confirm !== activeAuthReq.confirm
            ) {
              return {
                kind: "result",
                result: {
                  ok: false,
                  ref: entry.ref,
                  action: step.action,
                  error: "confirmation-denied",
                  detail:
                    "Live control state changed after approval; fresh confirmation required",
                },
              };
            }
            if (approvedValidatedArgs !== undefined) {
              finalArgs.splice(0, finalArgs.length, ...approvedValidatedArgs);
            }
          } else if (
            entry.scope.confirm &&
            entry.scope.confirm !== expectedAuthConfirm
          ) {
            return {
              kind: "result",
              result: {
                ok: false,
                ref: entry.ref,
                action: step.action,
                error: "confirmation-denied",
                detail:
                  "Control gained or changed confirmation requirement while queued; fresh confirmation required",
              },
            };
          } else if (
            options.allow &&
            (entry.ref !== expectedAuthRef ||
              entry.component !== expectedAuthComponent ||
              readLabel(entry) !== expectedAuthLabel ||
              entry.scope.section !== expectedAuthSection ||
              entry.scope.row !== expectedAuthRow ||
              turnResolved.action !== expectedAuthAction ||
              !deepSameValue(finalArgs, expectedAuthArgs) ||
              entry.scope.confirm !== expectedAuthConfirm)
          ) {
            // Release the execution turn BEFORE awaiting `options.allow(...)` so a policy
            // callback that awaits another `agent.act()` can never deadlock; once approved,
            // we reacquire the turn and revalidate mounted/closed/canonical args + baseline.
            if (reauthorizedStep) {
              return {
                kind: "result",
                result: {
                  ok: false,
                  ref: entry.ref,
                  action: step.action,
                  error: "confirmation-denied",
                  detail:
                    "Live control state changed during reauthorization; fresh confirmation required",
                },
              };
            }
            return {
              kind: "reauth",
              req: {
                ref: entry.ref,
                component: entry.component,
                label: readLabel(entry),
                section: entry.scope.section,
                action: turnResolved.action,
                args: [...finalArgs],
                confirm: entry.scope.confirm,
              },
              row: entry.scope.row,
            };
          }

          const beforeVersion = entry.instance?.store.version();
          const beforeCommit = lastCommitById.get(entry.id) ?? 0;
          const beforeExtChange = lastExternalChangeById.get(entry.id) ?? 0;
          const beforeVisibleStates = batchChanges
            ? snapshotVisibleRedactedStates()
            : undefined;
          const invokeChangeStart = batchChanges ? batchChanges.length : 0;
          const myWriteToken = ++nextWriteToken;
          entry.lastWriteToken = myWriteToken;
          const mutation = inferStateMutation(
            turnResolved.action,
            finalArgs,
            beforeState,
            entry
          );

          let ok = true;
          let error: string | undefined;
          let capturedStepState: Record<string, unknown> | undefined;
          if (batchChanges) {
            deferredObserverDepth++;
            if (beforeVisibleStates) {
              for (const [ref, snap] of beforeVisibleStates) {
                if (snap.secret) deferredObserverPreSecrets.add(ref);
              }
            }
          }

          try {
            // Capture strictly during the synchronous `withSource("agent", ...)` invocation window
            // while deferring public observer callbacks until after reconciliation so even silent
            // subscriber writes never leak into `actBatch().changes`.
            const prevBatchCollector = activeBatchCollector;
            activeBatchCollector = batchChanges;
            const prevActiveToken = activeInvokeWriteToken;
            activeInvokeWriteToken = myWriteToken;
            try {
              withSource("agent", () => {
                try {
                  if (entry.external) {
                    const fn = entry.external.actions[turnResolved.action];
                    const res = fn(...finalArgs);
                    if (res === false) {
                      ok = false;
                      error = "canceled";
                    }
                  } else if (entry.instance) {
                    const api = entry.instance.api as Record<
                      string,
                      (...a: any[]) => unknown
                    >;
                    const res = api[turnResolved.action](...finalArgs);
                    if (res === false) {
                      ok = false;
                      error = "canceled";
                    }
                  }
                } catch (err) {
                  ok = false;
                  error = err instanceof Error ? err.message : String(err);
                }
              });
            } finally {
              activeInvokeWriteToken = prevActiveToken;
              activeBatchCollector = prevBatchCollector;
            }

            // Diff synchronous invocation effects immediately (BEFORE async `settleTick` timers)
            // and scrub both endpoints of any event on controls that were secret before or after.
            let observedPublicKeys: Map<string, Set<string>> | undefined;
            if (batchChanges && beforeVisibleStates) {
              observedPublicKeys = finalizeTsxInvokeChanges(
                beforeVisibleStates,
                invokeChangeStart,
                batchChanges,
                myWriteToken,
                !ok
              );
            }

            if (ok) {
              const settleEntry = batchChanges
                ? { collector: batchChanges, writeToken: myWriteToken }
                : undefined;
              if (settleEntry) {
                activeSettleCollectors.push(settleEntry);
              }
              try {
                await settleTick();

                // Post-action settle & key-specific verification (with bounded async patience).
                if (
                  mutation.verifiable &&
                  (!mutation.isIdempotent || mutation.expectCleared)
                ) {
                  const checkTook = (): boolean => {
                    const stillMounted = entriesById.get(entry.id) === entry;
                    if (!stillMounted) return true;
                    const afterState = readRawState(entry);
                    if (mutation.expectCleared) {
                      const v = afterState.value;
                      return v === null || v === undefined;
                    }
                    const mutationKeyChanged = mutation.key
                      ? !sameSlotState(
                          beforeState[mutation.key],
                          afterState[mutation.key]
                        )
                      : !sameSlotState(beforeState, afterState);

                    if (entry.instance) {
                      const afterVersion = entry.instance.store.version();
                      const stateChanged = mutation.key
                        ? mutationKeyChanged
                        : afterVersion !== beforeVersion || mutationKeyChanged;
                      const isControlledKey = Boolean(
                        mutation.key &&
                          entry.instance.controlledKeys.includes(mutation.key) &&
                          (entry.instance.options() as Record<string, unknown>)[
                            mutation.key
                          ] !== undefined
                      );
                      const committed =
                        (lastCommitById.get(entry.id) ?? 0) !== beforeCommit;
                      return isControlledKey
                        ? stateChanged
                        : stateChanged || committed;
                    }

                    const extChanged =
                      (lastExternalChangeById.get(entry.id) ?? 0) !==
                      beforeExtChange;
                    return mutationKeyChanged || extChanged;
                  };

                  let took = checkTook();
                  const MAX_ASYNC_SETTLE_POLLS = 4;
                  for (
                    let attempt = 0;
                    !took && attempt < MAX_ASYNC_SETTLE_POLLS;
                    attempt++
                  ) {
                    if (typeof setTimeout === "function") {
                      await new Promise<void>((resolve) =>
                        setTimeout(resolve, 4)
                      );
                    } else {
                      await Promise.resolve();
                    }
                    took = checkTook();
                  }

                  if (!took) {
                    ok = false;
                    error = "did-not-take";
                  }
                }
              } finally {
                if (settleEntry) {
                  const idx = activeSettleCollectors.lastIndexOf(settleEntry);
                  if (idx >= 0) activeSettleCollectors.splice(idx, 1);
                }
              }

              // Re-scrub ALL captured refs after settle + verification (e.g. if settle masked a sibling).
              if (batchChanges && beforeVisibleStates) {
                const preSecrets = new Set<string>();
                for (const [ref, snap] of beforeVisibleStates) {
                  if (snap.secret) preSecrets.add(ref);
                }
                scrubTsxBatchSecrets(batchChanges, invokeChangeStart, preSecrets);
              }

              // Reconcile the target control AND any siblings that emitted changes during this
              // invocation (strictly gated by `lastWriteToken === myWriteToken` so unrelated later
              // edits are never attributed to this batch, and including `did-not-take` so settled
              // validation errors appear in `changes`).
              if (
                (ok || error === "did-not-take") &&
                batchChanges &&
                beforeVisibleStates
              ) {
                const reconciledRefs = new Set<string>([entry.ref]);
                reconcileSettledEntryChanges(
                  entry,
                  beforeVisibleStates,
                  myWriteToken,
                  invokeChangeStart,
                  batchChanges,
                  observedPublicKeys
                );
                for (let i = invokeChangeStart; i < batchChanges.length; i++) {
                  const sibRef = batchChanges[i].ref;
                  if (reconciledRefs.has(sibRef)) continue;
                  reconciledRefs.add(sibRef);
                  const sibEntry = entriesByRef.get(sibRef);
                  if (sibEntry) {
                    reconcileSettledEntryChanges(
                      sibEntry,
                      beforeVisibleStates,
                      myWriteToken,
                      invokeChangeStart,
                      batchChanges,
                      observedPublicKeys
                    );
                  }
                }
              }
            }
            // Capture the settled action state BEFORE flushing deferred public observers so
            // silent subscriber rewrites cannot diverge `results[i].state` from `changes`.
            if (ok && entriesById.get(entry.id) === entry && !isHidden(entry)) {
              const rawCaptured = extractRedactedState(
                serializeEntry(entry, false)
              );
              capturedStepState = rawCaptured
                ? (cloneStateValue(rawCaptured) as Record<string, unknown>)
                : undefined;
            }
          } finally {
            if (batchChanges) {
              deferredObserverDepth = Math.max(0, deferredObserverDepth - 1);
              if (deferredObserverDepth === 0) {
                const preSecrets = new Set(deferredObserverPreSecrets);
                deferredObserverPreSecrets.clear();
                flushDeferredTsxObservers(deferredObserverQueue, preSecrets);
              }
            }
          }

          let state = capturedStepState;
          if (state) {
            const liveNow = entriesById.get(entry.id) === entry;
            let hiddenNow = activeBatchUnmountedHiddenRefs.has(entry.ref);
            if (!hiddenNow && liveNow) {
              try {
                hiddenNow = isHidden(entry);
              } catch {
                hiddenNow = true;
              }
            }
            if (!liveNow || hiddenNow) {
              state = undefined;
            } else {
              let secretNow =
                activeBatchUnmountedSecretRefs.has(entry.ref) ||
                Boolean(offPageByRef.get(entry.ref)?.secret);
              if (!secretNow && liveNow) {
                try {
                  secretNow = isSecret(entry);
                } catch {
                  secretNow = true;
                }
              }
              if (secretNow) {
                for (const key of Object.keys(state)) {
                  if (REDACTED_FIELDS.has(key)) {
                    state[key] = REDACTED;
                  }
                }
              }
            }
          }

          return {
            kind: "result",
            result: {
              ok,
              ref: entry.ref,
              action: step.action,
              ...(error ? { error } : {}),
              ...(state ? { state } : {}),
            },
          };
        }
      );

      if (turnOutcome.kind === "result") {
        return turnOutcome.result;
      }

      // Run reauthorization strictly outside `withExecutionTurn` so nested/concurrent
      // `act()` calls inside `options.allow(...)` never deadlock; route through the same
      // full policy handler as initial authorization (supporting host approval and
      // two-phase confirmation tokens), then loop to reacquire the turn and revalidate.
      const reAuth = await evaluateAllowPolicy(
        turnOutcome.req,
        turnOutcome.row
      );
      if (!reAuth.ok) {
        return reAuth.result;
      }
      if (reAuth.approvalBound) {
        approvalBound = true;
        activeAuthReq = turnOutcome.req;
        activeAuthRow = turnOutcome.row;
        approvedArgsJson = reAuth.approvedArgsJson;
        approvedValidatedArgs = reAuth.approvedValidatedArgs;
      }
      expectedAuthRef = turnOutcome.req.ref;
      expectedAuthComponent = turnOutcome.req.component;
      expectedAuthLabel = turnOutcome.req.label;
      expectedAuthSection = turnOutcome.req.section;
      expectedAuthRow = turnOutcome.row;
      expectedAuthAction = turnOutcome.req.action;
      expectedAuthArgs = [...turnOutcome.req.args];
      expectedAuthConfirm = turnOutcome.req.confirm;
      reauthorizedStep = true;
    }
  }

  return {
    snapshotPage(options = {}) {
      const list: AgentComponent[] = [];
      const secNeedle = options.section?.toLowerCase();

      for (const entry of entriesByRef.values()) {
        if (isHidden(entry)) continue;
        if (secNeedle && !entry.scope.section?.toLowerCase().includes(secNeedle)) {
          continue;
        }
        list.push(serializeEntry(entry));
      }

      if (options.includeOffPage !== false) {
        for (const off of offPageByRef.values()) {
          if (secNeedle && !off.section?.toLowerCase().includes(secNeedle)) {
            continue;
          }
          list.push(cloneSnapshot(off.snapshot));
        }
      }

      const limit = options.limit ?? MAX_SNAPSHOT_COMPONENTS;
      if (limit > 0 && list.length > limit) {
        const more = list.length - limit;
        return {
          components: list.slice(0, limit),
          more,
        };
      }

      return { components: list };
    },

    snapshot(options = {}) {
      return this.snapshotPage(options).components;
    },

    query(options = {}) {
      if (options.closed === true) {
        closedProbeHook?.();
      }
      if (options.within) {
        const liveMatch = resolveLiveTarget(options.within);
        if (liveMatch.kind === "found") {
          const live = liveMatch.value;
          const items = readItems(live) ?? [];
          const needle = options.text?.trim().toLowerCase();
          const filtered = needle
            ? items.filter(
                (item) =>
                  item.label.toLowerCase().includes(needle) ||
                  item.value.toLowerCase().includes(needle)
              )
            : items;
          return {
            components: [serializeEntry(live)],
            items: filtered,
          };
        }

        if (options.includeOffPage !== false && liveMatch.kind === "not-found") {
          const offMatch = resolveOffPageTarget(options.within);
          if (offMatch.kind === "found") {
            const off = offMatch.value;
            const items = off.items ?? [];
            const needle = options.text?.trim().toLowerCase();
            const filtered = needle
              ? items.filter(
                  (item) =>
                    item.label.toLowerCase().includes(needle) ||
                    item.value.toLowerCase().includes(needle)
                )
              : items;
            return {
              components: [cloneSnapshot(off.snapshot)],
              items: filtered.map((item) => ({ ...item })),
            };
          }
        }

        return { components: [], items: [] };
      }

      const text = options.text?.trim().toLowerCase();
      const comp = options.component?.trim().toLowerCase();
      const sec = options.section?.trim().toLowerCase();

      const components = this.snapshotPage({
        includeOffPage: options.includeOffPage,
        limit: 0,
      }).components.filter((c) => {
        if (comp && c.component.toLowerCase() !== comp) return false;
        if (sec && !c.section?.toLowerCase().includes(sec)) return false;
        if (text) {
          const hay = [
            c.ref,
            c.component,
            c.label ?? "",
            c.section ?? "",
            ...(c.text ?? []),
          ]
            .join(" ")
            .toLowerCase();
          if (!hay.includes(text)) return false;
        }
        return true;
      });

      return { components };
    },

    async actBatch(steps, options = {}) {
      const initialRefs = new Set<string>(entriesByRef.keys());
      const results: AgentStepResult[] = [];
      const changes: ObservedChange[] = [];
      let stoppedAt: number | undefined;

      activeTsxBatchCount++;
      try {
        for (let idx = 0; idx < steps.length; idx++) {
          const res = await executeStep(steps[idx], options, changes);
          results.push(res);
          if (!res.ok && !options.continueOnError) {
            stoppedAt = idx;
            break;
          }
        }
        scrubTsxBatchSecrets(changes, 0);
      } finally {
        activeTsxBatchCount = Math.max(0, activeTsxBatchCount - 1);
        if (activeTsxBatchCount === 0) {
          activeBatchUnmountedSecretRefs.clear();
          activeBatchUnmountedHiddenRefs.clear();
        }
      }

      const appeared: string[] = [];
      for (const ref of entriesByRef.keys()) {
        if (!initialRefs.has(ref)) {
          appeared.push(ref);
        }
      }

      return {
        ok: results.every((r) => r.ok),
        ...(stoppedAt !== undefined ? { stoppedAt } : {}),
        appeared,
        ...(changes.length > 0 ? { changes } : {}),
        results,
      };
    },

    async act(steps, options = {}) {
      return (await this.actBatch(steps, options)).results;
    },

    subscribe(listener, options) {
      return addObserveListener(listener, options);
    },

    declareOffPage(descriptor) {
      return declareOffPage(descriptor);
    },

    setTwoPhaseConfirm(enabled, ttlMs) {
      twoPhaseConfirm = enabled;
      if (ttlMs !== undefined) {
        confirmTokenTtlMs = ttlMs;
      }
    },

    onConfirmRequest(hook) {
      confirmRequestHook = hook;
    },

    onHostApprovalRequest(hook) {
      hostApprovalHook = hook;
    },

    onClosedProbe(hook) {
      closedProbeHook = hook;
    },

    approveRequest(approvalId) {
      const nowSecs = Math.floor(Date.now() / 1000);
      pruneSharedExpiredApprovals(nowSecs);
      const rec = sharedHostApprovals.get(approvalId);
      if (!rec || rec.info.status !== "pending") return false;
      rec.info.status = "approved";
      return true;
    },

    denyRequest(approvalId) {
      const nowSecs = Math.floor(Date.now() / 1000);
      pruneSharedExpiredApprovals(nowSecs);
      const rec = sharedHostApprovals.get(approvalId);
      if (!rec || rec.info.status !== "pending") return false;
      rec.info.status = "denied";
      return true;
    },

    pendingApprovals() {
      const nowSecs = Math.floor(Date.now() / 1000);
      pruneSharedExpiredApprovals(nowSecs);
      const out: PendingApprovalInfo[] = [];
      for (const rec of sharedHostApprovals.values()) {
        if (rec.info.status === "pending") {
          out.push({
            ...rec.info,
            request: deepCloneActionRequest(rec.info.request).cloned,
          });
        }
      }
      return out;
    },
  };
}
