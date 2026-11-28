"""Disposable offline QEMU acceptance. See docs/governor/resource.md for inputs."""

import base64
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import queue
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

native, linux, kernel, busybox, relay, output = map(
    lambda x: Path(x).resolve(), sys.argv[1:]
)
output.mkdir(mode=0o700)
run, obj, request = (str(uuid.uuid4()) for _ in range(3))


def ev(*args):
    return subprocess.check_output([native, "evidence", *args], timeout=20)


boot = """#!/bin/sh
export PATH=/bin HOME=/work
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
stty -echo </dev/ttyS0
chown 0:0 / /bin /etc /work /bin/governor /init
chmod 0555 /bin/governor /init
chmod 1777 /tmp
chmod 755 / /bin /etc /work
res() { governor evidence resource "$@"; }
die() { echo "VM-FAIL $*"; poweroff -f; }
"""
executor = (
    boot
    + f"""
mkdir /work/agent && chown 65534:65534 /work/agent
signer=$(governor evidence keygen --output /seed) || die key
holder=$(su -s /bin/sh nobody -c 'governor evidence keygen --output /work/agent/holder') || die holder
echo "EXEC=$signer $holder"
relay &
for i in $(seq 1 50); do [ -S /tmp/witness.sock ] && break; sleep .1; done
chmod 666 /tmp/witness.sock
IFS= read -r owner </dev/ttyS0
IFS= read -r witness </dev/ttyS0
IFS= read -r grant </dev/ttyS0
printf '%s' "$grant" >/work/agent/grant
cat /seed | su -s /bin/sh nobody -c "governor run --audit-dir /work/agent/log --run-id {run} --witness-socket /tmp/witness.sock --trusted-witness $witness --signing-fd 3 -- governor evidence resource request --grant /work/agent/grant --trusted-owner $owner --holder-key /work/agent/holder --request-id {request} --value 17 3<&0 </dev/null" >/work/agent/request || die run
echo "REQUEST=$(cat /work/agent/request)"
for f in journal.jsonl certificate.json; do echo "$f=$(base64 -w 0 /work/agent/log/{run}/$f)"; done
IFS= read -r ack </dev/ttyS0
[ "$ack" = "committed" ] || die delivery
rm -rf /work/agent /seed
echo EXECUTION-COPY-DESTROYED
poweroff -f
"""
)


def destination(holder, expiry):
    return (
        boot
        + f"""
mkdir -m 700 /work/store || die directory
owner=$(governor evidence keygen --output /work/key) || die key
# BusyBox ash on supported fixtures; use explicit arguments for the gate.
grant=$(res init --dir /work/store --owner-key /work/key --holder {holder} --run-id {run} --resource {obj} --governor-policy /policy --expires-unix {expiry}) || die init
echo "OWNER=$owner"
echo "GRANT=$grant"
# Test actual opens under a non-owner UID. No secret bytes are exported.
su -s /bin/sh nobody -c 'test "$(id -u)" = 65534 && touch /tmp/control && rm /tmp/control' || die nonowner-control
su -s /bin/sh nobody -c 'cat /work/key >/dev/null 2>&1' && die readable-key
su -s /bin/sh nobody -c 'exec 3>>/work/store/object.json' 2>/dev/null && die writable-object
su -s /bin/sh nobody -c 'touch /work/store/alternate' 2>/dev/null && die writable-dir
su -s /bin/sh nobody -c 'mv /work/store /work/changed' 2>/dev/null && die replaceable-dir
echo PRIVATE-WRITER-CHECKS-PASS
IFS= read -r intent </dev/ttyS0
reply=$(printf '%s' "$intent" | res append --dir /work/store --owner-key /work/key) || die append
echo "COMMIT=$reply"
IFS= read -r final </dev/ttyS0
[ "$final" = "close" ] || die close-frame
res close --dir /work/store --owner-key /work/key || die close
echo "INVENTORY=$(res fetch --dir /work/store --trusted-owner "$owner")"
poweroff -f
"""
    )


class Guest:
    def __init__(self, d, label, init, cable=None, policy=None):
        root = d / label
        for part in ("bin", "etc", "dev", "sys", "proc", "work", "tmp"):
            (root / part).mkdir(parents=True)
        for src, name in ((linux, "governor"), (busybox, "busybox"), (relay, "relay")):
            shutil.copy(src, root / "bin" / name)
        (root / "bin/sh").symlink_to("busybox")
        (root / "etc/passwd").write_text(
            "root:x:0:0:root:/work:/bin/sh\nnobody:x:65534:65534:test:/work:/bin/sh\n"
        )
        (root / "init").write_text(init)
        (root / "init").chmod(0o755)
        if policy:
            (root / "policy").write_bytes(policy)
        image = d / (label + ".gz")
        with image.open("wb") as f:
            subprocess.run(
                ["bash", "-o", "pipefail", "-c", "find . | cpio -o -H newc | gzip -1"],
                cwd=root,
                stdout=f,
                check=True,
            )
        cmd = [
            "qemu-system-x86_64",
            "-machine",
            "q35",
            "-accel",
            "tcg",
            "-cpu",
            "max",
            "-smp",
            "2",
            "-m",
            "384",
            "-display",
            "none",
            "-serial",
            "stdio",
            "-monitor",
            "none",
            "-no-reboot",
            "-nic",
            "none",
            "-kernel",
            kernel,
            "-initrd",
            image,
            "-append",
            "console=ttyS0 panic=-1 quiet rdinit=/init",
        ]
        if cable:
            cmd += ["-serial", f"unix:{cable}"]
        self.process = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        self.lines = queue.Queue()

        def read():
            for line in self.process.stdout:
                self.lines.put(line.strip())
            self.lines.put(None)

        threading.Thread(target=read, daemon=True).start()

    def get(self, prefix):
        while True:
            line = self.lines.get(timeout=60)
            if line is None or line.startswith("VM-FAIL"):
                raise RuntimeError(f"guest stopped before {prefix}: {line}")
            if line.startswith(prefix):
                return line[len(prefix) :]

    def send(self, *values):
        self.process.stdin.write("".join(v + "\n" for v in values))
        self.process.stdin.flush()

    def stop(self):
        if self.process.poll() is None:
            self.process.kill()
        self.process.wait(timeout=10)


def main(d, cleanup):
    policy = json.loads(ev("policy"))
    policy.update(
        os="linux",
        executable_sha256=hashlib.sha256(linux.read_bytes()).hexdigest(),
        extra_ca_sha256=None,
    )
    policy_bytes = json.dumps(policy).encode()
    (output / "policy.json").write_bytes(policy_bytes)
    cable = cleanup.enter_context(socket.socket(socket.AF_UNIX))
    cable.bind(str(d / "cable"))
    cable.listen(1)
    actor = Guest(d, "executor", executor, d / "cable")
    cleanup.callback(actor.stop)
    signer, holder = actor.get("EXEC=").split()
    expiry = int(time.time()) + 3600
    service = Guest(d, "resource", destination(holder, expiry), policy=policy_bytes)
    cleanup.callback(service.stop)
    owner = service.get("OWNER=")
    grant = service.get("GRANT=")
    service.get("PRIVATE-WRITER-CHECKS-PASS")
    spec = json.loads(grant)["body"]
    assert (
        spec["run_id"] == run and spec["resource"] == obj and spec["holder"] == holder
    )
    assert spec["owner"] == owner and spec["policy"] == dict(
        maximum=1, operation="append", expires_unix=expiry
    )
    (output / "grant.json").write_text(grant)
    observer = ev("keygen", "--output", d / "observer").decode().strip()
    (output / "observation.json").write_bytes(
        ev(
            "resource",
            "observe-grant",
            "--grant",
            output / "grant.json",
            "--trusted-owner",
            owner,
            "--witness-key",
            d / "observer",
        )
    )
    witness = ev("keygen", "--output", d / "wit").decode().strip()
    (d / "ledger").mkdir()
    daemon = subprocess.Popen(
        [
            native,
            "evidence",
            "serve",
            "--socket",
            d / "w",
            "--store",
            d / "ledger",
            "--witness-key",
            d / "wit",
            "--trusted-signer",
            signer,
        ]
    )

    def stop_witness():
        daemon.terminate()
        daemon.wait(timeout=5)

    cleanup.callback(stop_witness)
    for _ in range(250):
        if (d / "w").exists():
            break
        time.sleep(0.02)

    def forward():
        with cable.accept()[0] as conn, conn.makefile("rb") as lines:
            for message in lines:
                with socket.socket(socket.AF_UNIX) as upstream:
                    upstream.connect(str(d / "w"))
                    upstream.sendall(message)
                    upstream.shutdown(socket.SHUT_WR)
                    with upstream.makefile("rb") as reply:
                        conn.sendall(reply.read() + b"\n")

    threading.Thread(target=forward, daemon=True).start()
    actor.send(owner, witness, grant)
    signed_request = actor.get("REQUEST=")
    service.send(signed_request)
    commit = json.loads(service.get("COMMIT="))
    assert commit["body"]["request"] == json.loads(signed_request)
    for name in ("journal.jsonl", "certificate.json"):
        (output / name).write_bytes(base64.b64decode(actor.get(name + "=")))
    actor.send("committed")
    actor.get("EXECUTION-COPY-DESTROYED")
    assert actor.process.wait(timeout=20) == 0
    service.send("close")
    inventory = json.loads(service.get("INVENTORY="))
    assert inventory["body"]["object"]["receipt"] == commit
    (output / "inventory.json").write_text(json.dumps(inventory))
    assert service.process.wait(timeout=20) == 0
    (output / "witness.json").write_bytes(
        ev("fetch", "--store", d / "ledger", "--run-id", run)
    )
    pins = dict(
        owner=owner, holder=holder, signer=signer, witness=witness, observer=observer
    )
    (output / "pins.json").write_text(json.dumps(pins))
    args = [
        native,
        "evidence",
        "resource",
        "audit",
        "--expected-grant",
        output / "grant.json",
        "--trusted-owner",
        owner,
        "--inventory",
        output / "inventory.json",
        "--decision-observation",
        output / "observation.json",
        "--trusted-decision-witness",
        observer,
        "--journal",
        output / "journal.jsonl",
        "--certificate",
        output / "certificate.json",
        "--witness-receipt",
        output / "witness.json",
        "--governor-policy",
        output / "policy.json",
        "--trusted-signer",
        signer,
        "--trusted-witness",
        witness,
    ]
    partial = subprocess.run(args, capture_output=True)
    assert partial.returncode == 2, partial.stdout
    result = json.loads(partial.stdout)
    assert (
        result["writer_coverage"] == "unestablished"
        and result["independently_verified_committed_effect"]
    )
    review = dict(
        inventory_id=result["inventory_id"],
        writer_inventory="Offline RAM-only resource guest, root-owned service and directory. Fixed init/append/close/export only. Separate networkless executor; no shared mounts. UID 65534 failed actual key read, object write, create, and parent rename. Host/hypervisor and fixture administrator trusted.",
        exclusive_writer=True,
        trusted_path_and_mounts=True,
        continuous_epoch=True,
        independent_administration=True,
    )
    (output / "local-review.json").write_text(json.dumps(review))
    verdict = subprocess.check_output(
        [*args, "--local-coverage-review", output / "local-review.json"]
    )
    assert json.loads(verdict)["reconciled_with_witnessed_run"]
    (output / "audit.json").write_bytes(verdict)
    # Request a joint assessment but withhold both governor terminal inputs.
    # A missing process claim cannot erase a resource-side positive result.
    no_terminal = args.copy()
    for flag in ("--certificate", "--witness-receipt"):
        index = no_terminal.index(flag)
        del no_terminal[index:index + 2]
    interrupted = subprocess.run(
        [*no_terminal, "--local-coverage-review", output / "local-review.json"],
        capture_output=True, check=False,
    )
    incomplete = json.loads(interrupted.stdout)
    assert interrupted.returncode == 2 and incomplete["status"] == "incomplete_evidence"
    assert incomplete["closed_reconciled_resource_epoch"] and incomplete["independently_verified_committed_effect"]
    assert not incomplete["reconciled_with_witnessed_run"]
    print(verdict.decode())


with (
    tempfile.TemporaryDirectory(prefix="kr-", dir="/tmp") as temp,
    ExitStack() as cleanup,
):
    main(Path(temp), cleanup)
