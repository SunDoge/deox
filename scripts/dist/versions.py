"""Validate the workspace release and align path dependencies outside it."""

import argparse
import re
import tomllib

from package import ROOT, VERSION


def check_versions(*, sync=False):
    # release-plz updates the workspace lockfile. The SDK examples are
    # independent workspaces, one of which needs a separate Plico checkout.
    # Only change the versions of local workspace dependencies in those locks.
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    local = {p["name"]: p["version"] for p in lock["package"] if "source" not in p}
    if set(local.values()) != {VERSION}:
        raise SystemExit(f"Cargo.lock does not match the workspace version {VERSION}")
    config = tomllib.loads((ROOT / "release-plz.toml").read_text())
    package = next(p for p in config["package"] if p["name"] == "deox")
    if {"deox", *package["changelog_include"]} != set(local):
        raise SystemExit("Update the workspace package list in release-plz.toml")
    log = (ROOT / "CHANGELOG.md").read_text()
    heading = re.search(r"^## \[?(\d[^\]\s]*)", log, re.MULTILINE)
    if not heading or heading[1] != VERSION:
        raise SystemExit(f"Expected {VERSION} as the newest release in CHANGELOG.md")

    for example in ("bridge", "bridge/plico", "tokio"):
        path = ROOT / "examples" / example / "Cargo.lock"
        text = path.read_text()
        blocks = text.split("[[package]]")
        for i, dep in enumerate(tomllib.loads(text)["package"], 1):
            if "source" in dep or dep["name"] not in local or dep["version"] == VERSION:
                continue
            if not sync:
                raise SystemExit(
                    f"Stale {path.relative_to(ROOT)}. Run python3 -B scripts/dist/versions.py --sync"
                )
            old = f'version = "{dep["version"]}"'
            if blocks[i].count(old) != 1:
                raise SystemExit(f"Unexpected Cargo.lock entry for {dep['name']} in {path}")
            blocks[i] = blocks[i].replace(old, f'version = "{VERSION}"')
        updated = "[[package]]".join(blocks)
        if updated != text:
            path.write_text(updated)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sync", action="store_true", help="write the example lockfiles")
    check_versions(sync=parser.parse_args().sync)
    print(f"v{VERSION}")
