import { sameValue } from "../../kernel/store";
import type { AgentItem, PrimitiveInstance } from "../../kernel/types";
import { REDACTED, redactValue } from "../guard";
import type {
  AgentComponent,
  AgentRevealBinding,
  AgentScopeMeta,
  ObserveSubscription,
  OffPageEntry,
  RegistryEntry,
  ResolvedRevealLink,
} from "./types";

export const VERB_PATTERN =
  /^(set[A-Z]|(open|close|toggle|select|clear|next|previous|first|last|show|hide|expand|collapse|increment|decrement|reset|submit|add|remove|move|reorder)([A-Z]|$))/;

export const STATE_FIELDS = [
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

export const REDACTED_FIELDS = new Set([
  "value",
  "values",
  "query",
  "checked",
  "pressed",
]);

export const MAX_SNAPSHOT_ITEMS = 25;

export const scopeByInstance = new WeakMap<object, AgentScopeMeta>();
let activeScopeReader: (() => AgentScopeMeta) | undefined;
export function readActiveScope(): AgentScopeMeta | undefined {
  return activeScopeReader ? activeScopeReader() : undefined;
}

export function setScopeReader(reader: () => AgentScopeMeta) {
  activeScopeReader = reader;
}

export function normalizeRevealList(meta?: AgentScopeMeta): AgentRevealBinding[] {
  if (!meta) return [];
  if (meta.reveals && meta.reveals.length > 0) {
    return [...meta.reveals];
  }
  if (meta.reveal) {
    return [meta.reveal];
  }
  return [];
}

export function mergeScopeMeta(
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
export function allocRef(): string {
  return `c${nextRefNum++}`;
}
export function allocDeclToken(): number {
  return nextDeclToken++;
}
export const entriesById = new Map<string, RegistryEntry>();
export const entriesByRef = new Map<string, RegistryEntry>();
export const offPageByRef = new Map<string, OffPageEntry>();
export const observeSubscriptions = new Set<ObserveSubscription>();
export const lastCommitById = new Map<string, number>();
export const lastExternalChangeById = new Map<string, number>();
let commitSeq = 0;
let externalChangeSeq = 0;
let installed = false;
export function nextCommitSeq(): number {
  return ++commitSeq;
}
export function nextExternalChangeSeq(): number {
  return ++externalChangeSeq;
}
export function isRegistryInstalled(): boolean {
  return installed;
}
export function markRegistryInstalled(): void {
  installed = true;
}

export function readLabel(entry: RegistryEntry): string | undefined {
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

export function isSecret(entry: RegistryEntry): boolean {
  if (entry.scope.secret) return true;
  if (entry.external?.secret) return true;
  const inst = entry.instance;
  if (inst?.agent?.secret) return true;
  const opts = inst?.options() as Record<string, unknown> | undefined;
  if (opts?.masked === true) return true;
  return false;
}

export function isHidden(entry: RegistryEntry): boolean {
  if (entry.scope.hidden) return true;
  if (entry.external?.hidden) return true;
  const inst = entry.instance;
  if (inst?.agent?.shown && !inst.agent.shown(inst.store.get())) {
    return true;
  }
  return false;
}

export function isDisabled(entry: RegistryEntry): boolean {
  if (entry.external) {
    return Boolean(entry.external.disabled?.());
  }
  const inst = entry.instance;
  if (!inst) return false;
  const opts = inst.options() as Record<string, unknown>;
  const state = inst.store.get() as Record<string, unknown>;
  return Boolean(opts.disabled ?? state.disabled);
}

export function isRevealer(entry: RegistryEntry): boolean {
  if (entry.external?.reveals) return true;
  if (entry.instance?.agent?.reveals) return true;
  return false;
}

export function listActions(entry: RegistryEntry): string[] {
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

export function readItems(entry: RegistryEntry): AgentItem[] | undefined {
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

export function readRawState(entry: RegistryEntry): Record<string, unknown> {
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

export const RESERVED_COMPONENT_FIELDS = new Set([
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

export function extractRedactedState(comp: AgentComponent): Record<string, unknown> | undefined {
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

export function serializeEntry(entry: RegistryEntry): AgentComponent {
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

export function cloneSnapshot(snap: AgentComponent): AgentComponent {
  return {
    ...snap,
    actions: [...snap.actions],
    ...(snap.items ? { items: snap.items.map((item) => ({ ...item })) } : {}),
    ...(snap.text ? { text: [...snap.text] } : {}),
  };
}

export function resolveRevealerLive(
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

export function revealerExists(link: ResolvedRevealLink): boolean {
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

export function snapshotRevealChain(scope: AgentScopeMeta): ResolvedRevealLink[] {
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

export function sameRevealLink(a: ResolvedRevealLink, b: ResolvedRevealLink): boolean {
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

export function sameRevealChain(
  a: readonly ResolvedRevealLink[],
  b: readonly ResolvedRevealLink[]
): boolean {
  if (a.length === 0 || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (!sameRevealLink(a[i], b[i])) return false;
  }
  return true;
}

export function findMatchingOffPage(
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

export function reconcileOffPageOnMount(entry: RegistryEntry) {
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

export function purgeOffPageDependingOn(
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

export function handleEntryUnmount(entry: RegistryEntry) {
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

