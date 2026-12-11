#!/usr/bin/env python3
"""Generate THIRD_PARTY_NOTICES.txt from locked Cargo metadata."""
import argparse
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Cargo target triple for platform filtering")
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "THIRD_PARTY_NOTICES.txt",
        help="Output notice file path",
    )
    options = parser.parse_args()

    cmd = ["cargo", "metadata", "--format-version", "1", "--locked"]
    if options.target:
        cmd.extend(["--filter-platform", options.target])
    raw = subprocess.check_output(cmd, cwd=ROOT, text=True)
    data = json.loads(raw)

    lines = ["Third-Party Dependencies\n", "========================\n\n"]
    for pkg in sorted(data["packages"], key=lambda p: (p["name"], p["version"])):
        if pkg.get("source") is None:
            continue
        license_str = pkg.get("license") or "UNKNOWN"
        repo = pkg.get("repository") or ""
        lines.append(f"- {pkg['name']} {pkg['version']} ({license_str}) {repo}\n".rstrip() + "\n")

    options.output.write_text("".join(lines), encoding="utf-8")
    print(f"Wrote {options.output}")


if __name__ == "__main__":
    main()
