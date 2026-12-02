import type { ChangeDetails, ChangeSource } from "../kernel/details";
import { withSource } from "../kernel/details";
import { sameSlotState, sameValue } from "../kernel/store";
import type { AgentItem, PrimitiveInstance } from "../kernel/types";
import { watchEarlier, watchers } from "../kernel/watchers";
import {
  type AllowCallback,
  REDACTED,
  authorizeAction,
  redactValue,
  resolveActionSynonym,
  resolveClosedItemValue,
  validateClosedItem,
} from "./guard";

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
  section?: string;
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
  action: string;
  args?: unknown[];
}

export interface AgentStepResult {
  ok: boolean;
  ref: string;
  action: string;
  error?: string;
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
  state: () => Record<string, unknown>;
  actions: Record<string, (...args: any[]) => unknown>;
  items?: () => AgentItem[];
  closed?: boolean;
  reveals?: boolean;
  secret?: boolean;
  hidden?: boolean;
  confirm?: string;
  disabled?: () => boolean;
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

interface OffPageEntry {
  ref: string;
  id: string;
  explicitId: boolean;
  component: string;
  label?: string;
  section?: string;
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
    return { ...entry.external.state() };
  }
  if (entry.instance) {
    const state = entry.instance.store.get() as Record<string, unknown>;
    return { ...state };
  }
  return {};
}

function serializeEntry(entry: RegistryEntry): AgentComponent {
  const secret = isSecret(entry);
  const label = readLabel(entry);
  const items = readItems(entry);
  const actions = listActions(entry);

  const out: AgentComponent = {
    ref: entry.ref,
    component: entry.component,
    ...(label ? { label } : {}),
    ...(entry.scope.section ? { section: entry.scope.section } : {}),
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
        } else {
          out[k] = REDACTED_FIELDS.has(k) ? redactValue(v, secret) : v;
        }
      }
    }
  } else if (entry.instance) {
    const inst = entry.instance;
    const state = inst.store.get() as Record<string, unknown>;
    const opts = inst.options() as Record<string, unknown>;

    for (const key of STATE_FIELDS) {
      const val = key in state ? state[key] : opts[key];
      if (val !== undefined) {
        out[key] = REDACTED_FIELDS.has(key) ? redactValue(val, secret) : val;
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

  if (!isHidden(entry) && immediateRevealer && revealerExists(immediateRevealer)) {
    const snap = serializeEntry(entry);
    snap.offPage = true;
    const rawItems = readItems(entry);
    offPageByRef.set(entry.ref, {
      ref: entry.ref,
      id: entry.id,
      explicitId: entry.explicitId,
      component: entry.component,
      label,
      section: entry.scope.section,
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

function dispatchObservedChange(change: ObservedChange) {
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
    sub.listener(change);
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

function findEntry(target: string): RegistryEntry | undefined {
  // 1. Exact runtime `ref` match.
  const byRef = entriesByRef.get(target);
  if (byRef && !isHidden(byRef)) return byRef;

  // 2. Case-insensitive trimmed `label` match.
  const needle = target.trim().toLowerCase();
  for (const entry of entriesByRef.values()) {
    if (isHidden(entry)) continue;
    const label = readLabel(entry);
    if (label && label.trim().toLowerCase() === needle) {
      return entry;
    }
  }

  // 3. Exact instance `id` fallback.
  const byId = entriesById.get(target);
  if (byId && !isHidden(byId)) return byId;

  return undefined;
}

function findOffPageEntry(target: string): OffPageEntry | undefined {
  // 1. Exact runtime `ref` match.
  const byRef = offPageByRef.get(target);
  if (byRef) return byRef;

  // 2. Case-insensitive trimmed `label` match.
  const needle = target.trim().toLowerCase();
  for (const entry of offPageByRef.values()) {
    if (entry.label && entry.label.trim().toLowerCase() === needle) {
      return entry;
    }
  }

  // 3. Exact instance `id` fallback.
  for (const entry of offPageByRef.values()) {
    if (entry.id === target) {
      return entry;
    }
  }

  return undefined;
}

async function settleTick(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  if (typeof setTimeout === "function") {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

async function expandRevealChain(
  chain: readonly ResolvedRevealLink[]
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
      let ok = true;
      withSource("agent", () => {
        try {
          if (revealer.external) {
            const fn = revealer.external.actions[resolved.action];
            if (fn(...resolved.args) === false) ok = false;
          } else if (revealer.instance) {
            const api = revealer.instance.api as Record<
              string,
              (...a: any[]) => unknown
            >;
            if (api[resolved.action](...resolved.args) === false) ok = false;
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

export interface AgentSnapshotOptions {
  section?: string;
  includeOffPage?: boolean;
}

export interface AgentQueryOptions {
  within?: string;
  text?: string;
  component?: string;
  section?: string;
  includeOffPage?: boolean;
}

export interface AgentQueryResult {
  components: AgentComponent[];
  items?: AgentItem[];
}

export interface AgentActOptions {
  allow?: AllowCallback;
}

export interface Agent {
  snapshot(options?: AgentSnapshotOptions): AgentComponent[];
  query(options?: AgentQueryOptions): AgentQueryResult;
  act(
    steps: AgentStep[],
    options?: AgentActOptions
  ): Promise<AgentStepResult[]>;
  subscribe(
    listener: (change: ObservedChange) => void,
    options?: ObserveOptions
  ): () => void;
}

export function createAgentRegistryApi(): Agent {
  ensureRegistryInstalled();

  return {
    snapshot(options = {}) {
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

      return list;
    },

    query(options = {}) {
      if (options.within) {
        const live = findEntry(options.within);
        if (live) {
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

        if (options.includeOffPage !== false) {
          const off = findOffPageEntry(options.within);
          if (off) {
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

      const components = this.snapshot({
        includeOffPage: options.includeOffPage,
      }).filter((c) => {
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

    async act(steps, options = {}) {
      const results: AgentStepResult[] = [];

      for (const step of steps) {
        let liveEntry = findEntry(step.ref);
        const offPageEntry = liveEntry ? undefined : findOffPageEntry(step.ref);

        if (!liveEntry && !offPageEntry) {
          results.push({
            ok: false,
            ref: step.ref,
            action: step.action,
            error: "not-found",
          });
          continue;
        }

        const targetRef = liveEntry ? liveEntry.ref : offPageEntry!.ref;
        const targetComponent = liveEntry
          ? liveEntry.component
          : offPageEntry!.component;
        const targetLabel = liveEntry ? readLabel(liveEntry) : offPageEntry!.label;
        const targetSection = liveEntry
          ? liveEntry.scope.section
          : offPageEntry!.section;
        const targetConfirm = liveEntry
          ? liveEntry.scope.confirm
          : offPageEntry!.confirm;
        const targetDisabled = liveEntry
          ? isDisabled(liveEntry)
          : offPageEntry!.disabled;

        if (targetDisabled) {
          results.push({
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "disabled",
          });
          continue;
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
          results.push({
            ok: false,
            ref: targetRef,
            action: step.action,
            error: "unsupported-action",
          });
          continue;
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
          results.push({
            ok: false,
            ref: targetRef,
            action: step.action,
            error: closedErr,
          });
          continue;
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

        const allowed = await authorizeAction(
          {
            ref: targetRef,
            component: targetComponent,
            label: targetLabel,
            section: targetSection,
            action: resolved.action,
            args: authArgs,
            confirm: targetConfirm,
          },
          options.allow
        );
        if (!allowed) {
          results.push({
            ok: false,
            ref: targetRef,
            action: step.action,
            error: targetConfirm ? "confirmation-denied" : "denied",
          });
          continue;
        }

        // Re-validate live target across async authorization to close TOCTOU races.
        if (liveEntry) {
          if (entriesById.get(liveEntry.id) !== liveEntry || isHidden(liveEntry)) {
            results.push({
              ok: false,
              ref: targetRef,
              action: step.action,
              error: "not-found",
            });
            continue;
          }
          if (isDisabled(liveEntry)) {
            results.push({
              ok: false,
              ref: liveEntry.ref,
              action: step.action,
              error: "disabled",
            });
            continue;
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
            results.push({
              ok: false,
              ref: liveEntry.ref,
              action: step.action,
              error: "unsupported-action",
            });
            continue;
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
            results.push({
              ok: false,
              ref: liveEntry.ref,
              action: step.action,
              error: freshClosedErr,
            });
            continue;
          }
          resolved = freshResolved;
        }

        // If target was offPage, expand its revealer chain outermost -> innermost.
        if (!liveEntry && offPageEntry) {
          const expanded = await expandRevealChain(offPageEntry.revealChain);
          if (!expanded) {
            results.push({
              ok: false,
              ref: offPageEntry.ref,
              action: step.action,
              error: "not-found",
            });
            continue;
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
            results.push({
              ok: false,
              ref: offPageEntry.ref,
              action: step.action,
              error: "not-found",
            });
            continue;
          }

          if (isDisabled(liveEntry)) {
            results.push({
              ok: false,
              ref: liveEntry.ref,
              action: step.action,
              error: "disabled",
            });
            continue;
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
            results.push({
              ok: false,
              ref: liveEntry.ref,
              action: step.action,
              error: "unsupported-action",
            });
            continue;
          }
        }

        const entry = liveEntry!;
        const liveItems = readItems(entry);
        const liveClosed = Boolean(
          entry.external?.closed ?? entry.instance?.agent?.closed
        );
        const finalArgs = [...resolved.args];
        if (
          liveClosed &&
          (resolved.action === "setValue" || resolved.action === "select")
        ) {
          const canonical = resolveClosedItemValue(liveItems, finalArgs[0]);
          if (canonical !== undefined) {
            finalArgs[0] = canonical;
          }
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

        results.push({
          ok,
          ref: entry.ref,
          action: step.action,
          ...(error ? { error } : {}),
        });
      }

      return results;
    },

    subscribe(listener, options) {
      return addObserveListener(listener, options);
    },
  };
}
