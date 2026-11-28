"""Record both resolved governor builds, source checksums and redistribution material."""

import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tomllib
from pathlib import Path


def inventory(root, kit, targets, builds):
    lock = tomllib.loads((root / "Cargo.lock").read_text())
    checks = {
        (p["name"], p["version"]): p["checksum"]
        for p in lock["package"]
        if "checksum" in p
    }
    cache = (
        Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
    )
    packages = {}
    for target in targets:
        rows = subprocess.check_output(
            [
                "cargo",
                "tree",
                "--offline",
                "--locked",
                "-p",
                "governor",
                "--target",
                target,
                "--edges",
                "normal,build",
                "--prefix",
                "depth",
                "--format",
                "{p}|{l}|{f}",
            ],
            cwd=root,
            text=True,
        )
        stack = []
        for row in rows.splitlines():
            dep, lic, features = row.removesuffix(" (*)").split("|")
            depth, name, ver = re.match(r"^(\d+)(\S+) v(\S+)", dep).groups()
            depth = int(depth)
            ident = f"{name}@{ver}"
            record = packages.setdefault(
                ident,
                dict(
                    crate=name,
                    version=ver,
                    license=lic,
                    features={},
                    dependencies={},
                    notices=[],
                ),
            )
            record["features"].setdefault(target, set()).update(
                filter(None, features.split(","))
            )
            record["dependencies"].setdefault(target, set())
            if depth:
                packages[stack[depth - 1]]["dependencies"][target].add(ident)
            stack[depth:] = [ident]
    for p in packages.values():
        name, ver = p["crate"], p["version"]
        for field in ("features", "dependencies"):
            p[field] = {k: sorted(v) for k, v in p[field].items()}
        if (name, ver) not in checks:
            if name not in ("governor", "korg-registry", "korg-core", "korg-ledger"):
                raise ValueError("unregistered path dependency")
            p.update(
                source=f"crates/{name}",
                revision=builds[targets[0]]["revision"],
                notices=["LICENSE", "LICENSE-APACHE"],
            )
            continue
        archive = next(cache.glob(f"*/{name}-{ver}.crate"))
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        if checksum != checks[name, ver]:
            raise ValueError(f"{name}: archive differs from Cargo.lock")
        p.update(
            sha256=checksum,
            source=f"https://static.crates.io/crates/{name}/{name}-{ver}.crate",
        )
        prefix = Path(f"{name}-{ver}")
        with tarfile.open(archive) as tar:
            meta = tomllib.loads(
                tar.extractfile(str(prefix / "Cargo.toml")).read().decode()
            )["package"]
            p.update(
                authors=meta.get("authors", []),
                repository=meta.get("repository"),
                proc_macro=False,
            )
            manifest = tomllib.loads(
                tar.extractfile(str(prefix / "Cargo.toml")).read().decode()
            )
            p["proc_macro"] = manifest.get("lib", {}).get("proc-macro", False)
            for entry in tar:
                path = Path(entry.name).relative_to(prefix)
                if not entry.isfile() or ".." in path.parts:
                    continue
                if path.name.lower().startswith(
                    ("license", "licence", "notice", "copying", "copyright", "authors")
                ) or (name == "yasna" and str(path) == "README.md"):
                    dest = Path("notices") / prefix / path
                    (kit / dest).parent.mkdir(parents=True, exist_ok=True)
                    (kit / dest).write_bytes(tar.extractfile(entry).read())
                    p["notices"].append(str(dest))
        if not p["notices"] or not p["license"]:
            raise ValueError(f"missing license record for {name}")
        if "MPL-2.0" in p["license"]:
            dest = Path("source") / archive.name
            (kit / dest).parent.mkdir(exist_ok=True)
            shutil.copyfile(archive, kit / dest)
            p["corresponding_source"] = str(dest)
    docs = (
        Path(
            subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        )
        / "share/doc/rust"
    )
    tool = kit / "notices/rust-distribution"
    tool.mkdir()
    for f in ("COPYRIGHT-library.html", "COPYRIGHT.html"):
        shutil.copyfile(docs / f, tool / f)
    shutil.copytree(docs / "licenses", tool / "licenses")
    shutil.copyfile(
        root / "product/v1/licenses/musl-1.2.5-COPYRIGHT", tool / "musl-1.2.5-COPYRIGHT"
    )
    (kit / "DEPENDENCIES.json").write_text(
        json.dumps([packages[k] for k in sorted(packages)], indent=2) + "\n"
    )
    (kit / "DISTRIBUTION.json").write_text(
        json.dumps(
            dict(
                scope="Both governor binaries, bundled Python scripts, auditor profile, distribution data and notices; SHA256SUMS identifies individual files.",
                builds=builds,
                cargo="DEPENDENCIES.json",
                native={
                    "ring": "Bundled BoringSSL-derived C/assembly, fiat-crypto and other credited inputs; see ring notices.",
                    "zstd-sys": "Vendored Zstandard C library; version in crate build metadata.",
                    "webpki-roots": "Embedded CCADB-derived root data, distributed with CDLA-Permissive-2.0.",
                    "icu": "Compiled Unicode/ICU data; included Unicode notices.",
                    "rust": "Compiler-matched std, alloc, core, compiler intrinsics and unwind runtime; see Rust distribution notices.",
                    "linux": "Rust target self-contained musl 1.2.5 C runtime, startup objects and unwind support.",
                    "darwin": "System frameworks and libSystem supplied by macOS; load commands are inspectable with otool -L.",
                },
                prerequisites=[
                    "Python >=3.11 standard library (supplied by operator)",
                    "supported operating system",
                ],
                excluded=[
                    "Lean",
                    "HOL4",
                    "arm64-hol",
                    "proof images",
                    "historical executables",
                    "VMs",
                    "operator records",
                    "reviewer feedback",
                ],
            ),
            indent=2,
        )
        + "\n"
    )
