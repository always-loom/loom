#!/usr/bin/env bash
# Check for dependencies that are not on the latest version. Project policy: ALWAYS use the latest.
set -euo pipefail
cd "$(dirname "$0")/.."
echo "== Changes that would occur if 'cargo update' were run =="
cargo update --dry-run 2>&1 | tail -n +1
echo
echo "== Latest direct dependency versions (workspace.dependencies) =="
sed -n '/^\[workspace\.dependencies\]/,$p' Cargo.toml | grep -E '^[a-z0-9_-]+ *=' | grep -v '^nonius-' | cut -d' ' -f1 | sort -u | while read -r name; do
  [ -z "$name" ] && continue
  cargo search "$name" --limit 1 2>/dev/null | head -1
done
