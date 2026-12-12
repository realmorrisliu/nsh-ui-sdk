/**
 * 2D geometric spatial navigation matching
 * `crates/nsh-ui-behaviors/src/spatial.rs`.
 */

export type SpatialDirection = "up" | "down" | "left" | "right";

export interface SpatialRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface SpatialCandidate<K = string> {
  key: K;
  rect: SpatialRect;
  disabled?: boolean;
}

function rectCenter(r: SpatialRect): [number, number] {
  return [r.x + r.width * 0.5, r.y + r.height * 0.5];
}

/**
 * Finds the nearest enabled candidate in `direction` from `origin`.
 *
 * Candidates inside the 45-degree cone along the primary axis (`lateral <= primary`)
 * are strictly preferred over off-cone candidates; within each tier, candidates are
 * scored by `Math.hypot(primary, 2 * lateral)` (2x lateral weight).
 */
export function nearestInDirection<K = string>(
  origin: SpatialRect,
  candidates: readonly SpatialCandidate<K>[],
  direction: SpatialDirection,
  excludeKey?: K
): K | null {
  const [ox, oy] = rectCenter(origin);
  let bestInCone: { dist: number; lat: number; key: K } | null = null;
  let bestFallback: { dist: number; lat: number; key: K } | null = null;

  for (const cand of candidates) {
    if (cand.disabled) continue;
    if (excludeKey !== undefined && cand.key === excludeKey) continue;

    const [cx, cy] = rectCenter(cand.rect);
    let primary = 0;
    let lateral = 0;
    if (direction === "right") {
      primary = cx - ox;
      lateral = Math.abs(cy - oy);
    } else if (direction === "left") {
      primary = ox - cx;
      lateral = Math.abs(cy - oy);
    } else if (direction === "down") {
      primary = cy - oy;
      lateral = Math.abs(cx - ox);
    } else {
      primary = oy - cy;
      lateral = Math.abs(cx - ox);
    }

    if (primary <= 0) continue;
    const dist = Math.hypot(primary, 2 * lateral);
    const inCone = lateral <= primary;
    const current = inCone ? bestInCone : bestFallback;
    const better =
      current === null ||
      dist < current.dist ||
      (Math.abs(dist - current.dist) <= Number.EPSILON && lateral < current.lat);
    if (better) {
      const next = { dist, lat: lateral, key: cand.key };
      if (inCone) {
        bestInCone = next;
      } else {
        bestFallback = next;
      }
    }
  }

  return bestInCone?.key ?? bestFallback?.key ?? null;
}

/**
 * Moves focus from `currentKey` in `direction` among `candidates`.
 * If `currentKey` is null/missing, returns the first enabled candidate's key.
 */
export function spatialMove<K = string>(
  candidates: readonly SpatialCandidate<K>[],
  currentKey: K | null | undefined,
  direction: SpatialDirection
): K | null {
  if (currentKey === null || currentKey === undefined) {
    return candidates.find((c) => !c.disabled)?.key ?? null;
  }
  const origin = candidates.find((c) => c.key === currentKey);
  if (!origin) {
    return candidates.find((c) => !c.disabled)?.key ?? null;
  }
  return nearestInDirection(origin.rect, candidates, direction, currentKey);
}
