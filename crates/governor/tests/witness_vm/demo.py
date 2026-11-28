"""Boot an offline guest, transport signed requests over serial, audit after poweroff.
Arguments: native governor, musl governor, Linux bzImage, static BusyBox, compiled guest relay, new output directory.
"""
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess as sp
import sys
import tempfile
import threading
import uuid

native, linux, kernel, busybox, relay, output = map(Path, sys.argv[1:])
output.mkdir()
rid = str(uuid.uuid4())


def ev(*args):
    env = os.environ.copy()
    env.pop("SSL_CERT_FILE", None)  # The disposable guest has no extra CA.
    return sp.check_output([native, "evidence", *args], env=env)


with tempfile.TemporaryDirectory(dir="/tmp", prefix="govvm-") as tmp:
    d = Path(tmp)
    root = d / "guest"
    for name in ("bin", "etc", "dev", "proc", "sys", "work", "tmp"):
        (root / name).mkdir(parents=True)
    (d / "store").mkdir()
    shutil.copy(linux, root / "bin/governor")
    shutil.copy(relay, root / "bin/relay")
    shutil.copy(busybox, root / "bin/busybox")
    (root / "bin/sh").symlink_to("busybox")
    (root / "etc/passwd").write_text("root:x:0:0:root:/work:/bin/sh\nnobody:x:65534:65534:test:/work:/bin/sh\n")
    signer = ev("keygen", "--output", root / "seed").decode().strip()
    witness = ev("keygen", "--output", d / "witness.key").decode().strip()
    pins = {"run_id": rid, "trusted_signer": signer, "trusted_witness": witness}
    (output / "pins.json").write_text(json.dumps(pins))
    policy = json.loads(ev("policy"))
    policy.update(os="linux", executable_sha256=hashlib.sha256(linux.read_bytes()).hexdigest())
    (output / "policy.json").write_text(json.dumps(policy))
    init = f"""#!/bin/sh
export PATH=/bin HOME=/work
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
# cpio archives inherit developer ownership. Reset private seed ownership before dropping privileges.
chown 0:0 /seed
chmod 400 /seed
chown 65534:65534 /work
relay &
for i in $(seq 1 20); do [ -S /tmp/witness.sock ] && break; sleep .1; done
chmod 666 /tmp/witness.sock
cat /seed | su -s /bin/sh nobody -c 'HOME=/work governor run --audit-dir /work/runs --run-id {rid} --witness-socket /tmp/witness.sock --trusted-witness {witness} --signing-fd 3 -- /bin/sh -c "id; if cat /seed >/dev/null 2>/dev/null; then echo PRIVATE-KEY-READABLE; exit 1; fi; echo PRIVATE-KEY-BOUNDARY-OK" 3<&0 </dev/null'
code=$?
echo SUPERVISOR-STATUS=$code
if [ "$code" -eq 0 ]; then
  echo J64=$(base64 -w 0 /work/runs/{rid}/journal.jsonl)
  echo C64=$(base64 -w 0 /work/runs/{rid}/certificate.json)
  echo 'untrusted machine replacement' >/work/runs/{rid}/journal.jsonl
  echo REPLACED-GUEST-JOURNAL
fi
poweroff -f
"""
    (root / "init").write_text(init)
    (root / "init").chmod(0o755)
    # Use a transient private initramfs. Never export it as evidence.
    with (d / "initramfs.gz").open("wb") as archive:
        sp.run(["bash", "-o", "pipefail", "-c", "find . | cpio -o -H newc | gzip -1"],
               cwd=root, stdout=archive, check=True)
    uds = d / "w.sock"
    service = sp.Popen([native, "evidence", "serve", "--store", d / "store", "--socket", uds,
                        "--witness-key", d / "witness.key", "--trusted-signer", signer])
    try:
        cable = d / "cable.sock"
        with socket.socket(socket.AF_UNIX) as listener:
            listener.bind(str(cable))
            listener.listen(1)
            listener.settimeout(20)

            def transport():
                with listener.accept()[0] as conn, conn.makefile("rb") as lines:
                    for request in lines:
                        with socket.socket(socket.AF_UNIX) as upstream:
                            upstream.connect(str(uds))
                            upstream.sendall(request)
                            upstream.shutdown(socket.SHUT_WR)
                            with upstream.makefile("rb") as reply:
                                conn.sendall(reply.read() + b"\n")

            thread = threading.Thread(target=transport, daemon=True)
            thread.start()
            serial_path = output / "guest.log"
            with serial_path.open("wb") as console:
                sp.run(["qemu-system-x86_64", "-machine", "q35", "-accel", "tcg", "-cpu", "max",
                        "-smp", "2", "-m", "512", "-display", "none", "-serial", "stdio", "-serial",
                        f"unix:{cable}", "-monitor", "none", "-no-reboot", "-nic", "none", "-kernel",
                        kernel, "-initrd", d / "initramfs.gz", "-append",
                        "console=ttyS0 panic=-1 quiet rdinit=/init"], stdout=console, stderr=sp.STDOUT,
                       check=True, timeout=120)
            thread.join(5)
        log = serial_path.read_text(errors="replace").splitlines()
        assert "REPLACED-GUEST-JOURNAL" in log and "PRIVATE-KEY-BOUNDARY-OK" in log, log[-12:]
        for prefix, name in (("J64=", "journal.jsonl"), ("C64=", "certificate.json")):
            row = next(s for s in log if s.startswith(prefix))
            (output / name).write_bytes(base64.b64decode(row[len(prefix):]))
        (output / "receipt.json").write_bytes(ev("fetch", "--store", d / "store", "--run-id", rid))
    finally:
        service.terminate()
        service.wait()
    verdict = ev("audit", "--journal", output / "journal.jsonl", "--certificate", output / "certificate.json",
                 "--expected-policy", output / "policy.json", "--receipt", output / "receipt.json",
                 "--run-id", rid, "--trusted-signer", signer, "--trusted-witness", witness)
    (output / "audit.json").write_bytes(verdict)
    assert json.loads(verdict)["status"] == "witnessed_final"
    print(verdict.decode())
