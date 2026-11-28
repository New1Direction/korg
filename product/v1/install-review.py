"""Install the verified reviewer kit into a new user-owned directory."""

import argparse
import hashlib
from pathlib import Path
import os
import platform
import shutil
import tempfile

kit = Path(__file__).resolve().parent
p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--prefix", type=Path, default=Path.home() / ".local/opt/korg-v1")
args = p.parse_args()
target = {
    ("Darwin", "arm64"): "aarch64-apple-darwin",
    ("Linux", "x86_64"): "x86_64-unknown-linux-musl",
}.get((platform.system(), platform.machine()))
if target is None:
    p.exit(1, "Supported reviewer hosts: Apple Silicon macOS and x86-64 Linux.\n")
dest = args.prefix.absolute()
if dest.exists():
    p.exit(1, f"Destination exists. Select a fresh --prefix: {dest}\n")
# Enrollment of the outer archive digest is independent of this transport check.
manifest = {}
for line in (kit / "SHA256SUMS").read_text().splitlines():
    digest, name = line.split("  ", 1)
    if name in manifest or Path(name).is_absolute() or ".." in Path(name).parts:
        p.exit(1, "Invalid checksum entry.\n")
    with (kit / name).open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            p.exit(1, f"Checksum mismatch: {name}\n")
    manifest[name] = digest
dest.parent.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
    stage = Path(tmp) / "install"
    stage.mkdir()
    for src, name in [
        (f"bin/{target}/governor", "governor"),
        ("governor-audit", "governor-audit"),
        *(
            (f"lib/{x}", f"lib/{x}")
            for x in ("audit.py", "calculus.py", "graph.json", "schema.json")
        ),
    ]:
        if src not in manifest:
            p.exit(1, f"Missing checksum: {src}\n")
        out = stage / name
        out.parent.mkdir(exist_ok=True)
        shutil.copyfile(kit / src, out)
        if "/" not in name:
            out.chmod(0o755)
    os.rename(stage, dest)
print(dest)
