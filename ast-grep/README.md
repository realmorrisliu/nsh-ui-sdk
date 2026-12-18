# ThinkSmart Systems `ast-grep` Rule Pack

Org-level `ast-grep` (`sg`) static-lint and codemod foundation for ThinkSmart Systems repositories (`alan`, `cadio`, `m3`, `slowpage`, `nsh-ui-sdk`).

These rules replace fragile `bash + grep` / regex guardrails with syntax-aware tree-sitter AST checks that automatically ignore comments, string literals, property names, and `#[cfg(test)]` test code.

## Rule Catalog

| Rule ID | File | Language | Severity | Purpose |
| --- | --- | --- | --- | --- |
| `rust-no-std-hashmap` | [rules/rust/no-std-hashmap.yml](rules/rust/no-std-hashmap.yml) | Rust | `error` | Ban `std::collections::{HashMap, HashSet}` in deterministic code (K0); prefer `BTreeMap`/`BTreeSet` or a deterministic hasher. |
| `rust-no-prod-unwrap-expect` | [rules/rust/no-prod-unwrap-expect.yml](rules/rust/no-prod-unwrap-expect.yml) | Rust | `error` | Flag `.unwrap()` and `.expect(...)` in production code (automatically excludes `#[cfg(test)]` modules, `#[test]` functions, and test/bench/example paths). |
| `rust-no-println-in-lib` | [rules/rust/no-println-in-lib.yml](rules/rust/no-println-in-lib.yml) | Rust | `warning` | Flag `println!`/`eprintln!` in library crates (excludes `src/main.rs`, `src/bin/**`, and test code); prefer `tracing::*`. |
| `tsx-no-dom-globals` | [rules/tsx/no-dom-globals.yml](rules/tsx/no-dom-globals.yml) | TSX / TS | `error` | Ban browser DOM globals (`window`, `document`, `localStorage`, `sessionStorage`, `navigator`, `HTMLElement`) in Longbridge NSH TSX/TS without flagging `.window` property accesses or `{ document: ... }` object keys. |
| `tsx-no-props-destructure` | [rules/tsx/no-props-destructure.yml](rules/tsx/no-props-destructure.yml) | TSX / TS | `error` | Ban `const { ... } = props` and destructured parameters in PascalCase components (`function Foo({ a })`, `const Foo = ({ a }) => ...`) that break fine-grained NSH reactivity. |

## Installing `ast-grep`

Install `sg` / `ast-grep` via your preferred package manager:

```bash
# macOS (Homebrew)
brew install ast-grep

# Rust (Cargo)
cargo install ast-grep --locked

# Zero-install fallback (Node.js)
npx -y --package @ast-grep/cli ast-grep --version
```

> Note: On macOS/Linux systems where `sg` is also shadowed by the system `newgrp`/`sg` utility, invoke `ast-grep` directly.

## Usage

### 1. Run Rule Tests (`sg test`)

Verify all rules and snapshot baselines from `ast-grep/`:

```bash
cd ast-grep
sg test
# or via the repo justfile:
just ast-test
```

When adding or refining a rule, update snapshots explicitly and review the diff:

```bash
cd ast-grep
sg test --update-all
```

### 2. Scan a Repository (`sg scan`)

Scan any ThinkSmart repository using the org config directly (no copy-paste required):

```bash
# Scan an entire repo from its root
sg scan -c ../skills/ast-grep/sgconfig.yml .

# Scan only Rust crates
sg scan -c ../skills/ast-grep/sgconfig.yml crates/

# Scan only NSH TSX/TS sources
sg scan -c ../skills/ast-grep/sgconfig.yml src/

# Run a single rule ad hoc
sg scan -r ../skills/ast-grep/rules/rust/no-std-hashmap.yml crates/

# Machine-readable output for CI
sg scan -c ../skills/ast-grep/sgconfig.yml --json=compact crates/
```

### 3. Inline Suppression (When Justified)

For a rare, audited exception (e.g., an explicitly justified invariant), suppress a single line with a reason comment:

```rust
// ast-grep-ignore: rust-no-prod-unwrap-expect -- static regex compiled from literal
let re = Regex::new(r"^[a-z]+$").expect("valid static regex");
```

## Migration Guide: From `bash + grep` to `ast-grep`

ThinkSmart repos currently enforce several invariants via shell/Python regex scripts (such as `scripts/check-tsx-guardrails.sh` or `scripts/check-deterministic-collections.sh`). Migrate progressively in four low-risk steps:

1. **Shadow run alongside the existing script**:
   Add `sg scan -c <path-to-skills>/ast-grep/sgconfig.yml <paths>` as a non-blocking step or local check and compare its findings against the legacy script.
   - Verify false positives drop to zero (comments, strings, `props.window`, and `#[cfg(test)]` blocks are ignored by AST structure rather than ad-hoc stripping).
   - Catch any real violations the regex missed (e.g. multi-line `use std::{\n  collections::HashMap\n};` or arrow-function component destructuring `const Card = ({ title }) => ...`).
2. **Add per-repo overrides if needed**:
   If a repo has intentional exclusions (for example, a CLI crate or legacy baseline file), create a thin local `sgconfig.yml` in the product repo that points `ruleDirs` at a vendored/synced subset or sets `ruleOverrides` / `ignores` for that repo.
3. **Wire into `justfile` and CI**:
   Replace the regex check in `justfile` and `.github/workflows/ci.yml` with `sg scan` (pinning the `ast-grep` version in CI for reproducibility).
4. **Retire the legacy regex script**:
   Once CI is green on `ast-grep`, delete the superseded `bash + grep` script and keep the rule tests here as the org-wide SSOT.
