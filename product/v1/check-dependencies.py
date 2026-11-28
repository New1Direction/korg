"""Query OSV for registry versions in the two locked governor target trees."""

import json
import subprocess
import urllib.request
from pathlib import Path

root = Path(__file__).resolve().parents[2]
packages = set()
for target in ["aarch64-apple-darwin", "x86_64-unknown-linux-musl"]:
    rows = subprocess.check_output(
        [
            "cargo",
            "tree",
            "--locked",
            "-p",
            "governor",
            "--target",
            target,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=root,
        text=True,
    )
    for row in rows.splitlines():
        if " (/" not in row:
            name, version = row.split()[:2]
            packages.add((name, version[1:]))
items = sorted(packages)
matches = []
for i in range(0, len(items), 80):
    batch = items[i : i + 80]
    queries = [
        dict(package=dict(name=n, ecosystem="crates.io"), version=v) for n, v in batch
    ]
    req = urllib.request.Request(
        "https://api.osv.dev/v1/querybatch",
        json.dumps({"queries": queries}).encode(),
        {"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=60) as response:
        results = json.load(response)["results"]
    for (name, version), result in zip(batch, results, strict=True):
        if result.get("vulns"):
            matches.append(
                dict(
                    name=name,
                    version=version,
                    advisories=[v["id"] for v in result["vulns"]],
                )
            )
print(json.dumps(dict(registry_packages_checked=len(items), matches=matches), indent=2))
