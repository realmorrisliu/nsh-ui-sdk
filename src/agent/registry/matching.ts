import { withSource } from "../../kernel/details";
import { sameValue } from "../../kernel/store";
import {
  type AgentActionRequest,
  REDACTED,
  authorizeActionDecision,
  redactValue,
  resolveActionSynonym,
  resolveClosedItemValue,
  validateClosedItem,
} from "../guard";
import { createLinkedAbort } from "./lifecycle";
import {
  REDACTED_FIELDS,
  entriesById,
  entriesByRef,
  isDisabled,
  isHidden,
  isSecret,
  listActions,
  offPageByRef,
  readItems,
  readLabel,
  readRawState,
  resolveRevealerLive,
} from "./state";
import type {
  AgentActOptions,
  AgentComponent,
  AgentStep,
  AgentStepResult,
  MutationCheck,
  OffPageEntry,
  RegistryEntry,
  ResolvedRevealLink,
  TargetMatch,
} from "./types";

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

export function resolveLiveTarget(target: string, rowFilter?: string): TargetMatch<RegistryEntry> {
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

export function resolveOffPageTarget(target: string, rowFilter?: string): TargetMatch<OffPageEntry> {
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

export function evaluateExpectStep(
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

export async function settleTick(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  if (typeof setTimeout === "function") {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
}

export async function expandRevealChain(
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


export function inferStateMutation(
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

