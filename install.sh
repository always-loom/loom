#!/bin/sh
set -eu

# Nama repositori untuk skrip mandiri. NONIUS_RELEASE_BASE juga dipakai oleh fixture HTTPS.
release_base_default=https://github.com/koff1ee/nonius/releases

message() {
    case "$1" in
        title) en='Nonius Installer'; id='Instalator Nonius' ;;
        tagline) en='AI coding agent for your terminal'; id='Agent coding AI untuk terminal Anda' ;;
        platform) en='Detected'; id='Terdeteksi' ;;
        unsupported) en='Unsupported system or architecture. See the supported targets in the install guide.'; id='Sistem atau arsitektur belum didukung. Lihat target di panduan instalasi.' ;;
        resolve) en='Resolving release'; id='Mencari rilis' ;;
        location) en='Install directory'; id='Lokasi pemasangan' ;;
        path) en='Add to PATH'; id='Tambahkan ke PATH' ;;
        download) en='Downloading'; id='Mengunduh' ;;
        verified) en='SHA-256 checksum verified'; id='Checksum SHA-256 cocok' ;;
        installed) en='Installed'; id='Terpasang' ;;
        current) en='Already installed'; id='Sudah terpasang' ;;
        removed) en='Uninstalled'; id='Dicopot' ;;
        plan) en='Dry run'; id='Simulasi' ;;
        confirm) en='Permanently remove Nonius data'; id='Hapus permanen data Nonius' ;;
        cancelled) en='Cancelled'; id='Dibatalkan' ;;
        purge_yes) en='Use --yes to confirm data removal without a terminal.'; id='Gunakan --yes untuk mengonfirmasi penghapusan data tanpa terminal.' ;;
        unsafe_path) en='Unsafe path. Choose an absolute user directory without control characters or colons.'; id='Path tidak aman. Pilih direktori pengguna absolut tanpa karakter kontrol atau titik dua.' ;;
        args) en='Invalid arguments. See --help.'; id='Argumen salah. Lihat --help.' ;;
        unavailable) en='Release could not be downloaded. It may not be published yet. Check Releases, the version, and your HTTPS proxy.'; id='Rilis gagal diunduh atau belum tersedia. Periksa halaman Releases, versi, dan proxy HTTPS.' ;;
        checksum) en='Release checksum is missing, ambiguous, or incorrect. Download again from GitHub Releases.'; id='Checksum rilis hilang, ambigu, atau salah. Unduh ulang dari GitHub Releases.' ;;
        tools) en='Install curl or GNU wget and a SHA-256 tool (sha256sum or shasum), then retry.'; id='Pasang curl atau GNU wget serta sha256sum atau shasum, lalu coba lagi.' ;;
        archive) en='Cannot extract the release. Check the archive and install unzip or Python 3 for Windows targets, or tar for Unix targets.'; id='Arsip gagal diekstrak. Pasang unzip atau Python 3 untuk target Windows, atau tar untuk target Unix.' ;;
        write) en='Cannot write or remove files. Check the directory permissions and close running Nonius processes.'; id='Berkas gagal ditulis atau dihapus. Periksa izin direktori dan tutup proses Nonius.' ;;
        invalid_bin) en='The release binary could not report its expected version. Check the target and download again.'; id='Binary gagal melaporkan versi yang diharapkan. Periksa target lalu unduh ulang.' ;;
        manual_path) en='Add this directory to your PATH manually'; id='Tambahkan direktori ini ke PATH secara manual' ;;
        terminal) en='Open a new terminal to use the updated PATH.'; id='Buka terminal baru untuk memakai PATH yang diperbarui.' ;;
        next) en='Next'; id='Langkah berikutnya' ;;
        setup) en='Run the setup wizard now? [Y/n]'; id='Jalankan wizard konfigurasi sekarang? [Y/n]' ;;
        setup_failed) en='Setup ended early. Run nonius setup to try again.'; id='Wizard berhenti. Jalankan nonius setup untuk mencoba lagi.' ;;
        winpath) en='Windows user PATH'; id='PATH pengguna Windows' ;;
        usage) en='Usage'; id='Pemakaian' ;;
    esac
    if [ "${language:-en}" = id ]; then printf '%s' "$id"; else printf '%s' "$en"; fi
}

detect_target() {
    case "$1:$3" in
        Darwin:1) set -- "$1" arm64 ;;
        MINGW*:ARM64|MSYS*:ARM64|CYGWIN*:ARM64|MINGW*:arm64|MSYS*:arm64|CYGWIN*:arm64) set -- "$1" arm64 ;;
        MINGW*:AMD64|MSYS*:AMD64|CYGWIN*:AMD64) set -- "$1" amd64 ;;
    esac
    case "$2" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
        *) return 3 ;;
    esac
    case "$1" in
        Linux) printf '%s-unknown-linux-musl\n' "$arch" ;;
        Darwin) printf '%s-apple-darwin\n' "$arch" ;;
        MINGW*|MSYS*|CYGWIN*) printf '%s-pc-windows-msvc\n' "$arch" ;;
        *) return 3 ;;
    esac
}

valid_version() {
    printf '%s\n' "$1" | LC_ALL=C awk '
        NR == 1 && /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/ { ok = 1 }
        END { exit !(NR == 1 && ok) }'
}

select_archive() {
    LC_ALL=C awk -v suffix="-$2.$3" -v requested="$4" '
        BEGIN { prefix = "nonius-" }
        {
            name = $2
            sub(/^\*/, "", name)
            if (index(name, prefix) != 1 || substr(name, length(name) - length(suffix) + 1) != suffix) next
            version = substr(name, length(prefix) + 1, length(name) - length(suffix) - length(prefix))
            if (requested != "latest" && version != requested) next
            count++
            if (NF == 2 && length($1) == 64 && $1 !~ /[^[:xdigit:]]/) result = tolower($1) " " version " " name
        }
        END { if (count != 1 || result == "") exit 1; print result }' "$1"
}

usage() {
    printf '%s: install.sh [options]\n' "$(message usage)"
    printf '%s\n' '--version X.Y.Z  --bin-dir DIR  --no-modify-path  --yes|-y' \
        '--dry-run  --force  --uninstall [--purge]  --help' \
        '--non-interactive  --plain  --skip-setup  --verbose  --json'
}

json_string() {
    printf '%s\n' "$1" | LC_ALL=C awk '
        BEGIN { printf "\""; for (i = 1; i < 32; i++) ctl[sprintf("%c", i)] = sprintf("\\u%04x", i) }
        NR > 1 { printf "\\n" }
        { for (i = 1; i <= length($0); i++) {
            c = substr($0, i, 1)
            if (c == "\"" || c == "\\") printf "\\%s", c
            else if (c in ctl) printf "%s", ctl[c]
            else printf "%s", c
        } }
        END { printf "\"" }'
}

log() {
    printf '%s\n' "$*" >&2
    if [ -n "$log_file" ]; then printf '%s\n' "$*" >>"$log_file" || :; fi
}

die() {
    log "$error_mark $(message "$2")"
    exit "$1"
}

finish() {
    [ "$cursor_hidden" = 0 ] || printf '\033[?25h\n' >&2
    if [ -n "$download_pid" ]; then
        kill "$download_pid" 2>/dev/null || :
        wait "$download_pid" 2>/dev/null || :
    fi
    [ -z "$staged" ] || rm -f "$staged"
    [ -z "$temp" ] || rm -rf "$temp"
    if [ "$json" = 1 ]; then
        printf '{"outcome":%s,"version":%s,"target":%s,"path":%s,"failed_stage":%s,"exit_code":%s}\n' \
            "$(json_string "$outcome")" "$(json_string "$version")" "$(json_string "$target")" \
            "$(json_string "$destination")" "$(json_string "$stage")" "$1"
    fi
    return 0
}

prompt() {
    printf '%s ' "$1" >&3
    IFS= read -r answer <&3 || answer=
}

confirm_default_yes() {
    prompt "$1"
    case "$answer" in ''|y|Y|yes|YES|ya|YA) return 0 ;; *) return 1 ;; esac
}

banner() {
    title=$(message title)
    tagline=$(message tagline)
    if [ "$interactive" = 1 ]; then
        columns=${COLUMNS:-$(tput cols 2>/dev/null || printf 80)}
        case "$columns" in ''|*[!0-9]*) columns=80 ;; esac
        if [ "$columns" -ge 60 ]; then
            printf '+----------------------------------------------------------+\n' >&2
            printf '| %-56s |\n' "$title" "$tagline" >&2
            printf '+----------------------------------------------------------+\n' >&2
            return
        fi
    fi
    log "$title"
    log "$tagline"
}

curl_https() {
    set -- -q --proto '=https' --proto-redir '=https' --tlsv1.2 --retry 3 \
        --connect-timeout 15 --max-time 600 -fL "$@"
    if [ "${curl_background:-0}" = 1 ]; then exec curl "$@"; fi
    curl "$@"
}

# GNU wget mengikuti redirect satu per satu agar skema setiap tujuan diperiksa.
wget_https() {
    if wget --help 2>&1 | LC_ALL=C grep -qi busybox; then
        log "$error_mark BusyBox wget does not support the required TLS and redirect flags; install curl."
        die 4 tools
    fi
    wget_url=$1 wget_output=$2 wget_hops=0
    while [ "$wget_hops" -lt 10 ]; do
        case "$wget_url" in https://*) ;; *) return 1 ;; esac
        if wget --no-config --secure-protocol=TLSv1_2 --max-redirect=0 --tries=4 \
            --timeout=30 --server-response -O "$wget_output" "$wget_url" 2>"$temp/wget.log"; then
            return 0
        fi
        wget_next=$(LC_ALL=C awk 'tolower($1) == "location:" { print $2; exit }' "$temp/wget.log")
        case "$wget_next" in
            https://*) wget_url=$wget_next ;;
            /*) wget_host=${wget_url#https://}; wget_url=https://${wget_host%%/*}$wget_next ;;
            *) return 1 ;;
        esac
        wget_hops=$((wget_hops + 1))
    done
    return 1
}

download() {
    if [ -n "$release_dir" ]; then
        cp "$release_dir/$2" "$3"
    elif command -v curl >/dev/null 2>&1; then
        curl_https -sS "$1/$2" -o "$3"
    else
        wget_https "$1/$2" "$3"
    fi
}

download_archive() {
    if [ "$interactive" = 0 ] || [ -n "$release_dir" ] || ! command -v curl >/dev/null 2>&1; then
        download "$1" "$2" "$3"
        return
    fi
    if [ "$extension" = zip ]; then
        curl_https -# "$1/$2" -o "$3"
        return
    fi
    # HEAD menyediakan ukuran, sementara GET tetap menulis langsung ke arsip sementara.
    total=$(curl_https -sSI "$1/$2" 2>/dev/null | LC_ALL=C awk '
        /^HTTP\// { size = "" }
        tolower($1) == "content-length:" { size = $2; sub(/\r$/, "", size) }
        END { if (size ~ /^[0-9]+$/) print size }')
    if [ "${total:-0}" -le 0 ]; then
        curl_https -# "$1/$2" -o "$3"
        return
    fi
    if [ "$color" = 1 ]; then cursor_hidden=1; printf '\033[?25l' >&2; fi
    curl_background=1 curl_https -sS "$1/$2" -o "$3" &
    download_pid=$!
    while kill -0 "$download_pid" 2>/dev/null; do
        count=0
        if [ -f "$3" ]; then count=$(LC_ALL=C wc -c <"$3"); fi
        progress "$count" "$total"
        sleep 1
    done
    if wait "$download_pid"; then download_status=0; else download_status=$?; fi
    download_pid=
    if [ "$download_status" = 0 ]; then progress "$total" "$total"; fi
    if [ "$cursor_hidden" = 1 ]; then printf '\033[?25h' >&2; cursor_hidden=0; fi
    printf '\n' >&2
    return "$download_status"
}

progress() {
    LC_ALL=C awk -v n="$1" -v total="$2" -v full="$full" -v empty="$empty" '
        BEGIN {
            pct = n * 100 / total
            if (pct > 100) pct = 100
            printf "\r  "
            for (i = 1; i <= 20; i++) printf "%s", i <= pct / 5 ? full : empty
            printf " %3d%%  %.1f/%.1f MB", pct, n / 1048576, total / 1048576
        }' >&2
}

checksum() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum <"$1"; else shasum -a 256 <"$1"; fi
}

profile_filter() {
    LC_ALL=C awk '
        $0 == "# >>> nonius >>>" { if (skip) bad = 1; skip = 1; next }
        $0 == "# <<< nonius <<<" { if (!skip) bad = 1; skip = 0; next }
        !skip { print }
        END { if (skip || bad) exit 1 }' "$1"
}

quote_path() {
    printf "'"
    if [ "$1" = fish ]; then
        printf '%s' "$bin_dir" | sed "s/\\\\/\\\\\\\\/g; s/'/\\\\'/g"
    else
        printf '%s' "$bin_dir" | sed "s/'/'\\\\''/g"
    fi
    printf "'"
}

edit_profile() {
    profile=$1
    [ "$2" = add ] || { [ -f "$profile" ] && grep -Fqx '# >>> nonius >>>' "$profile"; } || return 0
    mkdir -p "${profile%/*}" || return 1
    profile_tmp=$(mktemp "$temp/profile.XXXXXX") || return 1
    if [ -f "$profile" ]; then profile_filter "$profile" >"$profile_tmp" || return 1; fi
    if [ "$2" = add ]; then
        case "$profile" in
            */config.fish)
                printf '# >>> nonius >>>\nfish_add_path --path %s\n# <<< nonius <<<\n' "$(quote_path fish)" >>"$profile_tmp" ;;
            *)
                quoted=$(quote_path sh)
                # shellcheck disable=SC2016 # PATH dibaca oleh shell pengguna.
                printf '# >>> nonius >>>\ncase ":$PATH:" in\n  *:%s:*) ;;\n  *) export PATH=%s:"$PATH" ;;\nesac\n# <<< nonius <<<\n' \
                    "$quoted" "$quoted" >>"$profile_tmp" ;;
        esac
    fi
    # Tulis melalui symlink profil agar pengelola dotfiles tetap memakai tautannya.
    cat "$profile_tmp" >"$profile"
}

windows_path() {
    command -v powershell.exe >/dev/null 2>&1 && command -v cygpath >/dev/null 2>&1 || return 1
    entry=$(cygpath -aw "$bin_dir") || return 1
    # shellcheck disable=SC2016 # PowerShell menafsirkan variabel ini.
    NONIUS_PATH_ENTRY="$entry" NONIUS_PATH_ACTION="$1" powershell.exe -NoProfile -NonInteractive -Command '
        $ErrorActionPreference = "Stop"
        $entry = $env:NONIUS_PATH_ENTRY
        $old = [Environment]::GetEnvironmentVariable("Path", "User")
        $rest = @($old -split ";" | Where-Object {
            $_ -and [Environment]::ExpandEnvironmentVariables($_).TrimEnd("\") -ne $entry.TrimEnd("\")
        })
        if ($env:NONIUS_PATH_ACTION -eq "add") { $rest = @($entry) + $rest }
        $next = $rest -join ";"
        if ($old -ne $next) { [Environment]::SetEnvironmentVariable("Path", $next, "User") }
    ' >/dev/null
}

modify_path() {
    if [ "$extension" = zip ]; then windows_path "$1"; return; fi
    if [ "$1" = add ]; then
        edit_profile "$profile_one" add || return 1
        if [ -n "$profile_two" ]; then edit_profile "$profile_two" add || return 1; fi
    else
        for candidate in "$zsh_profile" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile" "$fish_profile"; do
            edit_profile "$candidate" remove || return 1
        done
    fi
}

select_profiles() {
    zsh_profile=${ZDOTDIR:-$HOME}/.zshrc
    fish_profile=${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish
    profile_two=
    login_shell=${SHELL:-sh}
    case "${login_shell##*/}" in
        zsh) profile_one=$zsh_profile ;;
        fish) profile_one=$fish_profile ;;
        bash)
            profile_one=$HOME/.bashrc
            if [ -f "$HOME/.bash_profile" ]; then profile_two=$HOME/.bash_profile
            elif [ -f "$HOME/.bash_login" ]; then profile_two=$HOME/.bash_login
            else profile_two=$HOME/.profile; fi ;;
        *) profile_one=$HOME/.profile ;;
    esac
    profile_label=$profile_one
    if [ -n "$profile_two" ]; then profile_label="$profile_label, $profile_two"; fi
    if [ "$extension" = zip ]; then profile_label=$(message winpath); fi
}

absolute_path() {
    case "$1" in
        '~') printf '%s\n' "$HOME" ;;
        \~/*) printf '%s/%s\n' "$HOME" "${1#\~/}" ;;
        /*) printf '%s\n' "$1" ;;
        [A-Za-z]:[\\/]*)
            [ "$extension" = zip ] && cygpath -au "$1" ;;
        *) printf '%s/%s\n' "$PWD" "$1" ;;
    esac
}

safe_path() {
    case "$1" in ''|*[[:cntrl:]]*|*:*) return 1 ;; /*) return 0 ;; *) return 1 ;; esac
}

purge_guard() {
    [ -d "$nonius_home" ] || return 0
    [ ! -L "$nonius_home" ] || return 1
    canonical=$(CDPATH='' cd -P "$nonius_home" && pwd -P) || return 1
    user_home=$(CDPATH='' cd -P "$HOME" && pwd -P) || return 1
    case "$user_home/" in "$canonical/"*|//*) return 1 ;; esac
    [ "$canonical" != / ]
}

binary_version() {
    output=$("$1" --version 2>/dev/null) || return 1
    case "$output" in "nonius $version"|"nonius $version "*) printf '%s\n' "$output" ;; *) return 1 ;; esac
}

install_binary() {
    mkdir -p "$bin_dir" || die 1 write
    [ ! -d "$destination" ] || die 1 write
    staged=$(mktemp "$bin_dir/.nonius.XXXXXX") || die 1 write
    if [ "$extension" = zip ]; then
        if command -v unzip >/dev/null 2>&1; then
            unzip -p "$temp/$asset" "$binary" >"$staged" || die 1 archive
        elif command -v python3 >/dev/null 2>&1; then
            python3 -c 'import sys, zipfile; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))' \
                "$temp/$asset" "$binary" >"$staged" || die 1 archive
        else
            die 1 archive
        fi
        # Win32 requires the executable suffix, including for staged validation.
        mv -f "$staged" "$staged.exe" || die 1 write
        staged=$staged.exe
    else
        tar -xOzf "$temp/$asset" "$binary" >"$staged" || die 1 archive
    fi
    chmod 755 "$staged" || die 1 write
    installed_version=$(binary_version "$staged") || die 1 invalid_bin
    if ! mv -f "$staged" "$destination"; then
        if [ "$extension" != zip ] || [ ! -f "$destination" ]; then die 1 write; fi
        backup=$(mktemp "$bin_dir/.nonius-old.XXXXXX") || die 1 write
        if ! mv -f "$destination" "$backup"; then rm -f "$backup"; die 1 write; fi
        if ! mv -f "$staged" "$destination"; then
            mv -f "$backup" "$destination" || log "$error_mark $backup"
            die 1 write
        fi
        rm -f "$backup" 2>/dev/null || :
    fi
    staged=
}

main() {
    language=en
    case "${LC_ALL:-${LANG:-}}" in id|id[_-]*|id.*) language=id ;; esac
    requested=${NONIUS_VERSION:-latest}
    bin_dir=${NONIUS_INSTALL_DIR:-}
    release_dir=${NONIUS_RELEASE_DIR:-}
    release_base=${NONIUS_RELEASE_BASE:-$release_base_default}
    no_path=${NONIUS_NO_MODIFY_PATH:-0}
    quiet=${NONIUS_NONINTERACTIVE:-0}
    skip_setup=${NONIUS_SKIP_SETUP:-0}
    yes=0 dry_run=0 force=0 uninstall=0 purge=0 verbose=0 json=0
    interactive=0 color=0 cursor_hidden=0
    log_file='' temp='' staged='' download_pid='' destination='' version='' target=''
    stage=arguments outcome=error error_mark='[x]' ok='[ok]' warn='[!]'
    full='#' empty='.'
    # Kenali --json sebelum menangani galat argumen.
    for arg do [ "$arg" != --json ] || json=1; done
    trap 'finish "$?"' 0
    trap 'outcome=interrupted; exit 130' INT
    trap 'outcome=interrupted; exit 143' TERM

    while [ "$#" -gt 0 ]; do
        case "$1" in
            --version|--bin-dir)
                if [ "$#" -lt 2 ] || [ -z "$2" ]; then die 2 args; fi
                case "$2" in --*) die 2 args ;; esac
                case "$1" in --version) requested=$2 ;; *) bin_dir=$2 ;; esac
                shift ;;
            --no-modify-path) no_path=1 ;;
            --non-interactive|--plain) quiet=1 ;;
            --skip-setup|--no-setup) skip_setup=1 ;;
            --yes|-y) yes=1 ;;
            --dry-run) dry_run=1 ;;
            --force) force=1 ;;
            --uninstall) uninstall=1 ;;
            --purge) purge=1 ;;
            --verbose) verbose=1 ;;
            --json) quiet=1 ;;
            --help|-h) usage >&2; stage=; outcome=help; return ;;
            *) die 2 args ;;
        esac
        shift
    done
    requested=${requested#v}
    [ "$requested" = latest ] || valid_version "$requested" || die 2 args
    [ "$purge" = 0 ] || [ "$uninstall" = 1 ] || die 2 args
    if [ "$quiet" != 1 ] && [ "${CI+x}" != x ] && [ "${TERM:-dumb}" != dumb ] && [ -t 2 ] &&
       ( : </dev/tty ) 2>/dev/null; then
        exec 3<>/dev/tty
        interactive=1
        case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
            *UTF-8*|*utf8*|*utf-8*) ok='✓'; warn='!'; error_mark='✗'; full='■'; empty='・' ;;
        esac
        if [ -z "${NO_COLOR:-}" ]; then color=1; fi
    fi

    stage=platform
    system=$(uname -s) machine=$(uname -m) extra=
    case "$system" in
        Darwin) extra=$(sysctl -n sysctl.proc_translated 2>/dev/null || :) ;;
        MINGW*|MSYS*|CYGWIN*)
            extra=${PROCESSOR_ARCHITEW6432:-${PROCESSOR_ARCHITECTURE:-}}
            if [ "${PROCESSOR_ARCHITECTURE:-}" = ARM64 ]; then extra=ARM64; fi ;;
    esac
    target=$(detect_target "$system" "$machine" "$extra") || die 3 unsupported
    case "$target" in *windows*) binary=nonius.exe; extension=zip ;; *) binary=nonius; extension=tar.gz ;; esac
    stage=location
    [ -n "${HOME:-}" ] || die 2 unsafe_path
    nonius_home=$(absolute_path "${NONIUS_HOME:-$HOME/.nonius}") || die 2 unsafe_path
    bin_dir=$(absolute_path "${bin_dir:-$nonius_home/bin}") || die 2 unsafe_path
    if ! safe_path "$nonius_home" || ! safe_path "$bin_dir"; then die 2 unsafe_path; fi
    destination=$bin_dir/$binary
    select_profiles
    case "$release_base" in https://?*) release_base=${release_base%/} ;; *) die 2 args ;; esac
    case "$requested" in latest) manifest_url=$release_base/latest/download ;; *) manifest_url=$release_base/download/v$requested ;; esac

    banner
    log "[1/5] $ok $(message platform) $target"
    if [ "$dry_run" = 1 ]; then
        version=$requested
        log "$(message plan) $destination"
        if [ "$uninstall" = 0 ]; then log "$manifest_url/SHA256SUMS"; fi
        if [ "$no_path" != 1 ]; then log "$(message path) ($profile_label)"; fi
        if [ "$purge" = 1 ]; then log "$(message confirm) $nonius_home"; fi
        stage='' outcome=dry-run
        return
    fi

    if [ "$uninstall" = 1 ] && [ "$purge" = 1 ]; then
        purge_guard || die 2 unsafe_path
        if [ "$yes" != 1 ]; then
            [ "$interactive" = 1 ] || die 2 purge_yes
            prompt "$(message confirm) $nonius_home? [y/N]"
            case "$answer" in y|Y|yes|YES|ya|YA) ;; *) log "$(message cancelled)"; stage=; outcome=cancelled; return ;; esac
        fi
    fi

    umask 077
    temp=$(mktemp -d "${TMPDIR:-/tmp}/nonius-install.XXXXXX") || die 1 write
    if [ "$uninstall" = 1 ]; then
        rm -f "$destination" || die 1 write
        if [ "$no_path" != 1 ] && ! modify_path remove; then log "$warn $(message manual_path) $bin_dir"; fi
        if [ "$purge" = 1 ]; then rm -rf "$nonius_home" || die 1 write; fi
        log "$ok $(message removed) $destination"
        stage='' outcome=uninstalled
        return
    fi
    mkdir -p "$nonius_home/logs" || die 1 write
    log_file=$nonius_home/logs/install.log
    printf '[1/5] %s %s\n' "$ok" "$target" >>"$log_file" || die 1 write

    stage=release
    if [ -z "$release_dir" ] && ! command -v curl >/dev/null 2>&1 &&
        ! command -v wget >/dev/null 2>&1; then die 4 tools; fi
    if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then die 5 tools; fi
    log "[2/5] $(message resolve) $requested"
    download "$manifest_url" SHA256SUMS "$temp/SHA256SUMS" || die 4 unavailable
    selected=$(select_archive "$temp/SHA256SUMS" "$target" "$extension" "$requested") || die 5 checksum
    expected=${selected%% *}
    remainder=${selected#* }
    version=${remainder%% *}
    asset=${remainder#* }
    valid_version "$version" || die 5 checksum
    log "[2/5] $ok v$version"

    stage=location
    if [ "$interactive" = 1 ] && [ "$yes" = 0 ]; then
        prompt "[3/5] $(message location) [$bin_dir]:"
        if [ -n "$answer" ]; then
            bin_dir=$(absolute_path "$answer") || die 2 unsafe_path
            safe_path "$bin_dir" || die 2 unsafe_path
            destination=$bin_dir/$binary
        fi
        if [ "$no_path" != 1 ] && ! confirm_default_yes "$(message path) ($profile_label)? [Y/n]"; then no_path=1; fi
    fi
    log "[3/5] $ok $(message location) $bin_dir"
    if [ "$force" = 0 ] && [ -x "$destination" ] && installed_version=$(binary_version "$destination"); then
        log "[4/5] $ok $(message current) v$version"
    else
        stage=download
        log "[4/5] $(message download) $asset"
        asset_url=$release_base/download/v$version
        if [ "$verbose" = 1 ]; then printf '  %s/%s\n' "$asset_url" "$asset" >&2; fi
        download_archive "$asset_url" "$asset" "$temp/$asset" || die 4 unavailable
        stage=verify
        actual=$(checksum "$temp/$asset") || die 5 checksum
        [ "${actual%% *}" = "$expected" ] || die 5 checksum
        log "[4/5] $ok $(message verified)"
        stage=install
        install_binary
    fi

    if [ "$no_path" != 1 ] && modify_path add; then
        log "$(message terminal)"
    else
        log "$warn $(message manual_path) $bin_dir"
    fi
    log "[5/5] $ok $(message installed) $destination ($installed_version)"
    log "$(message next) nonius"
    if "$destination" setup --help >/dev/null 2>&1; then
        log "  nonius setup"
        if [ "$skip_setup" != 1 ] && [ "$interactive" = 1 ] && [ "$yes" = 0 ] &&
            confirm_default_yes "$(message setup)"; then
            "$destination" setup <&3 >&3 2>&3 || log "$warn $(message setup_failed)"
        fi
    fi
    log "  ${NONIUS_DOCS_URL:-${release_base_default%/releases}/blob/main/docs/INSTALL.md}"
    if [ "$interactive" = 1 ]; then
        if [ "$color" = 1 ]; then printf '\033[36m' >&2; fi
        printf '\n  +-+-+  Nonius\n  |-+-|\n  +-+-+\n' >&2
        if [ "$color" = 1 ]; then printf '\033[0m' >&2; fi
    fi
    stage='' outcome=installed
}

main "$@"
