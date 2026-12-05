#!/usr/bin/env bash
# Cek KOMPILASI lintas target dari Linux (tidak menjalankan tes; binary asing tidak bisa dieksekusi).
# Ini pengaman cepat untuk kesalahan `cfg`/API OS. Kebenaran perilaku tetap dibuktikan CI native
# (ubuntu/macos/windows) dan daftar uji manual di docs/PLATFORMS.md.
#
# Crate yang membawa dependensi C (mis. rusqlite "bundled" di loom-session dan aws-lc-sys lewat reqwest
# di loom-provider) butuh compiler C untuk target asing, jadi dikecualikan di sini beserta crate yang
# bergantung padanya; CI native mencakupnya. Perbarui EXCLUDE saat dependensi C baru ditambahkan.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGETS=(x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin)
EXCLUDE=(loom-session loom-provider loom-agent loom-core loom-cli loom-tui loom-exec loom-server loom-gateway)

if command -v rustup >/dev/null 2>&1; then
  for t in "${TARGETS[@]}"; do rustup target add "$t"; done
fi

args=()
for e in "${EXCLUDE[@]}"; do args+=(--exclude "$e"); done

for t in "${TARGETS[@]}"; do
  echo "== cargo check --target $t =="
  cargo check --workspace --locked "${args[@]}" --target "$t"
done
echo "OK: kompilasi lulus untuk ${TARGETS[*]} (crate dikecualikan: ${EXCLUDE[*]})"
