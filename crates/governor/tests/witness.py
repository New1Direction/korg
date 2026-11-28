"""Run with python3 witness.py GOVERNOR LEAN. All keys and runs are disposable."""
import argparse
import contextlib
import json
import http.server
import threading
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import uuid

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("governor", type=Path)
parser.add_argument("lean", type=Path)
parser.add_argument("--save-public", type=Path, help="create a directory containing only the public fixture and verdicts")
args = parser.parse_args()
gov, lean = args.governor.resolve(), args.lean.absolute()
model = Path(__file__).resolve().parents[3] / "spec/korg-ledger-v1/lean/Acceptance.lean"


def call(*argv, rc=0):
    p = subprocess.run([gov, *argv], capture_output=True, text=True, timeout=20)
    assert p.returncode == rc, (argv, p.returncode, p.stdout, p.stderr)
    return p.stdout.strip()


def put(path, obj):
    path.write_text(json.dumps(obj))


def wait_for(test):
    for _ in range(250):
        if test():
            return
        time.sleep(.02)
    raise AssertionError("timed out waiting for fixture")


@contextlib.contextmanager
def server(socket, store, key, signer):
    p = subprocess.Popen([gov, "evidence", "serve", "--socket", socket, "--store", store,
                          "--witness-key", key, "--trusted-signer", signer])
    try:
        wait_for(socket.exists)
        yield p
    finally:
        if p.poll() is None:
            p.terminate()
        p.wait(timeout=5)
        socket.unlink(missing_ok=True)


def launch(run_id, key, pin, sock, host, *cmd, artifact=None):
    read, write = os.pipe()
    try:
        os.write(write, key.read_bytes())
    finally:
        os.close(write)
    try:
        return subprocess.Popen([gov, "run", "--external-sandbox", "--audit-dir", host,
                                 "--run-id", run_id, "--signing-fd", str(read),
                                 "--trusted-witness", pin, "--witness-socket", sock,
                                 *(["--artifacts", artifact] if artifact else []), "--", *cmd],
                                pass_fds=(read,), stderr=subprocess.PIPE, text=True)
    finally:
        os.close(read)


def finished(p, expected):
    _, err = p.communicate(timeout=15)
    assert p.returncode == expected, (p.returncode, err)


class Origin(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(204)
        self.end_headers()

    def log_message(self, *_):
        pass


def experiment(d, origin):
    request = ["/usr/bin/curl", "--noproxy", "", "--silent", "--show-error", "--fail",
               "--max-time", "5", f"http://127.0.0.1:{origin.server_port}/fixture"]
    witness, host, auditor = [d / n for n in ("witness", "execution", "auditor")]
    for folder in (witness, host, auditor):
        folder.mkdir(mode=0o700)
    signer_key, witness_key, rotated_key = [d / n for n in ("run.key", "wit.key", "rotated.key")]
    signer, pin, rotated = [call("evidence", "keygen", "--output", k)
                            for k in (signer_key, witness_key, rotated_key)]
    sock = d / "w"
    expected = auditor / "policy.json"
    expected.write_text(call("evidence", "policy", "--external-sandbox"))
    enc_key, plaintext, envelope, decrypted = [d / n for n in ("artifact.key", "plain", "sealed", "opened")]
    call("evidence", "artifact-keygen", "--output", enc_key)
    plaintext.write_text("private fixture")
    call("evidence", "encrypt", "--key", enc_key, "--input", plaintext, "--output", envelope)
    call("evidence", "decrypt", "--key", enc_key, "--input", envelope, "--output", decrypted)
    assert decrypted.read_bytes() == plaintext.read_bytes()
    bad_envelope = d / "modified.enc"
    data = bytearray(envelope.read_bytes())
    data[-1] ^= 1
    bad_envelope.write_bytes(data)
    call("evidence", "decrypt", "--key", enc_key, "--input", bad_envelope, "--output", d / "bad", rc=1)
    assert not (d / "bad").exists()

    rid = str(uuid.uuid4())
    receipt = auditor / "receipt.json"
    cert, journal = [auditor / n for n in ("certificate.json", "journal.jsonl")]
    lean_cases = []
    reports = {}
    verdicts = {"invalid": "invalid", "incomplete": "incomplete", "verified_prefix": "verifiedPrefix",
                "witnessed_interruption": "witnessedInterruption", "witnessed_final": "witnessedFinal"}

    def assess(name, verdict, *, r=receipt, c=cert, j=journal, identity=rid,
               policy=expected, s=signer, w=pin, artifact=None, **flags):
        code = 1 if verdict == "invalid" else 2 if verdict in ("incomplete", "verified_prefix") else 0
        result = json.loads(call("evidence", "audit", "--journal", j, "--expected-policy", policy,
                                 "--run-id", identity, "--trusted-signer", s, "--trusted-witness", w,
                                 *(["--receipt", r] if r else []), *(["--certificate", c] if c else []),
                                 *(["--artifact", artifact] if artifact else []), rc=code))
        reports[name] = result
        assert result["status"] == verdict, (name, result)
        assert all(result[k] == v for k, v in flags.items()), (name, flags, result)
        fields = ["authenticity", "journal_integrity", "policy_binding", "run_identity_binding",
                  "witness_consistency", "evidence_completeness", "finalization_claim",
                  "verified_prefix", "same_checkpoint", "roles_match", "artifacts_match", "receipt_conflict",
                  "at_or_past_checkpoint", "checkpoint_matches", "beyond_checkpoint"]
        bits = [result[k] for k in fields] + [(result["termination_claim"] or {}).get("reason") == "interrupted"]
        obs = ", ".join(str(b).lower() for b in bits)
        lean_cases.append(f"example : Governor.assess ⟨{obs}⟩ = .{verdicts[verdict]} := by decide")
        print(f"{name}: {verdict}", flush=True)

    def fetch(identity, output):
        output.write_text(call("evidence", "fetch", "--store", witness, "--run-id", identity))

    call("run", "--run-id", str(uuid.uuid4()), "--signing-fd", "3", "--audit-dir", host,
         "--witness-socket", sock, "--trusted-witness", pin, "--", "/usr/bin/true", rc=1)
    assert not list(host.iterdir()), "invalid inherited descriptor must fail before opening the journal"
    with server(sock, witness, witness_key, signer):
        finished(launch(rid, signer_key, pin, sock, host, *request, artifact=envelope), 0)
        fetch(rid, receipt)
        for dst in (cert, journal):
            shutil.copy(host / rid / dst.name, dst)
        call("verify", journal)
        assess("complete", "witnessed_final", artifact=envelope, verified_prefix_count=4)
        assess("ciphertext substitution", "invalid", artifact=bad_envelope)
        assess("missing final receipt", "incomplete", r=None, verified_prefix=False, evidence_completeness=False)
        assess("unknown signer", "invalid", s=rotated, authenticity=False)
        assess("unknown witness", "invalid", w=rotated, witness_consistency=False)
        assess("receipt replay under another identity", "invalid", identity=str(uuid.uuid4()))
        old = auditor / "old.json"
        old.write_text(call("evidence", "fetch", "--store", witness, "--run-id", rid, "--count", "1"))
        assess("stale prefix receipt", "verified_prefix", r=old, verified_prefix_count=1)
        wrong_policy = auditor / "downgrade.json"
        policy = json.loads(expected.read_text())
        policy["block_limit"] += 1
        put(wrong_policy, policy)
        assess("downgraded policy", "invalid", policy=wrong_policy, policy_binding=False)
        truncated = d / "truncated"
        rows = journal.read_text().splitlines()
        truncated.write_text(rows[0] + "\n")
        assess("truncated journal", "incomplete", j=truncated, evidence_completeness=False)
        assess("independent receipt for surviving rows", "verified_prefix", j=truncated, r=old, c=None, verified_prefix_count=1)
        altered = d / "modified"
        row = json.loads(rows[-1])
        row["detail"]["status"] = 23
        altered.write_text("\n".join([*rows[:-1], json.dumps(row)]) + "\n")
        ambiguous = d / "ambiguous"
        ambiguous.write_text("\n".join([*rows[:-1], rows[-1].replace('"status":', '"status":17,"status":', 1)]) + "\n")
        assess("duplicate signed field", "invalid", j=ambiguous, journal_integrity=False)
        assess("modified journal", "invalid", j=altered, journal_integrity=False)
        # Host is now untrusted. Replace its files and re-audit independently retained bytes.
        shutil.copy(altered, host / rid / journal.name)
        assess("post-compromise replacement", "invalid", j=host / rid / journal.name)
        shutil.rmtree(host / rid)
        fetch(rid, receipt)
        assess("after loss of execution host", "witnessed_final", c=None)
        other = str(uuid.uuid4())
        marker = d / "started"
        child = launch(other, signer_key, pin, sock, host, "/bin/sh", "-c",
                       'echo $$ > "$1"; exec sleep 10', "fixture", marker)
        wait_for(lambda: marker.exists() and marker.read_text().strip())
        child.send_signal(signal.SIGTERM)
        finished(child, 125)
        try:
            os.kill(int(marker.read_text()), 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("leaked interrupted child")
        foreign = d / "interrupted.json"
        fetch(other, foreign)
        assess("interrupted", "witnessed_interruption", r=foreign, c=None,
               identity=other, j=host / other / journal.name)
        replay = d / "replay.json"
        put(replay, {"certificate": json.loads(old.read_text())["certificate"], "row": json.loads(rows[0])})
        call("evidence", "retry", "--pending", replay, "--socket", sock, "--trusted-witness", pin, rc=1)
        assert receipt.read_text() == call("evidence", "fetch", "--store", witness, "--run-id", rid)
        assess("substituted signed certificate", "invalid", c=host / other / cert.name)
        assess("foreign signed receipt", "invalid", r=foreign)
        # A second store with both genuine keys can issue a different view.
        # The auditor compares it with the receipt from the independently designated store.
        fork_store = d / "split-view"
        fork_store.mkdir()
        fork_socket = d / "other-w"
        fork_host = d / "other-host"
        with server(fork_socket, fork_store, witness_key, signer):
            finished(launch(rid, signer_key, pin, fork_socket, fork_host, "/bin/sh", "-c",
                            '"$@" && exit 17', "fixture", *request, artifact=envelope), 17)
        alt_cert = fork_host / rid / cert.name
        alt_journal = fork_host / rid / journal.name
        assess("genuinely signed conflicting final", "invalid", c=alt_cert, j=alt_journal,
               receipt_conflict=True)
        put(replay, {"certificate": json.loads(alt_cert.read_text()), "row": json.loads(alt_journal.read_text().splitlines()[-1])})
        call("evidence", "retry", "--pending", replay, "--socket", sock, "--trusted-witness", pin, rc=1)
        fetch(rid, receipt)
        assess("final head survives attempted replacement", "witnessed_final")
        # Kill witness after acknowledged start, before the terminal event.
    offline = str(uuid.uuid4())
    marker.unlink()
    p = launch(offline, signer_key, pin, sock, host, "/usr/bin/touch", marker)
    finished(p, 1)
    assert not marker.exists()
    with server(sock, witness, witness_key, signer) as service:
        lost = str(uuid.uuid4())
        p = launch(lost, signer_key, pin, sock, host, "/bin/sh", "-c",
                   'touch "$1"; exec sleep 10', "fixture", marker)
        wait_for(marker.exists)
        fork = d / "fork"
        finished(launch(lost, signer_key, pin, d / "offline", fork, "/usr/bin/true"), 1)
        call("evidence", "retry", "--pending", fork / lost / "pending.json",
             "--socket", sock, "--trusted-witness", pin, rc=1)
        service.terminate()
        service.wait(timeout=5)
        p.terminate()
        finished(p, 1)
        pending = host / lost / "pending.json"
        assert pending.exists()
        fetch(lost, foreign)
        assess("outage during run", "verified_prefix", identity=lost, j=host / lost / journal.name,
               c=None, r=foreign, verified_prefix_count=1)
    with server(sock, witness, witness_key, signer):
        # Send without reading. Poll the independent store after the response is lost.
        with socket.socket(socket.AF_UNIX) as wire:
            wire.connect(str(sock))
            wire.sendall(pending.read_bytes())
            wire.shutdown(socket.SHUT_WR)
        wait_for(lambda: (witness / lost / "00000000000000000002.json").exists())
        first = call("evidence", "retry", "--pending", pending, "--socket", sock, "--trusted-witness", pin)
        assert first == call("evidence", "retry", "--pending", pending, "--socket", sock, "--trusted-witness", pin)
        fetch(lost, foreign)
        assess("durable retry after interruption", "witnessed_interruption", identity=lost,
               j=host / lost / journal.name, c=None, r=foreign)
    with server(sock, witness, witness_key, rotated):
        new = str(uuid.uuid4())
        finished(launch(new, rotated_key, pin, sock, host, "/usr/bin/true"), 0)
        fetch(new, foreign)
        assess("rotated signer for new run", "witnessed_final", s=rotated, identity=new,
               r=foreign, c=None, j=host / new / journal.name)
        assess("historical pins after rotation", "witnessed_final")
    fixture = d / "Cases.lean"
    fixture.write_text(model.read_text() + "\n" + "\n".join(lean_cases) + "\n")
    subprocess.run([lean, "-DwarningAsError=true", "-o", d / "Ledger.olean", "Ledger.lean"],
                   check=True, timeout=180, cwd=model.parent)
    subprocess.run([lean, "-DwarningAsError=true", fixture], check=True, timeout=180,
                   env={**os.environ, "LEAN_PATH": str(d)}, cwd=model.parent)
    if args.save_public:
        args.save_public.mkdir(mode=0o700)
        for path in (cert, journal, receipt, expected):
            shutil.copy(path, args.save_public / path.name)
        put(args.save_public / "fixture-pins.json", {"run_id": rid, "trusted_signer": signer, "trusted_witness": pin})
        put(args.save_public / "results.json", reports)
        shutil.copy(fixture, args.save_public / "Cases.lean")
    print(f"{len(lean_cases)} offline cases agreed with Lean")


with tempfile.TemporaryDirectory(prefix="korg-", dir="/tmp") as tmp, http.server.HTTPServer(("127.0.0.1", 0), Origin) as origin:
    thread = threading.Thread(target=origin.serve_forever, daemon=True)
    thread.start()
    try:
        experiment(Path(tmp), origin)
    finally:
        origin.shutdown()
        thread.join()
