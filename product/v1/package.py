"""Prepare an offline experimental preview kit from a clean commit and both locked release builds."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tomllib

from inventory import inventory

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGETS = ["aarch64-apple-darwin", "x86_64-unknown-linux-musl"]


def cmd(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


p = argparse.ArgumentParser(description=__doc__)
p.add_argument("output", type=Path, help="new directory outside checkout")
p.add_argument("darwin", type=Path)
p.add_argument("linux", type=Path)
args = p.parse_args()
if cmd("git", "status", "--porcelain"):
    p.error("package from a clean checkout")
revision = cmd("git", "rev-parse", "HEAD")
version = tomllib.loads((ROOT / "crates/governor/Cargo.toml").read_text())["package"][
    "version"
]
out = args.output.resolve()
if out.is_relative_to(ROOT):
    p.error("use an output outside the source tree")
out.mkdir(parents=True, exist_ok=False)
kit = out / "korg-v1-review"
kit.mkdir()


def copy(src, dst):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)


for f in ("governor-audit", "accept.py", "demo.py", "install-review.py"):
    copy(HERE / f, kit / f)
for f in ("audit.py", "calculus.py", "graph.json", "schema.json"):
    copy(ROOT / "research/claims" / f, kit / "lib" / f)
for f in ("LICENSE", "LICENSE-APACHE"):
    copy(ROOT / f, kit / f)
for name in ("index.html", "OPERATIONS.md", "RELEASE.md", "REVIEW.md"):
    copy(ROOT / "docs/v1" / name, kit / name)
(kit / "REVISION").write_text(revision + "\n")
builds = {}
for target, binary in zip(TARGETS, (args.darwin, args.linux), strict=True):
    record = json.loads((binary.parent / "build.json").read_text())
    if (
        record["revision"],
        record["target"],
        record["sha256"],
        record["lock_sha256"],
    ) != (revision, target, sha(binary), sha(ROOT / "Cargo.lock")):
        raise ValueError("build record does not match candidate and executable")
    builds[target] = record
    arch = cmd("file", "-b", str(binary.resolve()))
    markers = (
        ("Mach-O", "64-bit", "arm64", "executable")
        if target == TARGETS[0]
        else ("ELF 64-bit LSB",)
    )
    if not all(marker in arch for marker in markers):
        raise ValueError(arch)
    if target == TARGETS[1] and ("x86-64" not in arch or ("static" not in arch)):
        raise ValueError(arch)
    copy(binary, kit / "bin" / target / "governor")
    with tarfile.open(out / f"governor-{version}-{target}.tar.gz", "w:gz") as tar:
        tar.add(binary, arcname="governor")
inventory(ROOT, kit, TARGETS, builds)
(kit / "PROVENANCE.json").write_text(
    json.dumps(
        dict(
            source_revision=revision,
            version=version,
            builder="locally assembled from supplied locked release images; unsigned",
            packager_host=cmd("uname", "-sm"),
            packaging_command="product/v1/package.py",
            rustc=cmd("rustc", "-vV"),
            cargo=cmd("cargo", "-V"),
            lock_sha256=sha(ROOT / "Cargo.lock"),
            builds=builds,
            images={t: sha(kit / "bin" / t / "governor") for t in TARGETS},
        ),
        indent=2,
    )
    + "\n"
)
(kit / "SHA256SUMS").write_text(
    "".join(
        f"{sha(f)}  {f.relative_to(kit)}\n"
        for f in sorted(kit.rglob("*"))
        if f.is_file()
    )
)
archive = out / f"korg-preview-{version}.tar.gz"
with tarfile.open(archive, "w:gz") as tar:
    tar.add(kit, arcname=kit.name)
with tarfile.open(out / f"governor-notices-{version}.tar.gz", "w:gz") as legal:
    for name in (
        "notices",
        "source",
        "LICENSE",
        "LICENSE-APACHE",
        "DEPENDENCIES.json",
        "DISTRIBUTION.json",
        "PROVENANCE.json",
    ):
        legal.add(kit / name, arcname=name)
(out / "SHA256SUMS").write_text(
    "".join(f"{sha(f)}  {f.name}\n" for f in sorted(out.glob("*.tar.gz")))
)
print(revision, archive, sha(archive))
