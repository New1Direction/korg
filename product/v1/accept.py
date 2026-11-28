"""Exercise the reviewer kit offline, with a fresh HOME. Save a redacted result."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--report", type=Path, required=True, help="new JSON result file")
args = p.parse_args()
root = Path(__file__).resolve().parent
record = {"revision": (root / "REVISION").read_text().strip(), "tests": []}
with tempfile.TemporaryDirectory(prefix="kv1-", dir="/tmp") as td:
    w = Path(td)
    env = dict(os.environ, HOME=td, PYTHONDONTWRITEBYTECODE="1")

    def run(*cmd, rc=0):
        proc = subprocess.run(cmd, env=env, stdout=subprocess.PIPE, timeout=120)
        if proc.returncode != rc:
            raise RuntimeError(
                f"{Path(cmd[0]).name}: expected {rc}, got {proc.returncode}"
            )
        return proc.stdout

    bindir = Path(run(sys.executable, root / "install-review.py").decode().strip())
    gov = bindir / "governor"
    record["governor_sha256"] = hashlib.sha256(gov.read_bytes()).hexdigest()
    record["version"] = run(gov, "--version").decode().strip()
    if record["version"] != "governor 1.0.0-rc.2":
        raise ValueError("unexpected release version")
    record["tests"].append("checksummed fresh-HOME install")
    sibling = w / "upgraded"
    run(sys.executable, root / "install-review.py", "--prefix", sibling)
    run(sys.executable, root / "install-review.py", "--prefix", sibling, rc=1)
    if (sibling / "governor").read_bytes() != gov.read_bytes():
        raise ValueError("side-by-side install mismatch")
    import shutil

    shutil.rmtree(sibling)
    if sibling.exists() or not gov.is_file():
        raise ValueError("version-specific removal failed")
    record["tests"].append(
        "side-by-side install, occupied prefix refusal and isolated removal"
    )
    d = w / "case"
    run(sys.executable, root / "demo.py", "--governor", gov, "--out", d)
    record["tests"].append(
        "allowlist trip, governed agent, witnessed termination, lost append receipt recovered, epoch closed"
    )

    def audit(case, bundle, expected, rc=0):
        claims = json.loads(
            run(
                bindir / "governor-audit",
                "--bundle",
                bundle,
                "--control",
                d / "control",
                "--format",
                "json",
                rc=rc,
            )
        )["claims"]
        for key, verdict in expected.items():
            if claims[key]["verdict"] != verdict:
                raise AssertionError((case, key, claims[key]))
        record["tests"].append(case)

    ok = {
        "history": "accepted",
        "terminal": "accepted",
        "issuance": "accepted",
        "open_effect": "accepted",
        "final_effect": "accepted",
        "closure": "accepted",
        "agreement": "accepted",
        "run_effect": "conditional",
        "admins": "unestablished",
        "writers": "unestablished",
        "loaded": "unestablished",
        "storage": "unestablished",
        "image": "unestablished",
    }
    bundle = d / "bundle"
    audit("scoped offline verdicts", bundle, ok)
    (bundle / "observation.json").unlink()
    audit(
        "missing observation preserves independently recovered effect",
        bundle,
        dict(ok, issuance="unestablished", run_effect="unestablished"),
    )
    (bundle / "journal.jsonl").unlink()
    audit(
        "absent journal preserves witness receipt and resource effect",
        bundle,
        {"history": "unestablished", "terminal": "accepted", "open_effect": "accepted"},
    )
    inventory = bundle / "inventory.json"
    v = json.loads(inventory.read_bytes())
    v["signature"] = "00" * 64
    inventory.write_text(json.dumps(v))
    audit(
        "damaged owner signature leaves open receipt usable",
        bundle,
        {
            "closure": "contradicted",
            "open_effect": "accepted",
            "agreement": "unestablished",
        },
        rc=1,
    )
with args.report.open("x") as f:
    json.dump(record, f, indent=2)
    f.write("\n")
print("Local workflow passed. Report:", args.report)
