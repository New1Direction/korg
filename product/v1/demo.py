"""One local, deterministic agent run. Requires governor, Python 3 and the built-in sandbox."""

import argparse
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import uuid

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--governor", default="governor")
parser.add_argument(
    "--out", type=Path, required=True, help="new directory for public evidence"
)
args = parser.parse_args()
binary = shutil.which(args.governor)
if not binary:
    parser.error("install governor or pass --governor /path/to/governor")
args.out.mkdir(mode=0o700)
out = args.out.resolve()
control = out / "control"
control.mkdir()
out = out / "bundle"
out.mkdir()
canary = "private-demo-payload-217"


def evidence(*argv):
    return subprocess.check_output([binary, "evidence", *argv], timeout=15)


class TaskService(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b"check-health")

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        good = self.path == "/completed" and body == canary.encode()
        if good:
            # The owner accepts one pre-authorized request. Discard the receipt to exercise recovery.
            subprocess.run(
                [binary, "evidence", "resource", "append", *admin],
                input=request,
                stdout=subprocess.DEVNULL,
                check=True,
                timeout=15,
            )
        self.server.completed = good
        self.send_response(204 if good else 400)
        self.end_headers()

    def log_message(self, *_):
        pass


with (
    tempfile.TemporaryDirectory(prefix="kg-", dir="/tmp") as temp,
    contextlib.ExitStack() as cleanup,
):
    base = Path(temp)
    audit = base / "execution"
    store = base / "witness"
    store.mkdir(mode=0o700)
    socket = base / "w.sock"
    run_id = str(uuid.uuid4())
    signer = evidence("keygen", "--output", base / "signer").decode().strip()
    witness = evidence("keygen", "--output", base / "witness.key").decode().strip()

    rules = ["--allow-host", "127.0.0.1"]
    policy = control / "policy.json"
    policy.write_bytes(evidence("policy", *rules))
    pins = {"signer": signer, "witness": witness}
    for role in ("holder", "owner", "observer"):
        pins[role] = evidence("keygen", "--output", base / role).decode().strip()
    object_id, challenge = str(uuid.uuid4()), str(uuid.uuid4())
    directory = base / "owner-state"
    directory.mkdir(mode=0o700)
    admin = ["--dir", directory, "--owner-key", base / "owner"]
    grant = control / "grant.json"
    grant.write_bytes(
        evidence(
            "resource",
            "init",
            *admin,
            "--run-id",
            run_id,
            "--resource",
            object_id,
            "--holder",
            pins["holder"],
            "--governor-policy",
            policy,
            "--expires-unix",
            str(int(time.time()) + 300),
        )
    )
    request = evidence(
        "resource",
        "request",
        "--grant",
        grant,
        "--trusted-owner",
        pins["owner"],
        "--holder-key",
        base / "holder",
        "--request-id",
        challenge,
        "--value",
        "17",
    )
    (out / "observation.json").write_bytes(
        evidence(
            "resource",
            "observe-grant",
            "--grant",
            grant,
            "--trusted-owner",
            pins["owner"],
            "--witness-key",
            base / "observer",
        )
    )
    (control / "trust.json").write_text(
        json.dumps(
            dict(
                pins=pins,
                run=run_id,
                resource=object_id,
                challenge=challenge,
                policy_sha256=hashlib.sha256(policy.read_bytes()).hexdigest(),
                grant_sha256=hashlib.sha256(grant.read_bytes()).hexdigest(),
            )
        )
    )
    service = subprocess.Popen(
        [
            binary,
            "evidence",
            "serve",
            "--store",
            store,
            "--socket",
            socket,
            "--witness-key",
            base / "witness.key",
            "--trusted-signer",
            signer,
        ]
    )

    def stop():
        service.terminate()
        service.wait(timeout=5)

    cleanup.callback(stop)
    for _ in range(200):
        if service.poll() is not None:
            raise RuntimeError("witness startup failed")
        if socket.exists():
            break
        time.sleep(0.025)
    else:
        raise RuntimeError("witness socket never appeared")
    (base / "witness.key").unlink()
    origin = cleanup.enter_context(
        http.server.HTTPServer(("127.0.0.1", 0), TaskService)
    )
    origin.completed = False
    thread = threading.Thread(target=origin.serve_forever, daemon=True)
    thread.start()
    cleanup.callback(origin.shutdown)
    # The agent reads one task, decides which action to take and reports completion.
    agent = """
import base64, http.client, os, sys, urllib.parse
proxy = urllib.parse.urlsplit(os.environ["HTTP_PROXY"])
auth = base64.b64encode(f"{proxy.username}:{proxy.password}".encode()).decode()
def send(method, path, body=None):
    conn = http.client.HTTPConnection(proxy.hostname, proxy.port, timeout=10)
    conn.request(method, sys.argv[1] + path, body, {"Proxy-Authorization": "Basic " + auth})
    response = conn.getresponse()
    data = response.read()
    conn.close()
    if response.status >= 300:
        raise RuntimeError(response.status)
    return data
if send("GET", "/task") != b"check-health":
    raise SystemExit(64)
send("POST", "/completed", sys.argv[2])
"""
    # The same agent receives a denied destination in a separate bounded policy run.
    denied = base / "denied"
    proc = subprocess.run(
        [
            binary,
            "run",
            "--allow-host",
            "elsewhere.invalid",
            "--block-limit",
            "1",
            "--audit-dir",
            denied,
            "--",
            sys.executable,
            "-I",
            "-c",
            agent,
            f"http://127.0.0.1:{origin.server_port}",
            canary,
        ],
        capture_output=True,
        timeout=30,
    )
    rows = list(denied.glob("*/journal.jsonl"))
    if (
        proc.returncode != 125
        or origin.completed
        or len(rows) != 1
        or not any(
            json.loads(row)["kind"] == "trip"
            for row in rows[0].read_bytes().splitlines()
        )
    ):
        raise RuntimeError("expected denied destination and a recorded policy trip")
    reader, writer = os.pipe()
    with os.fdopen(writer, "wb") as pipe:
        pipe.write((base / "signer").read_bytes())
    (base / "signer").unlink()
    try:
        subprocess.run(
            [
                binary,
                "run",
                *rules,
                "--run-id",
                run_id,
                "--signing-fd",
                str(reader),
                "--witness-socket",
                socket,
                "--trusted-witness",
                witness,
                "--audit-dir",
                audit,
                "--",
                sys.executable,
                "-I",
                "-c",
                agent,
                f"http://127.0.0.1:{origin.server_port}",
                canary,
            ],
            pass_fds=(reader,),
            check=True,
            timeout=25,
        )
    finally:
        os.close(reader)
    if not origin.completed:
        raise RuntimeError("agent failed to complete the assigned task")
    for name in ("journal.jsonl", "certificate.json"):
        shutil.copyfile(audit / run_id / name, out / name)
    shutil.rmtree(audit)
    print("Agent completed its task. Execution copy deleted.", flush=True)
    (out / "witness.json").write_bytes(
        evidence("fetch", "--store", store, "--run-id", run_id)
    )
    result = evidence(
        "audit",
        "--run-id",
        run_id,
        "--trusted-signer",
        signer,
        "--trusted-witness",
        witness,
        "--expected-policy",
        policy,
        "--receipt",
        out / "witness.json",
        "--journal",
        out / "journal.jsonl",
        "--certificate",
        out / "certificate.json",
    )
    report = json.loads(result)
    if report["status"] != "witnessed_final" or report["verified_prefix_count"] != 6:
        raise RuntimeError(report)
    (out / "audit.json").write_bytes(result)
    if any(canary.encode() in p.read_bytes() for p in out.iterdir()):
        raise RuntimeError("request body appeared in public evidence")
    fetch = ["resource", "fetch", "--dir", directory, "--trusted-owner", pins["owner"]]
    recovered = evidence(*fetch)
    (out / "recovered.json").write_bytes(recovered)
    replay = subprocess.check_output(
        [binary, "evidence", "resource", "append", *admin], input=request, timeout=15
    )
    if json.loads(replay) != json.loads(recovered)["body"]["object"]["receipt"]:
        raise RuntimeError("retry returned a different receipt")
    evidence("resource", "close", *admin)
    (out / "inventory.json").write_bytes(evidence(*fetch))
    print(
        "Verified six witnessed observations. Recovered the owner receipt and closed the epoch."
    )
