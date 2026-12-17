#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

python3 - "${ROOT_DIR}/src" <<'PY'
import pathlib
import re
import sys

src_dir = pathlib.Path(sys.argv[1])

BANNED_DOM_GLOBALS = (
    "window",
    "document",
    "HTMLElement",
    "localStorage",
    "sessionStorage",
    "navigator",
    "eval",
)

DOM_RE = re.compile(r"\b(" + "|".join(BANNED_DOM_GLOBALS) + r")\b")
PROPS_DESTRUCTURE_VAR_RE = re.compile(
    r"\b(?:const|let|var)\s*\{[^}]*\}\s*=\s*props\b"
)
COMPONENT_DESTRUCTURE_PARAM_RE = re.compile(
    r"\b(?:export\s+)?function\s+[A-Z][A-Za-z0-9_]*\s*(?:<[^>]*>)?\s*\(\s*\{"
)


def strip_comments_and_strings(source: str) -> str:
    """Replace JS/TS comments and string literals with spaces while preserving line numbers."""
    out = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        # Line comment
        if ch == "/" and nxt == "/":
            out.append("  ")
            i += 2
            while i < n and source[i] != "\n":
                out.append(" ")
                i += 1
            continue
        # Block comment
        if ch == "/" and nxt == "*":
            out.append("  ")
            i += 2
            while i < n and not (source[i] == "*" and i + 1 < n and source[i + 1] == "/"):
                out.append("\n" if source[i] == "\n" else " ")
                i += 1
            if i < n:
                out.append("  ")
                i += 2
            continue
        # String literals (', ", `)
        if ch in ("'", '"', "`"):
            quote = ch
            out.append(" ")
            i += 1
            while i < n and source[i] != quote:
                if source[i] == "\\" and i + 1 < n:
                    out.append("\n" if source[i + 1] == "\n" else "  ")
                    i += 2
                else:
                    out.append("\n" if source[i] == "\n" else " ")
                    i += 1
            if i < n:
                out.append(" ")
                i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out)


errors = []
files = sorted(list(src_dir.rglob("*.ts")) + list(src_dir.rglob("*.tsx")))

for path in files:
    raw = path.read_text(encoding="utf-8")
    cleaned = strip_comments_and_strings(raw)
    rel = path.relative_to(src_dir.parent)

    for lineno, line in enumerate(cleaned.splitlines(), start=1):
        # 1. Ban DOM globals as standalone identifier references (not property accesses `.foo`,
        #    object literal keys `foo:`, or type/interface member declarations).
        for m in DOM_RE.finditer(line):
            start, end = m.start(), m.end()
            before = line[:start].rstrip()
            after = line[end:].lstrip()
            if before.endswith(".") or before.endswith("?."):
                continue
            if after.startswith(":") or after.startswith("?:"):
                continue
            # Allow declaration names like `const window = ...`? No, disallow DOM global names.
            errors.append(
                f"{rel}:{lineno}: banned DOM global `{m.group(1)}` referenced in NSH TSX SDK"
            )

        # 2. Ban destructuring component `props` (`const { x } = props`).
        if PROPS_DESTRUCTURE_VAR_RE.search(line):
            errors.append(
                f"{rel}:{lineno}: destructuring `props` breaks fine-grained NSH reactivity; use `props.x` or `split(props, [...])`"
            )

        # 3. Ban destructuring props in PascalCase component parameter lists (`function Foo({ a })`).
        if COMPONENT_DESTRUCTURE_PARAM_RE.search(line):
            errors.append(
                f"{rel}:{lineno}: destructuring component props parameter breaks NSH reactivity; accept `(props: ...)`"
            )

if errors:
    for err in errors:
        print(f"tsx-guardrails error: {err}", file=sys.stderr)
    sys.exit(1)

print(f"tsx-guardrails ok: scanned {len(files)} TS/TSX files (0 DOM globals, 0 props destructuring).")
PY
