# ThinkSmart Systems standard task runner for nsh-ui-sdk

set shell := ["bash", "-euo", "pipefail", "-c"]

manifest := "crates/Cargo.toml"

# List available recipes
default:
    @just --list

# Check Rust formatting across the workspace
fmt-check:
    cargo fmt --manifest-path {{manifest}} --all -- --check

# Format all Rust crates
fmt:
    cargo fmt --manifest-path {{manifest}} --all

# Verify crate dependency DAG and #![forbid(unsafe_code)] boundaries
arch-check:
    ./scripts/check-rust-architecture.sh

# Enforce 1,200-line cap on Rust source files (ratcheted baseline)
source-size:
    ./scripts/check-rust-source-size.sh

# Verify TSX SDK has zero DOM globals and zero component props destructuring
tsx-guardrails:
    ./scripts/check-tsx-guardrails.sh

# Verify website/index.html versions stay in sync with nsh.json and crates/nsh-ui-sdk/Cargo.toml
website-version-check:
    ./scripts/check-website-version.sh

# Run clippy across all targets and features with warnings denied
clippy:
    cargo clippy --manifest-path {{manifest}} --workspace --all-targets --all-features --locked -- -D warnings

# Run all Rust workspace tests and no-default-features check
test:
    cargo test --manifest-path {{manifest}} --workspace --all-features --locked
    cargo check --manifest-path {{manifest}} --workspace --no-default-features --locked

# Check standalone fuzz targets compile
fuzz-check:
    cargo check --manifest-path fuzz/Cargo.toml --locked

# Typecheck, test, and run bounded simulation on Quint formal specs
formal-check:
    @if command -v quint >/dev/null 2>&1; then \
      QUINT="quint"; \
    else \
      QUINT="npx -y @informalsystems/quint@0.35.0"; \
    fi; \
    $QUINT typecheck formal/agent_guardrails.qnt && \
    $QUINT test --backend=typescript formal/agent_guardrails.qnt && \
    $QUINT run --backend=typescript --max-steps=25 --max-samples=200 --invariant=invAll formal/agent_guardrails.qnt

# Run TSX typecheck and showcase contract tests (requires `nsh` CLI)
test-tsx: tsx-guardrails
    cd examples/showcase && nsh check && nsh test

# Audit dependencies with cargo-deny
deny:
    cargo deny --manifest-path {{manifest}} check

# Run vendored ast-grep rule tests and scan Rust + TSX sources
ast-check:
    @if command -v ast-grep >/dev/null 2>&1; then \
      AST_GREP="ast-grep"; \
    else \
      AST_GREP="npx -y --package @ast-grep/cli@0.51.4 ast-grep"; \
    fi; \
    $AST_GREP test -c ast-grep/sgconfig.yml && \
    $AST_GREP scan -c ast-grep/sgconfig.yml crates/ src/

# Run full local verification suite
check: fmt-check source-size arch-check tsx-guardrails website-version-check clippy test fuzz-check deny
