#!/usr/bin/env bats

setup() {
    root="$BATS_TEST_TMPDIR"
    installer="$BATS_TEST_DIRNAME/../../install.sh"
    lib="$root/functions.sh"
    sed '$d' "$installer" >"$lib"
    export HOME="$root/home" NONIUS_HOME="$root/home/.nonius"
    export TMPDIR="$root/tmp" NONIUS_INSTALL_DIR="$root/home/with space/bin"
    export LANG=C LC_ALL=C CI=1 SHELL=/bin/bash
    export NONIUS_SKIP_SETUP=1
    unset NONIUS_RELEASE_DIR NONIUS_RELEASE_BASE NONIUS_VERSION NONIUS_NO_MODIFY_PATH
    mkdir -p "$HOME" "$TMPDIR"
    source "$lib"
    target=$(detect_target "$(uname -s)" "$(uname -m)" "${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-}}")
    case "$target" in *windows*) command_path="$NONIUS_INSTALL_DIR/nonius.exe" ;; *) command_path="$NONIUS_INSTALL_DIR/nonius" ;; esac
}

teardown() {
    if [[ -n "${server:-}" ]]; then kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; fi
}

start_release() {
    python3 "$BATS_TEST_DIRNAME/fixture.py" "$root/release" "$target" 9.1.2 "$1" >"$root/server.log" 2>&1 3>&- &
    server=$!
    for _ in {1..150}; do
        [[ -f "$root/release/port" ]] && break
        kill -0 "$server" || { cat "$root/server.log"; return 1; }
        sleep 0.2
    done
    export NONIUS_RELEASE_BASE="https://127.0.0.1:$(cat "$root/release/port")/releases"
    export CURL_CA_BUNDLE="$root/release/cert.pem"
    if command -v cygpath >/dev/null; then export CURL_CA_BUNDLE="$(cygpath -w "$CURL_CA_BUNDLE")"; fi
}

install() {
    "${NONIUS_TEST_SHELL:-sh}" "$installer" "$@" </dev/null
}

@test "target detection includes Rosetta, emulated Windows and WSL" {
    [[ "$(detect_target Darwin x86_64 1)" == aarch64-apple-darwin ]]
    [[ "$(detect_target CYGWIN_NT-10.0 x86_64 ARM64)" == aarch64-pc-windows-msvc ]]
    [[ "$(detect_target MINGW32_NT-10.0 i686 AMD64)" == x86_64-pc-windows-msvc ]]
    [[ "$(detect_target Linux aarch64 microsoft)" == aarch64-unknown-linux-musl ]]
    run detect_target Linux i686 ""
    [[ "$status" == 3 ]]
}

@test "argument and JSON handling in a closed stdin session" {
    run install --version ../wrong --json
    [[ "$status" == 2 ]]
    [[ "$output" == *'"failed_stage":"arguments"'* ]]
    run install --purge
    [[ "$status" == 2 ]]
    run install --bin-dir
    [[ "$status" == 2 ]]
}

@test "dry run has no side effects and uses a plain output snapshot" {
    [[ "$release_base_default" == https://github.com/koff1ee/nonius/releases ]]
    run install --dry-run --plain --version 9.1.2 --no-modify-path
    [[ "$status" == 0 ]]
    expected=$(printf 'Nonius Installer\nAI coding agent for your terminal\n[1/5] [ok] Detected %s\nDry run %s\n%s/download/v9.1.2/SHA256SUMS' \
        "$target" "$command_path" "$release_base_default")
    [[ "$output" == "$expected" ]]
    [[ ! -e "$NONIUS_HOME" && ! -e "$HOME/.bashrc" ]]
}

@test "an unset SHELL uses the standard profile" {
    unset SHELL
    run install --dry-run --plain
    [[ "$status" == 0 && "$output" == *"$HOME/.profile"* ]]
}

@test "HTTPS latest and pinned install, repeat and uninstall" {
    start_release good
    run install --no-modify-path --json
    [[ "$status" == 0 ]]
    [[ "$output" == *'"version":"9.1.2"'* ]]
    [[ "$("$command_path" --version)" == "nonius 9.1.2" ]]
    run install --no-modify-path --version 9.1.2
    [[ "$status" == 0 && "$output" == *'Already installed'* ]]
    run install --no-modify-path --version 9.1.2 --force
    [[ "$status" == 0 && "$output" == *'checksum verified'* ]]
    run install --uninstall --no-modify-path
    [[ "$status" == 0 && ! -e "$command_path" && -s "$NONIUS_HOME/logs/install.log" ]]
    run install --uninstall --no-modify-path
    [[ "$status" == 0 ]]
    run install --uninstall --purge --no-modify-path
    [[ "$status" == 2 && -d "$NONIUS_HOME" ]]
    run install --uninstall --purge --yes --no-modify-path
    [[ "$status" == 0 && ! -e "$NONIUS_HOME" ]]
}

@test "PATH blocks preserve content, quote filenames, and are idempotent" {
    if [[ "$target" == *windows* ]]; then skip 'Unix shell profile'; fi
    printf '# preserved\n' >"$HOME/.bashrc"
    export NONIUS_INSTALL_DIR="$root/home/with 'quote/bin"
    start_release good
    run install
    [[ "$status" == 0 ]]
    run install
    [[ "$status" == 0 ]]
    [[ "$(grep -c '^# >>> nonius >>>$' "$HOME/.bashrc")" == 1 ]]
    run sh -c '. "$1"; . "$1"; printf "%s\n" "$PATH"' sh "$HOME/.bashrc"
    [[ "$status" == 0 && "$output" == "$NONIUS_INSTALL_DIR:"* ]]
    [[ "${output#"$NONIUS_INSTALL_DIR:"}" != *"$NONIUS_INSTALL_DIR:"* ]]
    run install --uninstall
    [[ "$status" == 0 ]]
    [[ "$(cat "$HOME/.bashrc")" == '# preserved' ]]
}

@test "incorrect checksum fails with code 5 and cleans staging" {
    start_release checksum
    run install --no-modify-path --json
    [[ "$status" == 5 && "$output" == *'"failed_stage":"verify"'* ]]
    [[ ! -e "$command_path" && -z "$(ls -A "$TMPDIR")" ]]
}

@test "matching checksum with corrupt archive fails without replacing binary" {
    start_release archive
    run install --no-modify-path --json
    [[ "$status" == 1 && "$output" == *'"failed_stage":"install"'* ]]
    [[ ! -e "$command_path" && -z "$(ls -A "$TMPDIR")" ]]
}

@test "404 means the release could be unpublished" {
    start_release 404
    run install --no-modify-path
    [[ "$status" == 4 && "$output" == *'may not be published yet'* ]]
}

@test "interrupted network transfer and non-HTTPS redirect fail closed" {
    for scenario in disconnect redirect; do
        start_release "$scenario"
        run install --no-modify-path
        [[ "$status" == 4 && ! -e "$command_path" ]]
        kill "$server"
        wait "$server" 2>/dev/null || true
        server=
        rm -f "$root/release/port"
    done
}
