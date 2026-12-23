#!/usr/bin/env bash
# Check cross-target compilation from Linux (does not run tests; foreign binaries cannot be executed).
# This is a quick check for `cfg`/OS API errors. Behavior is verified by native CI
# (Ubuntu/macOS/Windows) and the manual test list in docs/PLATFORMS.md.
#
# Crates with C dependencies (e.g. bundled rusqlite in nonius-session and aws-lc-sys through reqwest
# in nonius-provider/nonius-mcp) need a C compiler for foreign targets, so they and their dependents are
# excluded here; native CI covers them. Update EXCLUDE when adding a new C dependency.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGETS=(
  x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
  x86_64-apple-darwin aarch64-apple-darwin
  x86_64-pc-windows-msvc aarch64-pc-windows-msvc
)
EXCLUDE=(nonius-session nonius-memory nonius-provider nonius-agent nonius-core nonius-cli nonius-tui nonius-exec nonius-server nonius-gateway nonius-mcp nonius-plugin nonius-installer)

if command -v rustup >/dev/null 2>&1; then
  for t in "${TARGETS[@]}"; do rustup target add "$t"; done
fi

args=()
for e in "${EXCLUDE[@]}"; do args+=(--exclude "$e"); done

for t in "${TARGETS[@]}"; do
  echo "== cargo check --target $t =="
  cargo check --workspace --locked "${args[@]}" --target "$t"
done
echo "OK: compilation passed for ${TARGETS[*]} (excluded crates: ${EXCLUDE[*]})"
