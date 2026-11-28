"""Check projections of observed Rust transaction snapshots against Lean Step constructors."""

import json
from pathlib import Path
import subprocess
import uuid


def check_trace(path, lean, trace):
    spec = (
        Path(__file__).resolve().parents[3] / "spec/korg-ledger-v1/lean/Resource.lean"
    )
    statements = [spec.read_text(), "namespace Sample", "open Resource"]
    grant = trace[0][1]["body"]["object"]["grant"]["body"]
    event = trace[1][1]["body"]["object"]["receipt"]["body"]
    intent = event["request"]["body"]
    gid = int(intent["grant"], 16)
    rid = uuid.UUID(intent["request_id"]).int
    statements += [
        f"def g : Grant := ⟨{gid}, {grant['policy']['expires_unix']}⟩",
        f"def verified (r : Request) : Prop := r = ⟨{gid},{rid},{intent['value']}⟩",
    ]
    for index, (operation, disk) in enumerate(trace):
        body = disk["body"]["object"]
        entry = "none"
        effect = "none"
        if body["receipt"]:
            c = body["receipt"]["body"]
            r = c["request"]["body"]
            request = (
                f"⟨{int(r['grant'], 16)},{uuid.UUID(r['request_id']).int},{r['value']}⟩"
            )
            entry = f"some ⟨{request},{uuid.UUID(c['transaction']).int},{c['authorized_unix']}⟩"
            # Lift actual resource value/transaction separately using receipt metadata.
            item = body["item"]
            actual = f"⟨{int(r['grant'], 16)},{uuid.UUID(r['request_id']).int},{item['value']}⟩"
            effect = f"some ⟨{actual},{uuid.UUID(item['transaction']).int},{c['authorized_unix']}⟩"
        else:
            assert body["item"] is None
        revoked = str(body["revoked_at"] is not None).lower()
        closed = str(disk["body"]["closure"] is not None).lower()
        statements.append(
            f"def s{index} : State := ⟨{effect},{entry},{body['consumed']},{revoked},{closed}⟩"
        )
        if index == 0:
            statements.append("example : s0 = initial := rfl")
        else:
            prev = f"s{index - 1}"
            if operation == "append":
                proof = f"by apply Step.append {prev} ({entry[5:]}); simp [authorized, verified, g, {prev}]"
            elif operation == "revoke":
                proof = f"Step.revoke {prev} rfl"
            else:
                proof = f"Step.{operation} {prev}"
            statements.append(f"example : Step g verified {prev} s{index} := {proof}")
    fixture = path / "TransactionTrace.lean"
    fixture.write_text("\n".join([*statements, "end Sample", ""]))
    subprocess.run(
        [lean, "-DwarningAsError=true", fixture], cwd=spec.parent, check=True
    )
    print(f"Lean checked {len(trace) - 1} transitions projected from Rust snapshots")
