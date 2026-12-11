#!/bin/sh
# Download a switchboard release, install it, start the daemon and offer to install hooks.
# Usage: curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
# Flags go after `sh -s --`. --yes installs hooks for every detected harness without asking,
# --no-hooks skips them (SWITCHBOARD_HOOKS=yes|no does the same). Every other flag
# goes to scripts/install, e.g. --prefix DIR or --dry-run.
# --uninstall runs scripts/uninstall instead and passes it --purge, --dry-run and --prefix.
# SWITCHBOARD_VERSION picks a release (default latest). SWITCHBOARD_REPO and
# SWITCHBOARD_DOWNLOAD_URL override where it comes from.
set -eu

die() { echo "install.sh: $*" >&2; exit 1; }
note() { echo "install.sh: $*" >&2; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }

detect() {
    os=$(uname -s)
    arch=$(uname -m)
    case $os in
    Linux)
        case $arch in
        x86_64 | amd64) target=x86_64-unknown-linux-gnu ;;
        aarch64 | arm64) target=aarch64-unknown-linux-gnu ;;
        *) die "no release for $os $arch; build from source: https://github.com/$repo" ;;
        esac
        ;;
    Darwin)
        # A shell under Rosetta reports x86_64 on Apple Silicon.
        if [ "$arch" = x86_64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
            arch=arm64
        fi
        case $arch in
        arm64 | aarch64) target=aarch64-apple-darwin ;;
        x86_64) target=x86_64-apple-darwin ;;
        *) die "no release for $os $arch; build from source: https://github.com/$repo" ;;
        esac
        ;;
    *) die "unsupported OS: $os" ;;
    esac
}

download() {
    case $version in
    '') base=https://github.com/$repo/releases/latest/download ;;
    *[!0-9A-Za-z.+-]*) die "bad SWITCHBOARD_VERSION: $version" ;;
    *) base=https://github.com/$repo/releases/download/v$version ;;
    esac
    base=${SWITCHBOARD_DOWNLOAD_URL:-$base}

    need curl
    need tar
    need bash
    if command -v sha256sum >/dev/null 2>&1; then
        sha256() { sha256sum "$1" | cut -d' ' -f1; }
    elif command -v shasum >/dev/null 2>&1; then
        sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
    else
        die "needs sha256sum or shasum"
    fi

    name=switchboard-$target
    cache=${XDG_CACHE_HOME:-$HOME/.cache}/switchboard
    mkdir -p "$cache"
    tmp=$(mktemp -d "$cache/install.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "install.sh: downloading $base/$name.tar.gz"
    curl -fsSL -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" </dev/null || die "download failed: $base/$name.tar.gz"
    curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS" </dev/null || die "download failed: $base/SHA256SUMS"

    want=$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")
    [ -n "$want" ] || die "SHA256SUMS has no entry for $name.tar.gz"
    got=$(sha256 "$tmp/$name.tar.gz")
    [ "$got" = "$want" ] || die "checksum mismatch for $name.tar.gz: got $got, want $want"

    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    dir=$tmp/$name
    [ -f "$dir/REVISION" ] || die "archive has no REVISION"
    revision=$(cat "$dir/REVISION")
}

install_release() {
    [ -x "$dir/scripts/install" ] || die "archive has no scripts/install"
    bash "$dir/scripts/install" --from "$dir" --revision "$revision" --no-next --restart "$@" </dev/null
}

# Runs the installed copy of scripts/uninstall, else the one in the release archive.
# The flags it takes are --dry-run, --purge and --prefix.
uninstall_release() {
    installed=$prefix/share/switchboard/current/scripts/uninstall
    if [ -f "$installed" ]; then
        bash "$installed" "$@" </dev/null
        return
    fi
    note "no installed uninstaller at $installed; using the release's"
    detect
    download
    [ -f "$dir/scripts/uninstall" ] || die "the release has no scripts/uninstall"
    bash "$dir/scripts/uninstall" "$@" </dev/null
}

ask() {
    case $hooks in
    yes) return 0 ;;
    no) return 1 ;;
    esac
    [ "$tty" = 1 ] || return 1
    printf '%s [y/N] ' "$1" >/dev/tty
    answer=
    read -r answer </dev/tty || return 1
    case $answer in
    y | Y | yes | Yes | YES) return 0 ;;
    esac
    return 1
}

hook() {
    case $1 in
    claude | codex)
        command -v jq >/dev/null 2>&1 || { note "installing $1 hooks needs jq"; return 1; }
        [ -f "$2" ] || printf '{}\n' >"$2"
        ;;
    pi) mkdir -p "$2" ;;
    esac
    SWITCHBOARD_PREFIX=$prefix bash "$script" "$1" "$2" </dev/null
}

hooked() {
    case $1 in
    pi) [ -e "$2/switchboard.ts" ] ;;
    *) [ -f "$2" ] && grep -q switchboard-hook "$2" ;;
    esac
}

# macOS raises the exact terminal window only with the Accessibility grant, which
# belongs to the launcher. Opens the settings pane and the launcher's folder, then waits.
accessibility() {
    if ! launchctl print "gui/$(id -u)" >/dev/null 2>&1; then
        echo "Accessibility: no desktop login; grant it from the desktop later, then run: $bin setup --check"
        return 0
    fi
    if "$bin" setup --wait-accessibility 5 >/dev/null 2>&1; then
        echo "Accessibility: already granted"
        return 0
    fi
    launcher="$HOME/Library/Application Support/switchboard/switchboard-launch"
    cat <<EOF

Switchboard needs Accessibility to raise the exact terminal window.
Opening System Settings > Privacy & Security > Accessibility, and Finder at switchboard-launch.
Turn on switchboard-launch in the list. If it is not listed, drag it in from the Finder window.
If it is already on, remove it with - and drag it in again: the entry is for an older build.
Waiting up to 5 minutes...
EOF
    open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" </dev/null || true
    open -R "$launcher" </dev/null || true
    "$bin" setup --wait-accessibility 300 </dev/null ||
        die "Accessibility was not granted. Turn on $launcher in System Settings (if it is already on, remove it with - and add it again), then run: $bin setup --check"
}

finish() {
    bin=$prefix/bin/switchboard
    if [ "$(uname -s)" = Darwin ]; then
        accessibility
    fi
    echo
    "$bin" setup --check </dev/null || die "setup is not complete; fix the FAIL lines above, then run: $bin setup --check"
    url=$("$bin" setup --dashboard-url </dev/null || true)
    if [ -n "$url" ]; then
        echo "Dashboard: $url"
        if [ "$(uname -s)" = Darwin ] && launchctl print "gui/$(id -u)" >/dev/null 2>&1; then
            open "$url" </dev/null || true
        fi
    fi
    if [ "$fresh_hooks" = 1 ]; then
        echo "Restart open agent sessions so they load the new hooks."
    fi
}

offer_hooks() {
    script=$prefix/share/switchboard/current/scripts/install-hooks.sh
    run=$script
    if [ "$prefix" != "$HOME/.local" ]; then
        run="SWITCHBOARD_PREFIX=$prefix $script"
    fi
    tty=0
    if [ "$hooks" = ask ] && (exec 3<>/dev/tty) 2>/dev/null; then
        tty=1
    fi
    later=
    found=0
    for harness in claude codex pi; do
        case $harness in
        claude) label="Claude Code" config=$HOME/.claude path=$HOME/.claude/settings.json ;;
        codex) label=Codex config=$HOME/.codex path=$HOME/.codex/hooks.json ;;
        pi) label=Pi config=$HOME/.pi path=$HOME/.pi/agent/extensions ;;
        esac
        [ -d "$config" ] || continue
        found=1
        if hooked "$harness" "$path"; then
            echo "$label hooks: already installed"
            continue
        fi
        if ask "Install Switchboard hooks for $label? This edits $path."; then
            if hook "$harness" "$path"; then
                fresh_hooks=1
                continue
            fi
            note "hooks for $label failed"
        fi
        later="$later
  $run $harness"
    done
    if [ "$found" = 0 ]; then
        later="
  $run claude
  $run codex
  $run pi"
    fi
    if [ -n "$later" ]; then
        case $hooks:$tty in
        no:*) echo "Skipped hooks; nothing in your configs was changed." ;;
        ask:0) echo "No terminal to ask on; nothing in your configs was changed." ;;
        esac
        if [ "$found" = 0 ]; then
            echo "No Claude Code, Codex or Pi config found."
        fi
        echo "To install hooks later, run:$later"
    fi
    if [ -d "${XDG_CONFIG_HOME:-$HOME/.config}/wezterm" ] || [ -f "$HOME/.wezterm.lua" ]; then
        echo "WezTerm (prints the Lua to add; edits nothing): $run wezterm"
    fi
}

main() {
    repo=${SWITCHBOARD_REPO:-tjmisko/switchboard}
    version=${SWITCHBOARD_VERSION:-}
    version=${version#v}
    hooks=${SWITCHBOARD_HOOKS:-ask}
    case $hooks in
    ask | yes | no) ;;
    *) die "bad SWITCHBOARD_HOOKS: $hooks (ask, yes or no)" ;;
    esac

    uninstall=0
    for arg do
        shift
        case $arg in
        --yes) hooks=yes; continue ;;
        --no-hooks) hooks=no; continue ;;
        --uninstall) uninstall=1; continue ;;
        esac
        set -- "$@" "$arg"
    done
    prefix=$HOME/.local
    dry=0
    prev=
    for arg do
        if [ "$prev" = --prefix ]; then
            prefix=$arg
        fi
        if [ "$arg" = --dry-run ]; then
            dry=1
        fi
        prev=$arg
    done
    case $prefix in
    /*) ;;
    *) prefix=$PWD/$prefix ;;
    esac

    if [ "$uninstall" = 1 ]; then
        uninstall_release "$@"
        return 0
    fi
    detect
    download
    install_release "$@"
    if [ "$dry" = 1 ]; then
        return 0
    fi
    fresh_hooks=0
    offer_hooks
    finish
}

# Everything runs from main so `curl | sh` has read the whole script before it starts.
main "$@"
