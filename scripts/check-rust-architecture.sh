#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="${ROOT_DIR}/crates/Cargo.toml"

python3 - "${ROOT_DIR}" "${MANIFEST}" <<'PY'
import json
import pathlib
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
manifest = sys.argv[2]

meta = json.loads(
    subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--manifest-path",
            manifest,
            "--format-version",
            "1",
            "--all-features",
            "--locked",
        ],
        text=True,
    )
)

packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
name_to_id = {p["name"]: p["id"] for p in meta["packages"] if p["id"] in meta["workspace_members"]}

BANNED_UI_PREFIXES = (
    "nsh-core",
    "nsh-base",
    "nsh-macros",
    "ely-nsh-base",
    "nsh-platform",
    "objc",
    "cocoa",
    "core-graphics",
    "appkit",
    "wgpu",
    "winit",
    "gpui",
    "gtk",
)

HEADLESS_CRATES = ("nsh-ui-behaviors", "nsh-ui-agent", "nsh-agent-mcp")

errors = []

for crate in HEADLESS_CRATES:
    cid = name_to_id.get(crate)
    if cid is None:
        errors.append(f"missing expected workspace crate: {crate}")
        continue

    # Traverse non-dev dependency graph (normal + build).
    visited = set()
    stack = [cid]
    while stack:
        cur = stack.pop()
        if cur in visited:
            continue
        visited.add(cur)
        node = nodes.get(cur)
        if not node:
            continue
        for dep in node.get("deps", []):
            kinds = dep.get("dep_kinds", [])
            is_non_dev = any(k.get("kind") in (None, "build") for k in kinds) if kinds else True
            if not is_non_dev:
                continue
            dep_id = dep["pkg"]
            dep_name = packages[dep_id]["name"]
            if any(dep_name == p or dep_name.startswith(p + "-") for p in BANNED_UI_PREFIXES):
                errors.append(
                    f"headless crate `{crate}` transitively depends on banned UI/host crate `{dep_name}`"
                )
            stack.append(dep_id)

# Verify `#![forbid(unsafe_code)]` on the 3 zero-unsafe crates.
FORBID_UNSAFE_FILES = (
    root / "crates/nsh-ui-behaviors/src/lib.rs",
    root / "crates/nsh-agent-mcp/src/lib.rs",
    root / "crates/nsh-agent-mcp/src/main.rs",
    root / "crates/nsh-ui-sdk/src/lib.rs",
)
for path in FORBID_UNSAFE_FILES:
    text = path.read_text(encoding="utf-8")
    if "#![forbid(unsafe_code)]" not in text:
        errors.append(f"{path.relative_to(root)} is missing #![forbid(unsafe_code)]")

if errors:
    for err in errors:
        print(f"arch-check error: {err}", file=sys.stderr)
    sys.exit(1)

print(
    f"arch-check ok: verified zero UI/host deps for {', '.join(HEADLESS_CRATES)} "
    f"and #![forbid(unsafe_code)] on {len(FORBID_UNSAFE_FILES)} crate roots."
)
PY
