"""Assess retained claims for one challenged append offline on Apple Silicon."""

import argparse
import errno
import gzip
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

from calculus import HERE, evaluate

ROOT = HERE.parents[1]
OP = ROOT / "research/operational"
REVIEW = "1c13c07cf10ae80c32aa2e6dbef2c9ede2af463d"
IMAGE = "a5a76f71b2b462552528d826787d00cf0a70448c8c12542e77f7840b90b0a573"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def blob(revision, name):
    return subprocess.check_output(
        ["git", "cat-file", "blob", revision + ":" + name], cwd=ROOT
    )


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def proof(key, evidence):
    name = {"expiry_proof": "expiry", "available_proof": "one-use", "affine": "lean"}[
        key
    ]
    if key == "affine":
        filename = "lean.txt"
        for path in [
            "research/transaction/Transaction.lean",
            "research/one-use/OneUse.lean",
            "research/arm64-expiry/Expiry.lean",
            "spec/korg-ledger-v1/lean/Resource.lean",
        ]:
            require(
                (ROOT / path).read_bytes() == blob(REVIEW, path),
                "changed transaction proof source " + path,
            )
    else:
        filename = name + "-replay.json"
        descriptor = "assurance/" + name + ".json"
        data = (ROOT / descriptor).read_bytes()
        require(
            data == blob(REVIEW, descriptor),
            "descriptor differs from reviewed revision",
        )
        artifact = json.loads(data)
        for path, pin in artifact["inputs"].items():
            require(
                sha(blob(pin["revision"], path)) == pin["sha256"],
                "registered input mismatch",
            )
    data = (evidence / filename).read_bytes()
    require(
        data == blob(REVIEW, "research/operational/review/" + filename),
        "changed retained proof record",
    )
    if key == "affine":
        return (
            "retained Lean acceptance of Transaction.affine and Transaction.later_fetch"
        )
    record = json.loads(data)
    require(
        record["formal_proof_independently_replayed"] == "passed",
        "no successful proof record",
    )
    return {
        "record": "retained replay",
        "symbol": artifact["symbol"]["name"],
        "bytes": artifact["symbol"]["bytes_le"],
        "image": artifact["executable_sha256"],
        "theorems": artifact["proof"]["hol4_theorems"],
    }


def native(exe, *args):
    try:
        proc = subprocess.run(
            [exe, "evidence", *args], check=False, capture_output=True, timeout=60
        )
    except subprocess.TimeoutExpired as err:
        raise MissingSupport("native verifier unavailable: timeout") from err
    if proc.returncode < 0:
        raise MissingSupport("native verifier interrupted")
    require(
        proc.returncode in (0, 1, 2) and proc.stdout,
        "verifier rejected input or invocation",
    )
    return json.loads(proc.stdout)


def collect(args, work):
    facts = {}

    def check(key, fn):
        try:
            detail = fn()
            facts[key] = ("accepted", detail)
            return detail
        except MissingSupport as err:
            facts[key] = ("unestablished", str(err))
        except FileNotFoundError as err:
            facts[key] = ("unestablished", "missing " + Path(err.filename).name)
        except (
            KeyError,
            ValueError,
            TypeError,
            OSError,
            subprocess.SubprocessError,
        ) as err:
            facts[key] = ("contradicted", str(err))

    installed = getattr(args, "installed_verifier", None)
    if installed is None:
        for key in ("expiry_proof", "available_proof", "affine"):
            check(key, lambda key=key: proof(key, args.proof_records))

        def image():
            with args.image.open("rb") as stream:
                actual = hashlib.file_digest(stream, "sha256").hexdigest()
            require(actual == IMAGE, "candidate image digest mismatch")
            return actual

        check("image", image)
        # Only the reviewed verifier runs, even when the supplied candidate differs.
        exe = work / "governor"
        with (
            gzip.open(ROOT / "research/one-use/governor-arm64-darwin.gz", "rb") as src,
            exe.open("wb") as dst,
        ):
            shutil.copyfileobj(src, dst)
        require(
            sha(exe.read_bytes()) == IMAGE, "trusted verifier distribution is damaged"
        )
        exe.chmod(0o500)

    else:
        # The reviewer installs this executable with the audit tool, outside both input directories.
        exe = installed
        if not exe.is_file() or not os.access(exe, os.X_OK):
            raise ValueError("installed governor verifier unavailable")
        for key in ("expiry_proof", "available_proof", "affine", "image"):
            facts[key] = (
                "unestablished",
                "optional historical assurance package omitted",
            )

    # Freeze each file or its absence once. Independently acquired exports need
    # no cross-directory atomicity; their signed identities are compared later.
    failures = {}
    for folder, names in {
        "control": ["trust.json", "grant.json", "policy.json"],
        "bundle": [
            "certificate.json",
            "witness.json",
            "journal.jsonl",
            "observation.json",
            "inventory.json",
            "recovered.json",
            "launcher.json",
        ],
    }.items():
        (work / folder).mkdir()
        for name in names:
            src = getattr(args, folder) / name
            try:
                fd = os.open(src, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
                with os.fdopen(fd, "rb") as stream:
                    require(
                        stat.S_ISREG(os.fstat(fd).st_mode),
                        "expected regular evidence: " + name,
                    )
                    data = stream.read(4 * 1024 * 1024 + 1)
                require(len(data) <= 4 * 1024 * 1024, "oversized research evidence")
                (work / folder / name).write_bytes(data)
            except (OSError, ValueError) as err:
                failures[folder, name] = err

    def snapshot(folder, name):
        if (folder, name) in failures:
            raise failures[folder, name]
        return work / folder / name

    def trust():
        return read(snapshot("control", "trust.json"))

    def control(name):
        path = snapshot("control", name + ".json")
        require(
            sha(path.read_bytes()) == trust()[name + "_sha256"],
            "control digest mismatch: " + name,
        )
        return path

    def bundle(name):
        return snapshot("bundle", name)

    def gov(witness):
        t = trust()
        if witness:
            file = bundle("witness.json")
            # The existing API requires a row stream. Use zero rows for the isolated
            # receipt check and inspect only authenticated header/receipt predicates.
            journal = work / "zero-rows"
            journal.touch()
        else:
            journal = bundle("journal.jsonl")
            try:
                file = bundle("certificate.json")
            except FileNotFoundError:
                file = work / "embedded-certificate.json"
                file.write_text(json.dumps(read(bundle("witness.json"))["certificate"]))
        result = native(
            exe,
            "audit",
            "--run-id",
            t["run"],
            "--expected-policy",
            control("policy"),
            "--trusted-signer",
            t["pins"]["signer"],
            "--trusted-witness",
            t["pins"]["witness"],
            "--journal",
            journal,
            "--receipt" if witness else "--certificate",
            file,
        )
        if witness:
            for predicate in (
                "authenticity",
                "roles_match",
                "run_identity_binding",
                "policy_binding",
                "same_checkpoint",
                "witness_consistency",
            ):
                require(result[predicate] is True, "invalid receipt: " + predicate)
            if not result["finalization_claim"]:
                raise MissingSupport("witness acknowledged a nonterminal prefix")
        else:
            require(
                result["status"] != "invalid",
                "invalid checkpoint, chain, policy or signer",
            )
            if (
                not result["journal_covers_certificate"]
                or not result["finalization_claim"]
            ):
                raise MissingSupport("journal does not cover a terminal checkpoint")
        return {
            "policy": (read(file)["certificate"] if witness else read(file))["header"][
                "context"
            ]["policy"],
            "rows": result["certificate_count"],
            "journal_rows_checked": result["journal_rows_checked"],
            "termination": result["termination_claim"],
            "tip": (read(file)["certificate"] if witness else read(file))["header"][
                "tip"
            ],
        }

    history = check("history", lambda: gov(False))
    terminal = check("terminal", lambda: gov(True))
    if history and terminal:

        def same_checkpoint():
            require(
                read(bundle("certificate.json"))
                == read(bundle("witness.json"))["certificate"],
                "authenticated terminal certificates disagree",
            )
            return "same signed terminal checkpoint"

        check("checkpoint_agreement", same_checkpoint)

    def resource(*flags):
        t = trust()
        grant = control("grant")
        g = read(grant)["body"]
        require(
            (g["run_id"], g["resource"], g["holder"], g["owner"])
            == (t["run"], t["resource"], t["pins"]["holder"], t["pins"]["owner"]),
            "wrong resource context",
        )
        return native(
            exe,
            "resource",
            "audit",
            "--expected-grant",
            grant,
            "--trusted-owner",
            t["pins"]["owner"],
            *flags,
        )

    def issuance():
        r = resource(
            "--decision-observation",
            bundle("observation.json"),
            "--trusted-decision-witness",
            trust()["pins"]["observer"],
        )
        require(r.get("witnessed_authorization_decision"), "invalid grant observation")
        return "observer acknowledged exact approved grant"

    check("issuance", issuance)

    def effect(name, closed=False):
        path = bundle(name)
        r = resource("--inventory", path)
        require(
            r.get("authenticated_resource_inventory"),
            "invalid owner inventory, grant or signature",
        )
        if closed:
            if not r["authenticated_closure"]:
                raise MissingSupport("authenticated snapshot has no closure")
            return r["inventory_id"]
        if not r["independently_verified_committed_effect"]:
            raise MissingSupport("authenticated snapshot has no effect")
        require(
            name != "recovered.json" or read(path)["body"]["closure"] is None,
            "expected open recovery snapshot",
        )
        e = r["effect"]
        require(
            e["request_id"] == trust()["challenge"] and e["value"] == 17,
            "signed effect mismatches challenge",
        )
        return e

    opened = check("open_effect", lambda: effect("recovered.json"))
    final = check("final_effect", lambda: effect("inventory.json"))
    closed = check("closure", lambda: effect("inventory.json", True))
    if opened and closed:

        def same():
            before = read(bundle("recovered.json"))["body"]["object"]
            after = read(bundle("inventory.json"))["body"]["object"]
            require(
                all(
                    before[key] == after[key]
                    for key in ("grant", "consumed", "item", "receipt")
                ),
                "authenticated generations contain different effects or receipts",
            )
            return opened["transaction"]

        check("agreement", same)

    if history and (opened or final):

        def same_policy():
            t = trust()
            roles = [
                t["pins"][key]
                for key in ("owner", "holder", "observer", "signer", "witness")
            ]
            require(
                len(set(roles)) == len(roles), "overlapping role pins for joined claim"
            )
            require(
                read(control("grant"))["body"]["governor_policy"] == history["policy"],
                "grant and checkpoint commit to different policies",
            )
            return history["policy"]

        check("policy_agreement", same_policy)

    def launcher():
        t = trust()
        path = bundle("launcher.json")
        require(
            sha(path.read_bytes()) == t["launcher_sha256"],
            "launcher custody digest mismatch",
        )
        record = read(path)
        require(
            all(record[k] == t[k] for k in ("run", "resource", "challenge")),
            "wrong launch scope",
        )
        return record

    def launch():
        o = launcher()
        require(
            o["path_match"] is True and o["executable_sha256"] == IMAGE,
            "unapproved observed pathname",
        )
        return {"pid": o["pid"], "sha256": IMAGE}

    def probes():
        o = launcher()
        names = {
            "alternate_create",
            "hardlink_export",
            "owner_key_read",
            "raw_object_write",
            "replace_directory",
            "symlink_write",
        }
        for role in ("executor", "witness"):
            denials = o["probes"][role]
            require(
                set(denials) == names
                and all(
                    type(v) is int and v in (errno.EACCES, errno.EPERM)
                    for v in denials.values()
                ),
                "invalid denial observation",
            )
        return "six denied access paths under each of two role profiles"

    if installed is None:
        check("path", launch)
        check("probes", probes)
    else:
        for key in ("path", "probes"):
            facts[key] = ("unestablished", "no enrolled launcher in portable profile")
    return facts


class MissingSupport(Exception):
    """Valid evidence with no assertion of the requested property."""


def main(installed_verifier=None):
    p = argparse.ArgumentParser(
        description="Audit a challenged append of 17 against independently enrolled controls.",
        epilog=(
            "Example: governor-audit --bundle export --control pins --format json"
            if installed_verifier
            else "Example: python3 research/claims/audit.py --image ./governor --bundle export --control pins --format json"
        ),
    )
    for name in (
        ("bundle", "control") if installed_verifier else ("image", "bundle", "control")
    ):
        p.add_argument("--" + name, type=Path, required=True)
    if installed_verifier is None:
        p.add_argument(
            "--proof-records",
            type=Path,
            default=OP / "review",
            help="directory of retained review records checked against pinned Git blobs",
        )
    p.add_argument(
        "--withdraw",
        action="append",
        default=[],
        metavar="ASSUMPTION",
        help="withdraw trust for this historical scope; repeat as needed",
    )
    p.add_argument("--format", choices=("text", "json"), default="text")
    args = p.parse_args()
    args.installed_verifier = installed_verifier
    graph = read(HERE / "graph.json")
    try:
        with tempfile.TemporaryDirectory() as tmp:
            claims = evaluate(graph, collect(args, Path(tmp)), args.withdraw)
            trustfile = Path(tmp) / "control/trust.json"
            scope = {}
            if trustfile.is_file():
                try:
                    t = read(trustfile)
                    scope = {key: t[key] for key in ("run", "resource", "challenge")}
                except (ValueError, TypeError, KeyError):
                    pass
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as err:
        p.exit(2, "assessment unavailable: " + str(err) + "\n")
    if args.format == "json":
        print(
            json.dumps(
                {
                    "format": graph["format"],
                    "scope": scope,
                    "withdrawn": args.withdraw,
                    "claims": claims,
                },
                indent=2,
            )
        )
    else:
        for key, c in claims.items():
            detail = c["reason"]
            if isinstance(detail, dict):
                if "termination" in detail:
                    detail = f"{detail['rows']} records, {detail['termination']['reason']}, status {detail['termination']['status']}"
                elif "symbol" in detail:
                    detail = f"{detail['symbol']} ({len(detail['bytes']) // 2} bytes), retained theorem replay"
                elif "transaction" in detail:
                    detail = f"holder signed append {detail['value']}, transaction {detail['transaction']}"
                else:
                    detail = json.dumps(detail, sort_keys=True)
            print(f"{key:22} {c['verdict']:14} {detail}")
        assumptions = sorted(
            {
                a
                for c in claims.values()
                if c["verdict"] in ("accepted", "conditional")
                for a in c["assumptions"]
            }
        )
        print("Assumptions for supported claims   " + ", ".join(assumptions))
    return int(any(c["verdict"] == "contradicted" for c in claims.values()))


if __name__ == "__main__":
    sys.exit(main())
