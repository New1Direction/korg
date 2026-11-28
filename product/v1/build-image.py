"""Save Cargo's actual linked output and an unsigned build record for a clean revision."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

root = Path(__file__).resolve().parents[2]
p = argparse.ArgumentParser(description=__doc__)
p.add_argument("target", choices=["aarch64-apple-darwin", "x86_64-unknown-linux-musl"])
p.add_argument("out", type=Path, help="new directory outside checkout")
args = p.parse_args()


def get(*cmd):
    return subprocess.check_output(cmd, cwd=root, text=True).strip()


def clean():
    if get("git", "status", "--porcelain"):
        p.error("build from a clean checkout")


clean()
rev = get("git", "rev-parse", "HEAD")
rustc = get("rustc", "-vV")
flags = [
    "cargo",
    "build",
    "--release",
    "--locked",
    "-p",
    "governor",
    "--message-format=json-render-diagnostics",
]
if "host: " + args.target not in rustc.splitlines():
    flags.extend(["--target", args.target])
events = [json.loads(line) for line in get(*flags).splitlines()]
images = [
    e["executable"]
    for e in events
    if e.get("reason") == "compiler-artifact"
    and e["target"]["name"] == "governor"
    and "bin" in e["target"]["kind"]
    and e.get("executable")
]
if len(images) != 1 or get("git", "rev-parse", "HEAD") != rev:
    raise ValueError("candidate/source mismatch")
clean()
if args.out.resolve().is_relative_to(root):
    p.error("use an output directory outside the checkout")
args.out.mkdir(parents=True, exist_ok=False)
image = args.out / "governor"
shutil.copy2(images[0], image)
record = dict(
    revision=rev,
    target=args.target,
    sha256=hashlib.sha256(image.read_bytes()).hexdigest(),
    lock_sha256=hashlib.sha256((root / "Cargo.lock").read_bytes()).hexdigest(),
    command=flags,
    rustc=rustc,
    cargo=get("cargo", "-V"),
)
(args.out / "build.json").write_text(json.dumps(record, indent=2) + "\n")
