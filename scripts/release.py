"""Check a coordinated SDK release and resume interrupted crates.io uploads."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import time
from urllib.request import Request, urlopen


CRATES = {"nsh-ui-sdk", "nsh-ui-agent", "nsh-ui-behaviors", "nsh-agent-mcp"}
MANIFEST = "crates/Cargo.toml"


def check_versions(tag):
    version = json.loads(Path("nsh.json").read_text())["version"]
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag) or tag != f"v{version}":
        raise SystemExit(f"Expected stable SDK tag v{version}, got {tag}")
    meta = subprocess.check_output([
        "cargo", "metadata", "--manifest-path", MANIFEST, "--format-version", "1",
        "--locked", "--no-deps",
    ])
    packages = json.loads(meta)["packages"]
    versions = {p["name"]: p["version"] for p in packages}
    if versions != dict.fromkeys(CRATES, version):
        raise SystemExit(f"Unexpected workspace for {tag}: {versions}")
    for package in packages:
        for dep in package["dependencies"]:
            if dep["name"] in CRATES and dep["req"] != f"^{version}":
                raise SystemExit(f"{package['name']} requires {dep['name']} {dep['req']}")
    return version


def fetch(url):
    request = Request(url, headers={"User-Agent": "nsh-ui-sdk-release (github.com/realmorrisliu/nsh-ui-sdk)"})
    with urlopen(request, timeout=30) as response:
        return response.read()


def published(name, version, sha):
    # All four names share the same crates.io sparse index prefix.
    entries = fetch(f"https://index.crates.io/ns/h-/{name}").splitlines()
    entry = next((row for row in map(json.loads, entries) if row["vers"] == version), None)
    if entry is None:
        return False
    package = f"{name}-{version}"
    archive = fetch(f"https://static.crates.io/crates/{name}/{package}.crate")
    if entry["yanked"] or hashlib.sha256(archive).hexdigest() != entry["cksum"]:
        raise SystemExit(f"Yanked or invalid package: {package}")
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        info = json.load(tar.extractfile(f"{package}/.cargo_vcs_info.json"))
    if info["git"]["sha1"] != sha or info["git"].get("dirty"):
        raise SystemExit(f"{package} was not published from clean commit {sha}")
    print(f"Verified {package} at {sha}", flush=True)
    return True


def publish(version):
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    pending = [name for name in sorted(CRATES) if not published(name, version, sha)]
    if not pending:
        return
    # Cargo packages and verifies the complete selection, then uploads in dependency order.
    packages = [arg for name in pending for arg in ("-p", name)]
    subprocess.run([
        "cargo", "publish", "--manifest-path", MANIFEST, "--registry", "crates-io",
        "--locked", *packages,
    ], check=True)
    for attempt in range(7):
        pending = [name for name in pending if not published(name, version, sha)]
        if not pending:
            return
        if attempt < 6:
            time.sleep(10)
    raise SystemExit(f"Not yet visible on crates.io: {pending}. Re-run this release.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--publish", action="store_true")
    args = parser.parse_args()
    version = check_versions(args.tag)
    if args.publish:
        publish(version)
