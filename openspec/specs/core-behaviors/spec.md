# core-behaviors Specification

## Purpose

TBD - created by archiving change ui-sdk-hardening-and-behaviors. Update Purpose after archive.

## Requirements

### Requirement: Fuzzy text scoring MUST rank matches deterministically across Rust and TSX
`fuzzyScore(text, query)` (and `fuzzy_score` in Rust) MUST return a score in `[0.0, 1.0]` ignoring case and common Latin diacritics, ranking exact matches above prefix matches, prefix matches above word-boundary/substring matches, and substring matches above ordered subsequences, returning `1.0` for empty queries and `0.0` for non-matches.

#### Scenario: Ranking commands by fuzzy query
- **WHEN** scoring `["Open settings", "Settings", "Git push"]` against `"set"` and `"gp"`
- **THEN** `"set"` ranks `"Settings"` above `"Open settings"` and excludes `"Git push"`, while `"gp"` matches `"Git push"` with score `> 0`

### Requirement: 2D spatial navigation MUST select the nearest candidate in direction
`nearestInDirection` / `spatialMove` (and Rust equivalents in `nsh-ui-behaviors`) MUST pick the nearest candidate box in the requested cardinal direction, preferring candidates inside the 45-degree cone along the primary axis and weighting lateral offset at 2x primary distance.

#### Scenario: Arrow right in a 2D grid picks the directly aligned neighbor over a closer diagonal item
- **WHEN** moving `Right` from a box at `(0, 0, 40, 40)` with candidates at `(60, 0, 40, 40)` (in-cone) and `(45, 50, 40, 40)` (off-cone)
- **THEN** `nearestInDirection` returns the key of `(60, 0, 40, 40)`

### Requirement: Shared `ListboxEngine` MUST unify filtering and highlight navigation
`ListboxEngine` (`nsh-ui-behaviors`) and `createListbox` (`src/behaviors/`) MUST manage filtered items (via `fuzzyScore` by default), highlighted key, disabled-item skipping, `Next`/`Prev`/`First`/`Last`/`PageUp`/`PageDown` navigation, and `real`/`virtual` focus mode, and TSX `combobox` and `select` MUST reuse it.

#### Scenario: Filtering updates visible options and skips disabled items during navigation
- **WHEN** a `ListboxEngine` filters by query and navigates `Next` past a disabled item
- **THEN** the disabled item is skipped and highlight lands on the next enabled matching item
