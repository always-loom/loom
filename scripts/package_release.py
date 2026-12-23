#!/usr/bin/env python3
"""Validate a tag and package release assets from built binaries."""
import argparse
import gzip
import io
import os
from pathlib import Path
import re
import tarfile
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
TARGETS = (
    "x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl",
    "x86_64-apple-darwin", "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc",
)


def version_for(tag):
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    if not re.fullmatch(r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?", tag):
        raise SystemExit(f"Invalid release tag: {tag}")
    if tag != f"v{version}":
        raise SystemExit(f"Tag {tag} does not match Cargo version {version}.")
    return version


def package(version, target, output):
    windows = target.endswith("windows-msvc")
    name = "nonius.exe" if windows else "nonius"
    binary = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / target / "release" / name
    files = {
        name: (binary.read_bytes(), 0o755),
        "README": (f"Nonius {version}\nTarget: {target}\nRun {name} --version, then {name} setup.\n".encode(), 0o644),
    }
    if (ROOT / "LICENSE").is_file():
        files["LICENSE"] = ((ROOT / "LICENSE").read_bytes(), 0o644)
    if (ROOT / "THIRD_PARTY_NOTICES.txt").is_file():
        files["THIRD_PARTY_NOTICES.txt"] = (
            (ROOT / "THIRD_PARTY_NOTICES.txt").read_bytes(),
            0o644,
        )
    output.mkdir(parents=True, exist_ok=True)
    basename = f"nonius-{version}-{target}"
    if windows:
        with zipfile.ZipFile(output / f"{basename}.zip", "w") as archive:
            for filename, (data, mode) in files.items():
                member = zipfile.ZipInfo(filename)
                member.create_system = 3
                member.external_attr = (0o100000 | mode) << 16
                archive.writestr(member, data, compress_type=zipfile.ZIP_DEFLATED)
    else:
        with (output / f"{basename}.tar.gz").open("wb") as stream:
            with gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0) as compressed:
                with tarfile.open(fileobj=compressed, mode="w") as archive:
                    for filename, (data, mode) in files.items():
                        member = tarfile.TarInfo(filename)
                        member.size, member.mode = len(data), mode
                        archive.addfile(member, io.BytesIO(data))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--target", choices=TARGETS)
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    options = parser.parse_args()
    version = version_for(options.tag)
    if options.target:
        package(version, options.target, options.output)
    else:
        print(version)


if __name__ == "__main__":
    main()
