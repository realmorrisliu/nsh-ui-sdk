#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BASELINE_FILE="${ROOT_DIR}/scripts/rust-source-size-baseline.txt"
MAX_LINES=1200

python3 - "${ROOT_DIR}" "${BASELINE_FILE}" "${MAX_LINES}" <<'PY'
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
baseline_path = pathlib.Path(sys.argv[2])
max_lines = int(sys.argv[3])

baselines = {}
if baseline_path.exists():
    for raw in baseline_path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            print(f"source-size error: malformed baseline line: {raw}", file=sys.stderr)
            sys.exit(1)
        baselines[parts[1]] = int(parts[0])

errors = []
rs_files = sorted(root.glob("crates/*/src/**/*.rs"))
seen = set()

for path in rs_files:
    rel = path.relative_to(root).as_posix()
    seen.add(rel)
    count = len(path.read_text(encoding="utf-8").splitlines())
    if rel in baselines:
        limit = baselines[rel]
        if count > limit:
            errors.append(
                f"{rel}: {count} lines exceeds baselined cap of {limit} (baselined files may only shrink)"
            )
    elif count > max_lines:
        errors.append(
            f"{rel}: {count} lines exceeds {max_lines}-line cap for new/unbaselined Rust source files"
        )

for rel in sorted(baselines):
    if rel not in seen:
        errors.append(f"stale baseline entry (file no longer exists): {rel}")

if errors:
    for err in errors:
        print(f"source-size error: {err}", file=sys.stderr)
    sys.exit(1)

print(
    f"source-size ok: checked {len(rs_files)} Rust source files "
    f"(cap={max_lines}, baselined={len(baselines)})."
)
PY
