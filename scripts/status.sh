#!/usr/bin/env bash
# Show implementation status per crate: "stub" modules (only `//! TODO`) vs implemented modules.
# Run from the repository root: ./scripts/status.sh
set -euo pipefail
cd "$(dirname "$0")/.."
printf '%-22s %-8s %-8s\n' crate implemented stub
for dir in crates/* frontends/*; do
  [ -d "$dir/src" ] || continue
  done_n=0; stub_n=0
  for f in "$dir"/src/*.rs; do
    [ "$(basename "$f")" = lib.rs ] || [ "$(basename "$f")" = main.rs ] && continue
    if grep -q '^//! TODO' "$f" && [ "$(grep -vc '^\s*$' "$f")" -le 1 ]; then stub_n=$((stub_n+1)); else done_n=$((done_n+1)); fi
  done
  printf '%-22s %-8s %-8s\n' "$(basename "$dir")" "$done_n" "$stub_n"
done
