#!/usr/bin/env python3
"""Copy Nonius installer bytes to a website checkout and update download metadata."""
import argparse
import hashlib
import json
from pathlib import Path
import tomllib


ROOT = Path(__file__).resolve().parents[1]
NAMES = ("install.sh", "install.ps1")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("website", type=Path)
    parser.add_argument("--release-assets", type=Path, help="Direktori unduhan aset GitHub Release")
    parser.add_argument("--laravel", action="store_true")
    options = parser.parse_args()
    source = options.release_assets or ROOT
    workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
    repo = workspace["package"]["repository"]
    website = workspace["metadata"]["release"]["website"]
    manifest = {}
    if options.release_assets:
        for line in (source / "SHA256SUMS").read_text().splitlines():
            digest, name = line.split(maxsplit=1)
            if name in NAMES:
                if name in manifest:
                    raise SystemExit(f"Checksum ganda: {name}")
                manifest[name] = digest
    data = {name: (source / name).read_bytes() for name in NAMES}
    checksums = {name: hashlib.sha256(content).hexdigest() for name, content in data.items()}
    if options.release_assets and manifest != checksums:
        raise SystemExit("Release installer checksum does not match.")
    if not options.release_assets:
        release_base = f"{repo}/releases".encode()
        if any(release_base not in content for content in data.values()):
            raise SystemExit("Installer repository does not match Cargo.toml.")
    if options.laravel:
        if not (options.website / "artisan").is_file():
            raise SystemExit("Laravel checkout must contain artisan.")
        directory = options.website / "storage" / "app" / "installers"
        metadata = directory / "checksums.json"
    else:
        if not (options.website / "next.config.ts").is_file():
            raise SystemExit("Next.js checkout must contain next.config.ts.")
        directory = options.website / "public"
        metadata = options.website / "src" / "lib" / "nonius-installers.json"
    directory.mkdir(parents=True, exist_ok=True)
    for name, content in data.items():
        path = directory / name
        draft = path.with_name(f".{path.name}.tmp")
        draft.write_bytes(content)
        draft.replace(path)
    output = {"repository": repo, "website": website, "sha256": checksums}
    metadata.write_text(json.dumps(output, indent=2) + "\n")
    for name, digest in checksums.items():
        print(f"{digest}  {name}")


if __name__ == "__main__":
    main()
