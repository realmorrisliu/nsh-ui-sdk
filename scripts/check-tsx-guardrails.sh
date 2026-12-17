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
    r"\b(?:const|let|var)\s*\{[^}]*\}\s*=\s*props\b",
    re.DOTALL,
)
COMPONENT_DESTRUCTURE_PARAM_RE = re.compile(
    r"\b(?:export\s+)?function\s+[A-Z][A-Za-z0-9_]*\s*(?:<[^>]*>)?\s*\(\s*\{",
    re.DOTALL,
)


def strip_comments_and_strings(source: str) -> str:
    """Replace JS/TS comments and string/template text with spaces while preserving line
    numbers and retaining executable `${...}` template interpolation expressions."""
    out = []
    i = 0
    n = len(source)
    # Stack of brace depths for active `${...}` template interpolations.
    interp_brace_depths: list[int] = []

    def consume_template_text(idx: int) -> int:
        while idx < n:
            ch = source[idx]
            if ch == "\\" and idx + 1 < n:
                out.append("\n" if source[idx + 1] == "\n" else "  ")
                idx += 2
            elif ch == "`":
                out.append(" ")
                return idx + 1
            elif ch == "$" and idx + 1 < n and source[idx + 1] == "{":
                out.append("  ")
                interp_brace_depths.append(0)
                return idx + 2
            else:
                out.append("\n" if ch == "\n" else " ")
                idx += 1
        return idx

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
        # Single/double quoted string literals
        if ch in ("'", '"'):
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
        # Template literal: strip static text, preserve `${...}` expressions
        if ch == "`":
            out.append(" ")
            i = consume_template_text(i + 1)
            continue
        # Track nested braces inside active `${...}` interpolation
        if interp_brace_depths:
            if ch == "{":
                interp_brace_depths[-1] += 1
            elif ch == "}":
                if interp_brace_depths[-1] == 0:
                    interp_brace_depths.pop()
                    out.append(" ")
                    i = consume_template_text(i + 1)
                    continue
                interp_brace_depths[-1] -= 1
        out.append(ch)
        i += 1
    return "".join(out)


def line_at(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


errors = []
files = sorted(list(src_dir.rglob("*.ts")) + list(src_dir.rglob("*.tsx")))

for path in files:
    raw = path.read_text(encoding="utf-8")
    cleaned = strip_comments_and_strings(raw)
    rel = path.relative_to(src_dir.parent)

    # 1. Ban DOM globals as standalone identifier references (not property accesses `.foo`,
    #    object literal keys `foo:`, or type/interface member declarations).
    for lineno, line in enumerate(cleaned.splitlines(), start=1):
        for m in DOM_RE.finditer(line):
            start, end = m.start(), m.end()
            before = line[:start].rstrip()
            after = line[end:].lstrip()
            if before.endswith(".") or before.endswith("?."):
                continue
            if after.startswith(":") or after.startswith("?:"):
                continue
            errors.append(
                f"{rel}:{lineno}: banned DOM global `{m.group(1)}` referenced in NSH TSX SDK"
            )

    # 2. Ban destructuring component `props` across single or multiple lines (`const { x } = props`).
    for m in PROPS_DESTRUCTURE_VAR_RE.finditer(cleaned):
        lineno = line_at(cleaned, m.start())
        errors.append(
            f"{rel}:{lineno}: destructuring `props` breaks fine-grained NSH reactivity; use `props.x` or `split(props, [...])`"
        )

    # 3. Ban destructuring props in PascalCase component parameter lists across single or multiple lines.
    for m in COMPONENT_DESTRUCTURE_PARAM_RE.finditer(cleaned):
        lineno = line_at(cleaned, m.start())
        errors.append(
            f"{rel}:{lineno}: destructuring component props parameter breaks NSH reactivity; accept `(props: ...)`"
        )

if errors:
    for err in errors:
        print(f"tsx-guardrails error: {err}", file=sys.stderr)
    sys.exit(1)

print(f"tsx-guardrails ok: scanned {len(files)} TS/TSX files (0 DOM globals, 0 props destructuring).")
PY
