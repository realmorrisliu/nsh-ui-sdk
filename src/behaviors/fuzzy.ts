/**
 * Zero-dependency deterministic fuzzy scoring & filtering matching
 * `crates/nsh-ui-behaviors/src/fuzzy.rs`.
 */

function normalizeFuzzy(input: string): string {
  return input
    .trim()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase();
}

function isWordBoundary(text: string, idx: number): boolean {
  if (idx === 0) return true;
  const prev = text[idx - 1];
  return (
    prev === " " ||
    prev === "\t" ||
    prev === "-" ||
    prev === "_" ||
    prev === "/" ||
    prev === "." ||
    prev === ":"
  );
}

/**
 * Scores how well `text` matches `query` in `[0, 1]`.
 *
 * Ranking order:
 * - Empty trimmed query: `1.0`
 * - Exact match: `1.0`
 * - Prefix match: `[0.90, 0.99]`
 * - Word-boundary substring match: `[0.78, 0.88]`
 * - Interior substring match: `[0.60, 0.75]`
 * - Ordered subsequence match: `[0.05, 0.59]`
 * - Non-match: `0.0`
 */
export function fuzzyScore(text: string, query: string): number {
  const q = normalizeFuzzy(query);
  if (q.length === 0) return 1.0;
  const t = normalizeFuzzy(text);
  if (t.length === 0 || q.length > t.length) return 0.0;
  if (t === q) return 1.0;

  const ratio = q.length / t.length;

  if (t.startsWith(q)) {
    return 0.9 + 0.09 * ratio;
  }

  let firstSub = -1;
  let boundarySub = -1;
  let searchFrom = 0;
  while (searchFrom <= t.length - q.length) {
    const pos = t.indexOf(q, searchFrom);
    if (pos < 0) break;
    if (firstSub < 0) firstSub = pos;
    if (isWordBoundary(t, pos)) {
      boundarySub = pos;
      break;
    }
    searchFrom = pos + 1;
  }

  if (boundarySub >= 0) {
    const posPenalty = 0.02 * (boundarySub / t.length);
    return Math.min(0.88, Math.max(0.78, 0.8 + 0.08 * ratio - posPenalty));
  }
  if (firstSub >= 0) {
    const posPenalty = 0.05 * (firstSub / t.length);
    return Math.min(0.75, Math.max(0.6, 0.65 + 0.1 * ratio - posPenalty));
  }

  let qi = 0;
  let firstMatch = 0;
  let lastMatch = 0;
  let prevMatch = -1;
  let consecutive = 0;
  let boundaryHits = 0;

  for (let ti = 0; ti < t.length; ti++) {
    if (t[ti] === q[qi]) {
      if (qi === 0) firstMatch = ti;
      if (prevMatch >= 0 && ti === prevMatch + 1) consecutive++;
      if (isWordBoundary(t, ti)) boundaryHits++;
      prevMatch = ti;
      lastMatch = ti;
      qi++;
      if (qi === q.length) break;
    }
  }

  if (qi < q.length) return 0.0;

  const span = lastMatch - firstMatch + 1;
  const compactness = Math.min(1, Math.max(0, q.length / span));
  const boundaryRatio = boundaryHits / q.length;
  const consecRatio = q.length > 1 ? consecutive / (q.length - 1) : 0;
  const score =
    0.1 + 0.2 * compactness + 0.15 * boundaryRatio + 0.1 * consecRatio;
  return Math.min(0.59, Math.max(0.05, score));
}

export interface FuzzyMatch<T> {
  item: T;
  index: number;
  score: number;
}

/**
 * Filters and deterministically ranks `items` against `query` using `fuzzyScore`.
 * Ties preserve original order; an empty query preserves all items with score `1`.
 */
export function fuzzyFilter<T>(
  items: readonly T[],
  query: string,
  getText: (item: T) => string = (item) => String(item)
): FuzzyMatch<T>[] {
  if (query.trim().length === 0) {
    return items.map((item, index) => ({ item, index, score: 1.0 }));
  }
  const scored: FuzzyMatch<T>[] = [];
  for (let index = 0; index < items.length; index++) {
    const item = items[index];
    const score = fuzzyScore(getText(item), query);
    if (score > 0) {
      scored.push({ item, index, score });
    }
  }
  scored.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.index - b.index));
  return scored;
}
