#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

python3 - "${ROOT_DIR}" <<'PY'
import json
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
nsh_json_path = root / "nsh.json"
cargo_toml_path = root / "crates" / "nsh-ui-sdk" / "Cargo.toml"
website_html_path = root / "website" / "index.html"

nsh_data = json.loads(nsh_json_path.read_text(encoding="utf-8"))
sdk_version = nsh_data.get("version")
nsh_constraint = nsh_data.get("nsh")

if not isinstance(sdk_version, str) or not sdk_version:
    print(f"website-version error: missing 'version' in {nsh_json_path}", file=sys.stderr)
    sys.exit(1)

if not isinstance(nsh_constraint, str):
    print(f"website-version error: missing 'nsh' in {nsh_json_path}", file=sys.stderr)
    sys.exit(1)

nsh_minor_match = re.search(r"(\d+\.\d+)", nsh_constraint)
if not nsh_minor_match:
    print(
        f"website-version error: could not parse major.minor from nsh.json 'nsh': {nsh_constraint!r}",
        file=sys.stderr,
    )
    sys.exit(1)
nsh_minor = nsh_minor_match.group(1)

cargo_text = cargo_toml_path.read_text(encoding="utf-8")


def parse_cargo_versions(text: str):
    try:
        import tomllib  # Python 3.11+

        data = tomllib.loads(text)
        crate_ver = data.get("package", {}).get("version")
        dep = data.get("dependencies", {}).get("nsh-core")
        if isinstance(dep, dict):
            nsh_core_ver = dep.get("version")
        else:
            nsh_core_ver = dep
        return crate_ver, nsh_core_ver
    except ModuleNotFoundError:
        section = None
        crate_ver = None
        nsh_core_ver = None
        for raw in text.splitlines():
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            if line.startswith("[") and line.endswith("]"):
                section = line[1:-1].strip()
                continue
            if section == "package":
                m = re.match(r'^version\s*=\s*"([^"]+)"$', line)
                if m:
                    crate_ver = m.group(1)
            elif section == "dependencies":
                m = re.match(r'^nsh-core\s*=\s*"([^"]+)"$', line)
                if m:
                    nsh_core_ver = m.group(1)
                else:
                    m2 = re.match(r'^nsh-core\s*=\s*\{.*version\s*=\s*"([^"]+)"', line)
                    if m2:
                        nsh_core_ver = m2.group(1)
        return crate_ver, nsh_core_ver


crate_version, nsh_core_version = parse_cargo_versions(cargo_text)
if not isinstance(crate_version, str) or not crate_version:
    print(f"website-version error: missing package.version in {cargo_toml_path}", file=sys.stderr)
    sys.exit(1)
if not isinstance(nsh_core_version, str) or not nsh_core_version:
    print(
        f"website-version error: missing dependencies.nsh-core in {cargo_toml_path}",
        file=sys.stderr,
    )
    sys.exit(1)

errors = []

if sdk_version != crate_version:
    errors.append(
        f"version mismatch: nsh.json has {sdk_version!r} but crates/nsh-ui-sdk/Cargo.toml has {crate_version!r}"
    )

if not (nsh_core_version == nsh_minor or nsh_core_version.startswith(f"{nsh_minor}.")):
    errors.append(
        f"nsh compatibility mismatch: nsh.json targets {nsh_constraint!r} (minor {nsh_minor}) "
        f"but crates/nsh-ui-sdk/Cargo.toml depends on nsh-core {nsh_core_version!r}"
    )

html = website_html_path.read_text(encoding="utf-8")

expected_badge = f"v{sdk_version} · nsh {nsh_minor}"
badge_matches = re.findall(r'<span\s+class="badge">([^<]+)</span>', html)
if not badge_matches:
    errors.append("website/index.html is missing a <span class=\"badge\">...</span> version badge")
elif expected_badge not in badge_matches:
    errors.append(
        f"website/index.html badge mismatch: expected {expected_badge!r}, found {badge_matches!r}"
    )

nsh_core_refs = re.findall(r"nsh-core\s+([0-9]+\.[0-9]+(?:\.[0-9]+)?)", html)
if not nsh_core_refs:
    errors.append("website/index.html has no 'nsh-core <version>' references")
else:
    mismatched = [v for v in nsh_core_refs if v != nsh_core_version]
    if mismatched:
        errors.append(
            f"website/index.html nsh-core version drift: expected {nsh_core_version!r}, "
            f"found mismatched {mismatched!r} (all: {nsh_core_refs!r})"
        )

if errors:
    for err in errors:
        print(f"website-version error: {err}", file=sys.stderr)
    sys.exit(1)

print(
    f"website-version ok: badge={expected_badge!r}, "
    f"nsh-core={nsh_core_version!r} ({len(nsh_core_refs)} references in website/index.html)."
)
PY
