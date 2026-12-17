import type { ChangeDetails, ChangeSource } from "../../kernel/details";
import { withSource } from "../../kernel/details";
import { sameSlotState, sameValue } from "../../kernel/store";
import type { PrimitiveInstance } from "../../kernel/types";
import { watchEarlier, watchers } from "../../kernel/watchers";
import { REDACTED, redactValue } from "../guard";
import {
  MAX_SNAPSHOT_ITEMS,
  REDACTED_FIELDS,
  allocDeclToken,
  allocRef,
  entriesById,
  entriesByRef,
  findMatchingOffPage,
  handleEntryUnmount,
  isHidden,
  isRegistryInstalled,
  isSecret,
  lastCommitById,
  lastExternalChangeById,
  markRegistryInstalled,
  mergeScopeMeta,
  nextCommitSeq,
  nextExternalChangeSeq,
  observeSubscriptions,
  offPageByRef,
  readActiveScope,
  readLabel,
  reconcileOffPageOnMount,
  revealerExists,
  sameRevealChain,
  scopeByInstance,
  snapshotRevealChain,
} from "./state";
import type {
  AgentComponent,
  AgentRevealBinding,
  AgentScopeMeta,
  ExternalAgentTarget,
  ObserveOptions,
  ObserveSubscription,
  ObservedChange,
  OffPageDescriptor,
  OffPageEntry,
  RegistryEntry,
} from "./types";

export function captureScopeFor(
  target: object,
  extra?: AgentScopeMeta
): AgentScopeMeta {
  const inherited = readActiveScope() ?? {};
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

export function createLinkedAbort(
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

export function withSerializedBatch<T>(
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

export function dispatchObservedChange(change: ObservedChange) {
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
  if (isRegistryInstalled()) return;
  markRegistryInstalled();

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
        : allocRef();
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
    lastCommitById.set(id, nextCommitSeq());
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
      : allocRef();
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

export function defaultActionsForComponent(component: string): string[] {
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
  const inherited = readActiveScope() ?? {};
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

  const token = allocDeclToken();
  const id = descriptor.id ?? `${descriptor.component}-offpage-${token}`;
  const ref = allocRef();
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
  lastExternalChangeById.set(id, nextExternalChangeSeq());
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


export function getActiveBatchCollector(): ObservedChange[] | undefined {
  return activeBatchCollector;
}
export function setActiveBatchCollector(c: ObservedChange[] | undefined): void {
  activeBatchCollector = c;
}
export function getActiveObserverWrittenKeys(): Set<string> | undefined {
  return activeObserverWrittenKeys;
}
export function setActiveObserverWrittenKeys(s: Set<string> | undefined): void {
  activeObserverWrittenKeys = s;
}
