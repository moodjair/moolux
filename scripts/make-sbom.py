#!/usr/bin/env python3
"""A CycloneDX 1.5 SBOM (JSON) of the Rust workspace, from Cargo.lock, on standard output.

    python3 scripts/make-sbom.py > build/sbom.cdx.json

Each package in the lock file becomes a component with its version, a purl, and (for crates
from the registry) the SHA-256 of the crate file that Cargo.lock records.
"""
import json
import re
import sys
import tomllib
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def components(lock):
    out = []
    for p in sorted(lock.get("package", []), key=lambda p: (p["name"], p["version"])):
        c = {
            "type": "library",
            "bom-ref": f"pkg:cargo/{p['name']}@{p['version']}",
            "name": p["name"],
            "version": p["version"],
            "purl": f"pkg:cargo/{p['name']}@{p['version']}",
        }
        if "checksum" in p:
            c["hashes"] = [{"alg": "SHA-256", "content": p["checksum"]}]
        # No source: a crate of this repository.
        if "source" not in p:
            c["type"] = "application"
            c["group"] = "moolux"
        out.append(c)
    return out


def main():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    version = (ROOT / "VERSION").read_text().strip()
    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "timestamp": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "component": {"type": "operating-system", "name": "MooLux", "version": version},
        },
        "components": components(lock),
    }
    json.dump(bom, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
