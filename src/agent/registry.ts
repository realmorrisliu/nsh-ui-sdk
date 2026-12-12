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
  changes: ObservedChange[];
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
    return Boolean(entry.external.disabled?.());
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
    if (entry.external.pending) {
      out.pending = Boolean(entry.external.pending());
    }
    if (entry.external.error) {
      const err = entry.external.error();
      out.error = typeof err === "string" && err.length > 0 ? err : null;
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

function serializeEntry(entry: RegistryEntry): AgentComponent {
  const secret = isSecret(entry);
  const label = readLabel(entry);
  const rawTestId = entry.external
    ? entry.external.testId
    : (entry.instance?.options() as Record<string, unknown> | undefined)
        ?.testID;
  const testId =
    typeof rawTestId === "string" && rawTestId.trim()
      ? rawTestId.trim()
      : undefined;
  const items = readItems(entry);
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
          if (typeof v === "string" && v.length > 0) {
            out.error = secret ? REDACTED : v;
          }
        } else if (k === "disabled") {
          if (v === true) out.disabled = true;
        } else if (!RESERVED_COMPONENT_FIELDS.has(k)) {
          out[k] = REDACTED_FIELDS.has(k) ? redactValue(v, secret) : v;
        }
      }
    }
    if (entry.external.disabled) {
      if (entry.external.disabled()) {
        out.disabled = true;
      } else {
        delete out.disabled;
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
      const err = entry.external.error();
      if (typeof err === "string" && err.length > 0) {
        out.error = secret ? REDACTED : err;
      } else {
        delete out.error;
      }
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
          if (typeof val === "string" && val.length > 0) {
            out.error = secret ? REDACTED : val;
          }
        } else if (key === "disabled") {
          if (val === true) out.disabled = true;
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

  const label = readLabel(entry);
  const revealChain = snapshotRevealChain(entry.scope);
  const immediateRevealer =
    revealChain.length > 0 ? revealChain[revealChain.length - 1] : undefined;

  // Never retain `secret` controls in `offPage` once they leave the page.
  if (
    !isHidden(entry) &&
    !isSecret(entry) &&
    immediateRevealer &&
    revealerExists(immediateRevealer)
  ) {
    const snap = serializeEntry(entry);
    snap.offPage = true;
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

let activeBatchCollector: ObservedChange[] | undefined;
let activeObserverWrittenKeys: Set<string> | undefined;
let deliveringToObservers = 0;
let batchExecutionTail: Promise<void> = Promise.resolve();

function createLinkedAbort(
  parent?: AbortSignal,
  timeoutMs?: number
): {
  signal: AbortSignal;
  timedOut: () => boolean;
  cleanup: () => void;
} {
  const ctrl = new AbortController();
  let didTimeout = false;
  const onParentAbort = () => {
    if (!ctrl.signal.aborted) ctrl.abort();
  };
  if (parent) {
    if (parent.aborted) {
      ctrl.abort();
    } else {
      parent.addEventListener("abort", onParentAbort, { once: true });
    }
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (
    timeoutMs !== undefined &&
    timeoutMs > 0 &&
    !ctrl.signal.aborted &&
    typeof setTimeout === "function"
  ) {
    timer = setTimeout(() => {
      didTimeout = true;
      if (!ctrl.signal.aborted) ctrl.abort();
    }, timeoutMs);
  }
  return {
    signal: ctrl.signal,
    timedOut: () => didTimeout,
    cleanup: () => {
      if (timer !== undefined && typeof clearTimeout === "function") {
        clearTimeout(timer);
      }
      parent?.removeEventListener("abort", onParentAbort);
    },
  };
}

function withSerializedBatch<T>(
  signal: AbortSignal | undefined,
  onAborted: () => T,
  fn: () => Promise<T>
): Promise<T> {
  if (signal?.aborted) {
    return Promise.resolve(onAborted());
  }
  const prev = batchExecutionTail;
  let release!: () => void;
  batchExecutionTail = new Promise<void>((resolve) => {
    release = resolve;
  });

  if (!signal) {
    return prev.then(fn).finally(() => release());
  }

  return new Promise<T>((resolve, reject) => {
    let settled = false;
    const onAbort = () => {
      if (settled) return;
      settled = true;
      resolve(onAborted());
    };
    signal.addEventListener("abort", onAbort, { once: true });
    prev.then(
      () => {
        signal.removeEventListener("abort", onAbort);
        if (settled || signal.aborted) {
          release();
          if (!settled) {
            settled = true;
            resolve(onAborted());
          }
          return;
        }
        fn().then(
          (val) => {
            release();
            if (!settled) {
              settled = true;
              resolve(val);
            }
          },
          (err) => {
            release();
            if (!settled) {
              settled = true;
              reject(err);
            }
          }
        );
      },
      () => {
        signal.removeEventListener("abort", onAbort);
        release();
      }
    );
  });
}

function dispatchObservedChange(change: ObservedChange) {
  if (deliveringToObservers > 0) {
    activeObserverWrittenKeys?.add(`${change.ref}:${change.key}`);
  } else if (activeBatchCollector) {
    activeBatchCollector.push({ ...change });
  }
  deliveringToObservers++;
  try {
    withSource("programmatic", () => {
      for (const sub of [...observeSubscriptions]) {
        const opts = sub.options;
        if (opts) {
          if (opts.ref && change.ref !== opts.ref) continue;
          if (
            opts.component &&
            change.component.toLowerCase() !==
              opts.component.trim().toLowerCase()
          ) {
            continue;
          }
          if (
            opts.section &&
            !change.section
              ?.toLowerCase()
              .includes(opts.section.trim().toLowerCase())
          ) {
            continue;
          }
        }
        sub.listener(change);
      }
    });
  } finally {
    deliveringToObservers = Math.max(0, deliveringToObservers - 1);
  }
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
  };
  if (explicitId) {
    const prev = entriesById.get(target.id);
    if (prev && entriesByRef.get(prev.ref) === prev) {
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

async function expandRevealChain(
  chain: readonly ResolvedRevealLink[],
  options: AgentActOptions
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
    const resolved = resolveActionSynonym(
      revealAction,
      [link.value],
      available,
      currentState
    );
    if (!resolved) {
      return false;
    }

    const revItems = readItems(revealer);
    const revClosed = Boolean(
      revealer.external?.closed ?? revealer.instance?.agent?.closed
    );
    const revArgs = [...resolved.args];
    if (validateClosedItem(revClosed, revItems, resolved.action, revArgs)) {
      return false;
    }
    if (
      revClosed &&
      (resolved.action === "setValue" || resolved.action === "select")
    ) {
      const canonical = resolveClosedItemValue(revItems, revArgs[0]);
      if (canonical !== undefined) {
        revArgs[0] = canonical;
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
      sameValue(currentState[stateKey], revArgs[0]);

    if (!alreadyRevealed) {
      // Independently authorize every automatic revealer mutation so child credentials
      // never bypass a confirm-gated or policy-restricted revealer.
      const revReq: AgentActionRequest = {
        ref: revealer.ref,
        component: revealer.component,
        label: readLabel(revealer),
        section: revealer.scope.section,
        action: resolved.action,
        args: revArgs,
        confirm: revealer.scope.confirm,
      };
      if (options.signal?.aborted) {
        return false;
      }
      if (options.allow) {
        const linked = createLinkedAbort(
          options.signal,
          options.allowTimeoutMs
        );
        let decision: Awaited<ReturnType<typeof authorizeActionDecision>>;
        try {
          decision = await authorizeActionDecision(revReq, options.allow, {
            signal: linked.signal,
          });
        } finally {
          linked.cleanup();
        }
        if (decision !== "allow") {
          return false;
        }
        // Revalidate live revealer identity, confirm prompt, and closed options after
        // awaiting async policy so drift during authorization cannot bypass guardrails.
        if (
          entriesById.get(revealer.id) !== revealer ||
          isHidden(revealer) ||
          isDisabled(revealer) ||
          readLabel(revealer) !== revReq.label ||
          revealer.scope.section !== revReq.section ||
          revealer.scope.confirm !== revReq.confirm
        ) {
          return false;
        }
        const postState = readRawState(revealer);
        const postResolved = resolveActionSynonym(
          revealAction,
          [link.value],
          listActions(revealer),
          postState
        );
        const postClosed = Boolean(
          revealer.external?.closed ?? revealer.instance?.agent?.closed
        );
        const postItems = readItems(revealer);
        if (
          !postResolved ||
          postResolved.action !== revReq.action ||
          validateClosedItem(
            postClosed,
            postItems,
            postResolved.action,
            postResolved.args
          )
        ) {
          return false;
        }
        const postArgs = [...postResolved.args];
        if (
          postClosed &&
          (postResolved.action === "setValue" || postResolved.action === "select")
        ) {
          const canonical = resolveClosedItemValue(postItems, postArgs[0]);
          if (canonical !== undefined) postArgs[0] = canonical;
        }
        if (!sameValue(postArgs, revReq.args)) {
          return false;
        }
      } else if (revReq.confirm !== undefined) {
        return false;
      }

      let ok = true;
      withSource("agent", () => {
        try {
          if (revealer.external) {
            const fn = revealer.external.actions[resolved.action];
            if (fn(...revArgs) === false) ok = false;
          } else if (revealer.instance) {
            const api = revealer.instance.api as Record<
              string,
              (...a: any[]) => unknown
            >;
            if (api[resolved.action](...revArgs) === false) ok = false;
          }
        } catch {
          ok = false;
        }
      });
      if (!ok) return false;
      await settleTick();
    }
  }
  return true;
}

interface MutationCheck {
  verifiable: boolean;
  key?: string;
  isIdempotent: boolean;
}

function inferStateMutation(
  resolvedAction: string,
  finalArgs: readonly unknown[],
  beforeState: Record<string, unknown>,
  entry: RegistryEntry
): MutationCheck {
  const check = inferStateMutationInner(
    resolvedAction,
    finalArgs,
    beforeState,
    entry
  );
  // Never compare caller arguments against a `secret` control's raw value
  // (`isIdempotent` / `did-not-take` would act as a value-guessing oracle).
  if (isSecret(entry) && check.key && REDACTED_FIELDS.has(check.key)) {
    return {
      verifiable: false,
      key: check.key,
      isIdempotent: false,
    };
  }
  return check;
}

function inferStateMutationInner(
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
  /** When `true`, invokes any host-registered read-only probe hook to declare cold-start offPage entries. */
  closed?: boolean;
}

export type ClosedProbeHook = () => void;

export interface AgentQueryResult {
  components: AgentComponent[];
  items?: AgentItem[];
}

export type ApprovalStatus = "pending" | "approved" | "denied";

export interface PendingApprovalInfo {
  id: string;
  request: AgentActionRequest;
  row?: string;
  expiresAtSecs: number;
  status: ApprovalStatus;
}

export type HostApprovalHook = (
  approvalId: string,
  request: AgentActionRequest
) => void;

interface PendingApprovalRecord {
  info: PendingApprovalInfo;
  argsJson: string;
  originalArgsJson: string;
}

const MAX_PENDING_HOST_APPROVALS = 64;
const MAX_APPROVAL_ARGS_BYTES = 64 * 1024;
const sharedHostApprovals = new Map<string, PendingApprovalRecord>();
const sharedUsedConfirmNonces = new Map<string, number>();
let lastMonotonicWallSecs = 0;

function monotonicWallSecs(): number {
  const now = Math.floor(Date.now() / 1000);
  if (now > lastMonotonicWallSecs) {
    lastMonotonicWallSecs = now;
  }
  return lastMonotonicWallSecs;
}

function pruneSharedExpiredApprovals(nowSecs: number) {
  for (const [id, rec] of sharedHostApprovals.entries()) {
    if (rec.info.expiresAtSecs < nowSecs) {
      sharedHostApprovals.delete(id);
    }
  }
}

function pruneSharedExpiredNonces(nowSecs: number) {
  for (const [nonce, expSecs] of sharedUsedConfirmNonces.entries()) {
    if (expSecs < nowSecs) {
      sharedUsedConfirmNonces.delete(nonce);
    }
  }
}

function verifyAndConsumeConfirmToken(
  token: string,
  req: AgentActionRequest
): { ok: true } | { ok: false; reason: ConfirmTokenError } {
  const nowSecs = monotonicWallSecs();
  const verified = verifyConfirmToken(token, req);
  if (!verified.ok) return verified;
  if (verified.expirySecs < nowSecs) {
    return { ok: false, reason: "expired" };
  }
  pruneSharedExpiredNonces(nowSecs);
  if (sharedUsedConfirmNonces.has(verified.nonce)) {
    return { ok: false, reason: "replayed" };
  }
  sharedUsedConfirmNonces.set(verified.nonce, verified.expirySecs);
  return { ok: true };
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
        const elem = snapshotJsonNativeValue(value[i], seen);
        if (!elem.ok) return { ok: false };
        arr.push(elem.value);
      }
      return { ok: true, value: arr };
    }
    const proto = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) {
      return { ok: false };
    }
    const out: Record<string, unknown> = {};
    for (const k of Object.keys(value as Record<string, unknown>)) {
      const child = snapshotJsonNativeValue(
        (value as Record<string, unknown>)[k],
        seen
      );
      if (!child.ok) return { ok: false };
      Object.defineProperty(out, k, {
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

export interface AgentActOptions {
  allow?: AllowCallback;
  /** Optional `AbortSignal` to cancel queued or in-flight `act()` / `allow()` waits. */
  signal?: AbortSignal;
  /** Optional timeout (ms) for awaiting async `allow` callbacks before aborting. */
  allowTimeoutMs?: number;
  /** When `true`, continue executing remaining steps after a failure instead of fail-fast. */
  continueOnError?: boolean;
  /** Override registry-level stateless two-phase `confirmToken` mode for this batch. */
  twoPhaseConfirm?: boolean;
  /** Override `confirmToken` expiry TTL (ms) for minted tokens in this batch. */
  confirmTokenTtlMs?: number;
  /** Optional confirmation request hook invoked when minting a `confirmToken`. */
  onConfirmRequest?: ConfirmRequestHook;
  /** Optional host notification hook invoked when pausing for out-of-band human approval. */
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
  onClosedProbe(hook?: ClosedProbeHook): void;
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

export function createAgentRegistryApi(): Agent {
  ensureRegistryInstalled();
  let twoPhaseConfirm = false;
  let confirmTokenTtlMs = DEFAULT_CONFIRM_TOKEN_TTL_MS;
  let confirmRequestHook: ConfirmRequestHook | undefined;
  let hostApprovalHook: HostApprovalHook | undefined;
  let closedProbeHook: ClosedProbeHook | undefined;

  async function executeStep(
    step: AgentStep,
    options: AgentActOptions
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

    const authReq: AgentActionRequest = {
      ref: targetRef,
      component: targetComponent,
      label: targetLabel,
      section: targetSection,
      action: resolved.action,
      args: authArgs,
      confirm: targetConfirm,
    };

    const effectiveTwoPhase = options.twoPhaseConfirm ?? twoPhaseConfirm;
    const effectiveTtl = options.confirmTokenTtlMs ?? confirmTokenTtlMs;
    const effectiveHook = options.onConfirmRequest ?? confirmRequestHook;
    const effectiveHostHook = options.onHostApprovalRequest ?? hostApprovalHook;

    const snapshotGuarded = (req: AgentActionRequest) => {
      try {
        const snap = snapshotJsonNativeValue(req.args);
        if (!snap.ok) return undefined;
        const argsJson = canonicalJsonStringify(snap.value);
        const originalArgsJson = JSON.stringify(snap.value);
        const snapshotReq: AgentActionRequest = {
          ...req,
          args: JSON.parse(originalArgsJson) as unknown[],
        };
        return { argsJson, originalArgsJson, snapshotReq };
      } catch {
        return undefined;
      }
    };

    let approvalBound = false;
    let approvedArgsJson: string | undefined;
    let approvedValidatedArgs: unknown[] | undefined;

    if (options.signal?.aborted) {
      return {
        ok: false,
        ref: targetRef,
        action: step.action,
        error: "canceled",
        detail: "Aborted",
      };
    }

    if (options.allow) {
      const linked = createLinkedAbort(options.signal, options.allowTimeoutMs);
      let decision: Awaited<ReturnType<typeof authorizeActionDecision>>;
      try {
        decision = await authorizeActionDecision(authReq, options.allow, {
          signal: linked.signal,
        });
      } finally {
        linked.cleanup();
      }
      if (decision === "aborted") {
        return {
          ok: false,
          ref: targetRef,
          action: step.action,
          error: "canceled",
          detail: linked.timedOut() ? "Authorization timed out" : "Aborted",
        };
      }
      if (decision === "deny") {
        return {
          ok: false,
          ref: targetRef,
          action: step.action,
          error:
            authReq.confirm !== undefined ? "confirmation-denied" : "denied",
        };
      }
      if (decision === "require-host-approval") {
        const guarded = snapshotGuarded(authReq);
        if (!guarded) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Host approval requires strictly JSON-native arguments",
          };
        }
        const nowSecs = monotonicWallSecs();
        pruneSharedExpiredApprovals(nowSecs);
        const prompt = guarded.snapshotReq.confirm ?? "Host approval required";
        if (step.approvalId !== undefined) {
          const rec = sharedHostApprovals.get(step.approvalId);
          if (!rec) {
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "confirmation-denied",
              detail: "Approval request not found, expired, or already used",
            };
          }
          if (
            rec.info.request.ref !== guarded.snapshotReq.ref ||
            rec.info.request.component !== guarded.snapshotReq.component ||
            rec.info.request.label !== guarded.snapshotReq.label ||
            rec.info.request.section !== guarded.snapshotReq.section ||
            rec.info.row !== targetRow ||
            rec.info.request.action !== guarded.snapshotReq.action ||
            rec.argsJson !== guarded.argsJson ||
            rec.info.request.confirm !== guarded.snapshotReq.confirm
          ) {
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "confirmation-denied",
              detail:
                "Approval request does not match reviewed target, action, or arguments",
            };
          }
          if (rec.info.status === "pending") {
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "pending-approval",
              approvalId: step.approvalId,
              detail: prompt,
            };
          }
          if (rec.info.status === "denied") {
            sharedHostApprovals.delete(step.approvalId);
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "confirmation-denied",
              detail: "Host denied approval",
            };
          }
          sharedHostApprovals.delete(step.approvalId);
          approvalBound = true;
          approvedArgsJson = guarded.argsJson;
          approvedValidatedArgs = JSON.parse(rec.originalArgsJson) as unknown[];
        } else {
          if (guarded.argsJson.length > MAX_APPROVAL_ARGS_BYTES) {
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "confirmation-denied",
              detail: "Host approval request arguments exceed size limit",
            };
          }
          for (const [existingId, rec] of sharedHostApprovals.entries()) {
            if (
              rec.info.status === "pending" &&
              rec.info.request.ref === guarded.snapshotReq.ref &&
              rec.info.request.component === guarded.snapshotReq.component &&
              rec.info.request.label === guarded.snapshotReq.label &&
              rec.info.request.section === guarded.snapshotReq.section &&
              rec.info.row === targetRow &&
              rec.info.request.action === guarded.snapshotReq.action &&
              rec.argsJson === guarded.argsJson &&
              rec.info.request.confirm === guarded.snapshotReq.confirm
            ) {
              return {
                ok: false,
                ref: targetRef,
                action: step.action,
                error: "pending-approval",
                approvalId: existingId,
                detail: prompt,
              };
            }
          }
          let activeCount = 0;
          for (const rec of sharedHostApprovals.values()) {
            if (rec.info.status !== "denied") activeCount++;
          }
          if (activeCount >= MAX_PENDING_HOST_APPROVALS) {
            return {
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "confirmation-denied",
              detail: "Too many pending host approval requests",
            };
          }
          if (sharedHostApprovals.size >= MAX_PENDING_HOST_APPROVALS * 2) {
            for (const [id, rec] of sharedHostApprovals.entries()) {
              if (rec.info.status === "denied") sharedHostApprovals.delete(id);
            }
          }
          const approvalId = generateApprovalId();
          const ttlSecs = Math.max(1, Math.ceil(effectiveTtl / 1000));
          sharedHostApprovals.set(approvalId, {
            info: {
              id: approvalId,
              request: guarded.snapshotReq,
              ...(targetRow !== undefined ? { row: targetRow } : {}),
              expiresAtSecs: nowSecs + ttlSecs,
              status: "pending",
            },
            argsJson: guarded.argsJson,
            originalArgsJson: guarded.originalArgsJson,
          });
          effectiveHostHook?.(approvalId, {
            ...guarded.snapshotReq,
            args: JSON.parse(guarded.originalArgsJson) as unknown[],
          });
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "pending-approval",
            approvalId,
            detail: prompt,
          };
        }
      }
      if (decision === "require-confirmation") {
        const guarded = snapshotGuarded(authReq);
        if (!guarded) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Confirmation requires strictly JSON-native arguments",
          };
        }
        if (step.confirmToken !== undefined) {
          const v = verifyAndConsumeConfirmToken(
            step.confirmToken,
            guarded.snapshotReq
          );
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
        } else {
          const token = mintConfirmToken(guarded.snapshotReq, effectiveTtl);
          effectiveHook?.(
            {
              ...guarded.snapshotReq,
              args: JSON.parse(guarded.originalArgsJson) as unknown[],
            },
            token
          );
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-required",
            confirmToken: token,
            detail: guarded.snapshotReq.confirm ?? "Confirmation required",
          };
        }
      }
    } else if (authReq.confirm !== undefined) {
      const guarded = snapshotGuarded(authReq);
      if (step.confirmToken !== undefined) {
        if (!guarded) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Confirmation requires strictly JSON-native arguments",
          };
        }
        const v = verifyAndConsumeConfirmToken(
          step.confirmToken,
          guarded.snapshotReq
        );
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
        if (!guarded) {
          return {
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "confirmation-denied",
            detail: "Confirmation requires strictly JSON-native arguments",
          };
        }
        const token = mintConfirmToken(guarded.snapshotReq, effectiveTtl);
        effectiveHook?.(
          {
            ...guarded.snapshotReq,
            args: JSON.parse(guarded.originalArgsJson) as unknown[],
          },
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
      const expanded = await expandRevealChain(offPageEntry.revealChain, options);
      if (options.signal?.aborted) {
        return {
          ok: false,
          ref: offPageEntry.ref,
          action: step.action,
          error: "canceled",
          detail: "Aborted",
        };
      }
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
    const liveItems = readItems(entry);
    const liveClosed = Boolean(
      entry.external?.closed ?? entry.instance?.agent?.closed
    );
    const finalArgs = [...resolved.args];
    const postClosedErr = validateClosedItem(
      liveClosed,
      liveItems,
      resolved.action,
      finalArgs
    );
    if (postClosedErr) {
      return {
        ok: false,
        ref: entry.ref,
        action: step.action,
        error: postClosedErr,
      };
    }
    if (
      liveClosed &&
      (resolved.action === "setValue" || resolved.action === "select")
    ) {
      const canonical = resolveClosedItemValue(liveItems, finalArgs[0]);
      if (canonical !== undefined) {
        finalArgs[0] = canonical;
      }
    }

    // Revalidate live target identity & confirm requirement after async auth / reveal
    // so an approved request cannot drift to a different control, action, args, or prompt.
    if (approvalBound) {
      const finalSnap = snapshotJsonNativeValue(finalArgs);
      const finalArgsJson = finalSnap.ok
        ? canonicalJsonStringify(finalSnap.value)
        : undefined;
      if (
        entry.ref !== authReq.ref ||
        entry.component !== authReq.component ||
        readLabel(entry) !== authReq.label ||
        entry.scope.section !== authReq.section ||
        entry.scope.row !== targetRow ||
        resolved.action !== authReq.action ||
        approvedArgsJson === undefined ||
        finalArgsJson !== approvedArgsJson ||
        entry.scope.confirm !== authReq.confirm
      ) {
        return {
          ok: false,
          ref: entry.ref,
          action: step.action,
          error: "confirmation-denied",
          detail:
            "Live control state changed after approval; fresh confirmation required",
        };
      }
      if (approvedValidatedArgs !== undefined) {
        finalArgs.splice(0, finalArgs.length, ...approvedValidatedArgs);
      }
    } else if (
      entry.scope.confirm !== undefined &&
      entry.scope.confirm !== authReq.confirm
    ) {
      return {
        ok: false,
        ref: entry.ref,
        action: step.action,
        error: "confirmation-denied",
        detail: "Control gained or changed confirmation requirement",
      };
    }

    const beforeState = readRawState(entry);
    const beforeVersion = entry.instance?.store.version();
    const beforeCommit = lastCommitById.get(entry.id) ?? 0;
    const beforeExtChange = lastExternalChangeById.get(entry.id) ?? 0;
    const mutation = inferStateMutation(
      resolved.action,
      finalArgs,
      beforeState,
      entry
    );

    let ok = true;
    let error: string | undefined;

    withSource("agent", () => {
      try {
        if (entry.external) {
          const fn = entry.external.actions[resolved!.action];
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
          const res = api[resolved!.action](...finalArgs);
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

    if (ok) {
      await settleTick();

      // Post-action settle & key-specific verification (with bounded async patience).
      if (mutation.verifiable && !mutation.isIdempotent) {
        const checkTook = (): boolean => {
          const stillMounted = entriesById.get(entry.id) === entry;
          if (!stillMounted) return true;
          const afterState = readRawState(entry);
          const mutationKeyChanged = mutation.key
            ? !sameSlotState(beforeState[mutation.key], afterState[mutation.key])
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
            return isControlledKey ? stateChanged : stateChanged || committed;
          }

          const extChanged =
            (lastExternalChangeById.get(entry.id) ?? 0) !== beforeExtChange;
          return mutationKeyChanged || extChanged;
        };

        let took = checkTook();
        const MAX_ASYNC_SETTLE_POLLS = 4;
        for (let attempt = 0; !took && attempt < MAX_ASYNC_SETTLE_POLLS; attempt++) {
          if (typeof setTimeout === "function") {
            await new Promise<void>((resolve) => setTimeout(resolve, 4));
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
    }

    let state: Record<string, unknown> | undefined;
    if (ok && entriesById.get(entry.id) === entry) {
      state = extractRedactedState(serializeEntry(entry));
    }

    return {
      ok,
      ref: entry.ref,
      action: step.action,
      ...(error ? { error } : {}),
      ...(state ? { state } : {}),
    };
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

    actBatch(steps, options = {}) {
      const makeAbortedBatch = (): AgentActBatchResult => {
        if (steps.length === 0) {
          return { ok: true, appeared: [], changes: [], results: [] };
        }
        return {
          ok: false,
          stoppedAt: 0,
          appeared: [],
          changes: [],
          results: [
            {
              ok: false,
              ref: steps[0].ref,
              action: steps[0].action,
              error: "canceled",
              detail: "Aborted",
            },
          ],
        };
      };
      return withSerializedBatch(options.signal, makeAbortedBatch, async () => {
      const initialRefs = new Set<string>(entriesByRef.keys());
      const results: AgentStepResult[] = [];
      const changes: ObservedChange[] = [];
      let stoppedAt: number | undefined;

      const snapshotVisible = () => {
        const map = new Map<
          string,
          {
            comp: AgentComponent;
            state: Record<string, unknown>;
            raw: Record<string, unknown>;
            secret: boolean;
          }
        >();
        for (const [ref, entry] of entriesByRef.entries()) {
          if (isHidden(entry)) continue;
          const comp = serializeEntry(entry);
          map.set(ref, {
            comp,
            state: extractRedactedState(comp) ?? {},
            raw: readRawState(entry),
            secret: isSecret(entry),
          });
        }
        return map;
      };

      const normalizeEndpoint = (
        key: string,
        stateObj: Record<string, unknown>
      ): unknown => {
        if (key === "pending" || key === "disabled") {
          return stateObj[key] === true;
        }
        if (key === "error") {
          return typeof stateObj[key] === "string" &&
            (stateObj[key] as string).length > 0
            ? stateObj[key]
            : null;
        }
        return key in stateObj ? stateObj[key] : null;
      };

      const prevCollector = activeBatchCollector;
      const prevObsKeys = activeObserverWrittenKeys;
      const observerWrittenKeys = new Set<string>();
      activeBatchCollector = changes;
      activeObserverWrittenKeys = observerWrittenKeys;
      try {
        for (let idx = 0; idx < steps.length; idx++) {
          if (options.signal?.aborted) {
            results.push({
              ok: false,
              ref: steps[idx].ref,
              action: steps[idx].action,
              error: "canceled",
              detail: "Aborted",
            });
            stoppedAt = idx;
            break;
          }
          const beforeSnap = snapshotVisible();
          const stepChangeStart = changes.length;
          observerWrittenKeys.clear();
          const res = await executeStep(steps[idx], options);
          results.push(res);

          // Synthesize redacted diff entries for any visible control whose public state
          // (including `pending` / `error`) changed without emitting an explicit event,
          // skipping keys explicitly written by observer callbacks.
          const afterSnap = snapshotVisible();
          for (const [ref, after] of afterSnap.entries()) {
            const before = beforeSnap.get(ref);
            if (!before) continue;
            const entry = entriesByRef.get(ref);
            if (!entry) continue;
            const secretEvent = before.secret || after.secret;
            const keys = new Set([
              ...Object.keys(before.state),
              ...Object.keys(after.state),
              ...Object.keys(before.raw),
              ...Object.keys(after.raw),
            ]);
            for (const key of keys) {
              if (RESERVED_COMPONENT_FIELDS.has(key)) continue;
              if (observerWrittenKeys.has(`${ref}:${key}`)) continue;
              // Never compare raw secret values in silent diff synthesis so guessing
              // a secret field's value cannot use `changes` as an equality oracle.
              if (secretEvent && REDACTED_FIELDS.has(key)) continue;
              const alreadyEmitted = changes
                .slice(stepChangeStart)
                .some((ev) => ev.ref === ref && ev.key === key);
              if (alreadyEmitted) continue;
              const serPrev = normalizeEndpoint(key, before.state);
              const serNext = normalizeEndpoint(key, after.state);
              if (sameSlotState(serPrev, serNext)) continue;
              changes.push({
                ref,
                component: after.comp.component,
                id: entry.id,
                ...(after.comp.label ? { label: after.comp.label } : {}),
                ...(after.comp.section ? { section: after.comp.section } : {}),
                key,
                value: secretEvent ? REDACTED : serNext,
                previous: secretEvent ? REDACTED : serPrev,
                reason: "agent-action",
                source: "agent",
              });
            }
          }

          if (!res.ok && !options.continueOnError) {
            stoppedAt = idx;
            break;
          }
        }
      } finally {
        activeBatchCollector = prevCollector;
        activeObserverWrittenKeys = prevObsKeys;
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
        changes,
        results,
      };
      });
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
      const nowSecs = monotonicWallSecs();
      pruneSharedExpiredApprovals(nowSecs);
      const rec = sharedHostApprovals.get(approvalId);
      if (!rec || rec.info.status !== "pending") return false;
      rec.info.status = "approved";
      return true;
    },

    denyRequest(approvalId) {
      const nowSecs = monotonicWallSecs();
      pruneSharedExpiredApprovals(nowSecs);
      const rec = sharedHostApprovals.get(approvalId);
      if (!rec || rec.info.status !== "pending") return false;
      rec.info.status = "denied";
      return true;
    },

    pendingApprovals() {
      const nowSecs = monotonicWallSecs();
      pruneSharedExpiredApprovals(nowSecs);
      const out: PendingApprovalInfo[] = [];
      for (const rec of sharedHostApprovals.values()) {
        if (rec.info.status === "pending") {
          out.push({
            ...rec.info,
            request: {
              ...rec.info.request,
              args: JSON.parse(rec.originalArgsJson) as unknown[],
            },
          });
        }
      }
      return out;
    },
  };
}
