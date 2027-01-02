import { withSource } from "../../kernel/details";
import { sameSlotState } from "../../kernel/store";
import {
  type AgentActionRequest,
  type ConfirmTokenError,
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
} from "../guard";
import { createLinkedAbort } from "./lifecycle";
import {
  evaluateExpectStep,
  expandRevealChain,
  inferStateMutation,
  resolveLiveTarget,
  resolveOffPageTarget,
  settleTick,
} from "./matching";
import {
  REDACTED_FIELDS,
  RESERVED_COMPONENT_FIELDS,
  cloneSnapshot,
  entriesById,
  entriesByRef,
  extractRedactedState,
  isDisabled,
  isHidden,
  isSecret,
  lastCommitById,
  lastExternalChangeById,
  listActions,
  offPageByRef,
  readItems,
  readLabel,
  readRawState,
  resolveRevealerLive,
  sameRevealChain,
  serializeEntry,
  snapshotRevealChain,
} from "./state";
import type {
  AgentActOptions,
  AgentStep,
  AgentStepResult,
  OffPageEntry,
  PendingApprovalRecord,
  RegistryEntry,
  StepRuntimeConfig,
} from "./types";

const MAX_PENDING_HOST_APPROVALS = 64;
const MAX_APPROVAL_ARGS_BYTES = 64 * 1024;
export const sharedHostApprovals = new Map<string, PendingApprovalRecord>();
export const sharedUsedConfirmNonces = new Map<string, number>();
let lastMonotonicWallSecs = 0;

export function monotonicWallSecs(): number {
  const now = Math.floor(Date.now() / 1000);
  if (now > lastMonotonicWallSecs) {
    lastMonotonicWallSecs = now;
  }
  return lastMonotonicWallSecs;
}

export function pruneSharedExpiredApprovals(nowSecs: number) {
  for (const [id, rec] of sharedHostApprovals.entries()) {
    if (rec.info.expiresAtSecs < nowSecs) {
      sharedHostApprovals.delete(id);
    }
  }
}

export function pruneSharedExpiredNonces(nowSecs: number) {
  for (const [nonce, expSecs] of sharedUsedConfirmNonces.entries()) {
    if (expSecs < nowSecs) {
      sharedUsedConfirmNonces.delete(nonce);
    }
  }
}

export function verifyAndConsumeConfirmToken(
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

export function snapshotJsonNativeValue(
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
  const obj = value as object;
  if (seen.has(obj)) {
    return { ok: false };
  }
  seen.add(obj);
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
    seen.delete(obj);
  }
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

export async function executeAgentStep(
  step: AgentStep,
  options: AgentActOptions,
  runtimeCfg: StepRuntimeConfig
): Promise<AgentStepResult> {
  const { twoPhaseConfirm, confirmTokenTtlMs, confirmRequestHook, hostApprovalHook } = runtimeCfg;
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
      : (offPageEntry!.snapshot as unknown as Record<string, unknown>);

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
