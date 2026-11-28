"""Reproduce single-append acceptance cases against the compiled governor CLI."""

import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

gov = Path(sys.argv[1]).resolve()
resource = [gov, "evidence", "resource"]


def call(args, data=None, ok=True):
    p = subprocess.run(args, input=data, capture_output=True, timeout=20)
    if ok and p.returncode:
        raise RuntimeError(p.stderr.decode() + p.stdout.decode())
    return p


def rejected(p):
    assert p.returncode != 0, p.stdout


def put(path, data):
    path.write_bytes(data)
    return path


def test(base):
    def key(name):
        return (
            call([gov, "evidence", "keygen", "--output", base / name])
            .stdout.strip()
            .decode()
        )

    owner, holder, witness = [key(n) for n in ("owner", "holder", "witness")]
    policy = put(base / "policy", call([gov, "evidence", "policy"]).stdout)

    def setup(name, expires=None, identity=None):
        path = base / name
        path.mkdir(mode=0o700)
        admin = ["--dir", path, "--owner-key", base / "owner"]
        run_id, object_id = identity or (str(uuid.uuid4()), str(uuid.uuid4()))
        init = [
            *resource,
            "init",
            *admin,
            "--run-id",
            run_id,
            "--resource",
            object_id,
            "--holder",
            holder,
            "--governor-policy",
            policy,
            "--expires-unix",
            str(expires or int(time.time()) + 600),
        ]
        grant = put(base / (name + ".grant"), call(init).stdout)
        rejected(call(init, ok=False))
        return admin, grant

    def request(grant, value=9, rid=None):
        return call(
            [
                *resource,
                "request",
                "--grant",
                grant,
                "--trusted-owner",
                owner,
                "--holder-key",
                base / "holder",
                "--request-id",
                rid or str(uuid.uuid4()),
                "--value",
                str(value),
            ]
        ).stdout

    def append(admin, msg, ok=True):
        return call([*resource, "append", *admin], msg, ok)

    def fetch(admin):
        return call(
            [*resource, "fetch", "--dir", admin[1], "--trusted-owner", owner]
        ).stdout

    def audit(grant, inventory=None, **kwargs):
        opts = [
            part for k, v in kwargs.items() for part in ("--" + k.replace("_", "-"), v)
        ]
        if inventory is not None:
            opts.extend(["--inventory", put(base / "export", inventory)])
        p = call(
            [
                *resource,
                "audit",
                "--expected-grant",
                grant,
                "--trusted-owner",
                owner,
                *opts,
            ],
            ok=False,
        )
        return p.returncode, json.loads(p.stdout)

    admin, g = setup("success")
    rid = str(uuid.uuid4())
    req = request(g, rid=rid)
    receipt = append(admin, req).stdout
    assert audit(g, fetch(admin))[1]["independently_verified_committed_effect"]
    rejected(append(admin, request(g, 8, rid), False))
    observed = put(
        base / "observation",
        call(
            [
                *resource,
                "observe-grant",
                "--grant",
                g,
                "--trusted-owner",
                owner,
                "--witness-key",
                base / "witness",
            ]
        ).stdout,
    )
    call([*resource, "close", *admin])
    closed = fetch(admin)
    call([*resource, "close", *admin])
    assert fetch(admin) == closed and append(admin, req).stdout == receipt
    rejected(append(admin, request(g), False))
    rc, report = audit(
        g, closed, decision_observation=observed, trusted_decision_witness=witness
    )
    assert (
        rc == 2
        and report["authenticated_closure"]
        and report["witnessed_authorization_decision"]
    )
    assert (
        report["writer_coverage"] == "unestablished"
        and report["authenticated_governor_history"] is None
    )
    assert audit(g)[0] == 2
    assert (
        audit(
            g, closed, decision_observation=observed, trusted_decision_witness=holder
        )[0]
        == 1
    )
    print(
        "authorized commit; request-ID collision; durable exact replay; immutable close; late request; independently witnessed grant; missing inventory/terminal/coverage"
    )
    old_scope = json.loads(g.read_bytes())["body"]
    later, new_grant = setup(
        "later", identity=(old_scope["run_id"], old_scope["resource"])
    )
    rejected(append(later, req, False))
    assert audit(new_grant, closed)[0] == 1
    a, h = setup("other")
    rejected(append(a, req, False))
    assert audit(h, closed)[0] == 1
    for field in ("operation", "grant"):
        tampered = json.loads(request(h))
        tampered["body"][field] = "other"
        rejected(append(a, json.dumps(tampered).encode(), False))
    call([*resource, "revoke", *a])
    rejected(append(a, request(h), False))
    call([*resource, "close", *a])
    assert audit(h, fetch(a))[1]["authenticated_closure"]
    assert not audit(h, fetch(a))[1]["independently_verified_committed_effect"]
    a, h = setup("closed-empty")
    call([*resource, "close", *a])
    rejected(append(a, request(h), False))
    print(
        "wrong run/resource/epoch; changed operation/policy commitment; revoked capability; closed zero; unused grant after closure"
    )
    a, h = setup("race")
    msgs = [request(h, n) for n in range(2)]
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        outcomes = list(pool.map(lambda msg: append(a, msg, False), msgs))
    assert sorted(p.returncode for p in outcomes) == [0, 1]
    winner = next(i for i, p in enumerate(outcomes) if p.returncode == 0)
    assert append(a, msgs[winner]).stdout == outcomes[winner].stdout
    cut = json.loads(fetch(a))
    cut["body"]["object"]["receipt"] = None
    assert audit(h, json.dumps(cut).encode())[0] == 1
    a, h = setup("close-race")
    intent = request(h)
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        mutation = pool.submit(append, a, intent, False)
        fence = pool.submit(call, [*resource, "close", *a])
        fence.result()
        attempt = mutation.result()
    final = json.loads(fetch(a))["body"]
    assert final["closure"] and final["object"]["consumed"] == int(attempt.returncode == 0)
    if attempt.returncode == 0:
        assert final["object"]["receipt"] == json.loads(attempt.stdout)
    rejected(append(a, request(h), False))
    file = a[1] / "object.json"
    file.chmod(0o644)
    rejected(call([*resource, "fetch", "--dir", a[1], "--trusted-owner", owner], ok=False))
    file.chmod(0o600)
    a, h = setup("expiry", int(time.time()) + 15)
    msg = request(h)
    until = json.loads(h.read_bytes())["body"]["policy"]["expires_unix"]
    time.sleep(max(0, until - time.time() + 0.05))
    rejected(append(a, msg, False))
    a[1].chmod(0o777)
    rejected(call([*resource, "close", *a], ok=False))
    a[1].chmod(0o700)
    print(
        "concurrent consumption; interrupted evidence prefix; incomplete/contradictory inventory; expiration; unsafe store permissions rejected"
    )
    if len(sys.argv) > 2:
        from resource_trace import check_trace

        a, h = setup("trace")
        msg = request(h)
        trace = [("init", json.loads(fetch(a)))]
        for op, action in (
            ("append", lambda: append(a, msg)),
            ("unchanged", lambda: rejected(append(a, request(h, 8), False))),
            ("revoke", lambda: call([*resource, "revoke", *a])),
            ("unchanged", lambda: append(a, msg)),
            ("finish", lambda: call([*resource, "close", *a])),
            ("unchanged", lambda: append(a, msg)),
        ):
            action()
            trace.append((op, json.loads(fetch(a))))
        check_trace(base, sys.argv[2], trace)
    print(
        "PASS (process-death cut points and owner-signed contradictory states are in cargo test -p governor)"
    )


with tempfile.TemporaryDirectory() as tmp:
    test(Path(tmp))
