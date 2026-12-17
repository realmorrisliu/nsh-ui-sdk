import { sameSlotState } from "../../kernel/store";
import type { AgentItem } from "../../kernel/types";
import { DEFAULT_CONFIRM_TOKEN_TTL_MS, REDACTED, mintConfirmToken } from "../guard";
import {
  addObserveListener,
  captureScopeFor,
  declareOffPage,
  dispatchObservedChange,
  emitExternalChange,
  ensureRegistryInstalled,
  getActiveBatchCollector,
  getActiveObserverWrittenKeys,
  registerExternal,
  setActiveBatchCollector,
  setActiveObserverWrittenKeys,
  withSerializedBatch,
} from "./lifecycle";
import { resolveLiveTarget, resolveOffPageTarget } from "./matching";
import {
  MAX_SNAPSHOT_ITEMS,
  REDACTED_FIELDS,
  RESERVED_COMPONENT_FIELDS,
  cloneSnapshot,
  entriesByRef,
  extractRedactedState,
  isHidden,
  isSecret,
  offPageByRef,
  readItems,
  readLabel,
  readRawState,
  serializeEntry,
  setScopeReader,
} from "./state";
import {
  executeAgentStep,
  monotonicWallSecs,
  pruneSharedExpiredApprovals,
  sharedHostApprovals,
} from "./step";
import {
  MAX_SNAPSHOT_COMPONENTS,
  PROTOCOL_VERSION,
  SPEC_VERSION,
  type Agent,
  type AgentActBatchResult,
  type AgentActOptions,
  type AgentComponent,
  type AgentQueryOptions,
  type AgentQueryResult,
  type AgentRevealBinding,
  type AgentScopeMeta,
  type AgentSnapshotOptions,
  type AgentStep,
  type AgentStepResult,
  type ApprovalStatus,
  type ClosedProbeHook,
  type ConfirmRequestHook,
  type ExternalAgentTarget,
  type HostApprovalHook,
  type ObserveOptions,
  type ObservedChange,
  type OffPageDescriptor,
  type PendingApprovalInfo,
  type SnapshotPageResult,
} from "./types";

export {
  MAX_SNAPSHOT_COMPONENTS,
  PROTOCOL_VERSION,
  SPEC_VERSION,
  addObserveListener,
  captureScopeFor,
  declareOffPage,
  emitExternalChange,
  ensureRegistryInstalled,
  registerExternal,
  setScopeReader,
};
export type {
  Agent,
  AgentActBatchResult,
  AgentActOptions,
  AgentComponent,
  AgentQueryOptions,
  AgentQueryResult,
  AgentRevealBinding,
  AgentScopeMeta,
  AgentSnapshotOptions,
  AgentStep,
  AgentStepResult,
  ApprovalStatus,
  ClosedProbeHook,
  ConfirmRequestHook,
  ExternalAgentTarget,
  HostApprovalHook,
  ObserveOptions,
  ObservedChange,
  OffPageDescriptor,
  PendingApprovalInfo,
  SnapshotPageResult,
};

export function createAgentRegistryApi(): Agent {
  ensureRegistryInstalled();
  let twoPhaseConfirm = false;
  let confirmTokenTtlMs = DEFAULT_CONFIRM_TOKEN_TTL_MS;
  let confirmRequestHook: ConfirmRequestHook | undefined;
  let hostApprovalHook: HostApprovalHook | undefined;
  let closedProbeHook: ClosedProbeHook | undefined;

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

      const prevCollector = getActiveBatchCollector();
      const prevObsKeys = getActiveObserverWrittenKeys();
      const observerWrittenKeys = new Set<string>();
      setActiveBatchCollector(changes);
      setActiveObserverWrittenKeys(observerWrittenKeys);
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
          const res = await executeAgentStep(steps[idx], options, {
            twoPhaseConfirm,
            confirmTokenTtlMs,
            confirmRequestHook,
            hostApprovalHook,
          });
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
        setActiveBatchCollector(prevCollector);
        setActiveObserverWrittenKeys(prevObsKeys);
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
