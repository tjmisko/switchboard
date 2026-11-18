#!/bin/sh
# Download a switchboard release, install it, start the daemon and offer to install hooks.
# Usage: curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
# Flags go after `sh -s --`. --yes installs hooks for every detected harness without asking,
# --no-hooks skips them (SWITCHBOARD_HOOKS=yes|no does the same). On Linux every other flag
# goes to scripts/install, e.g. --prefix DIR or --dry-run; macOS takes --prefix and --dry-run.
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
    if [ "$os" = Linux ]; then
        need flock
    fi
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

install_linux() {
    [ -x "$dir/scripts/install" ] || die "archive has no scripts/install"
    bash "$dir/scripts/install" --from "$dir" --revision "$revision" --no-module --no-next "$@" </dev/null
}

install_macos() {
    prev=
    for arg do
        case $prev:$arg in
        --prefix:* | *:--prefix | *:--dry-run) ;;
        *) die "unsupported flag on macOS: $arg" ;;
        esac
        prev=$arg
    done
    cargo_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$dir/Cargo.toml" | head -n1)
    ver=$cargo_version+$revision
    root=$prefix/share/switchboard
    rel=$root/releases/$ver
    if [ "$dry" = 1 ]; then
        echo "would: install $ver under $root"
        echo "would: link switchboard switchboard-hook in $prefix/bin"
        echo "would: run $rel/scripts/install-launchd.sh $prefix/bin/switchboard"
        return 0
    fi
    for b in switchboard switchboard-hook; do
        out=$("$dir/$b" --version </dev/null) || die "$b --version failed"
        [ "$out" = "$b $ver" ] || die "$b reports '$out', expected '$b $ver'"
    done
    mkdir -p "$root/releases" "$prefix/bin"
    if [ ! -d "$rel" ]; then
        rm -rf "$rel.new"
        mkdir "$rel.new"
        cp "$dir/switchboard" "$dir/switchboard-hook" "$dir/integrations/wezterm/switchboard.lua" "$dir/integrations/pi/switchboard.ts" "$rel.new/"
        cp -R "$dir/scripts" "$dir/examples" "$rel.new/"
        mv "$rel.new" "$rel"
    fi
    touch "$rel"
    rm -f "$root/current"
    ln -s "releases/$ver" "$root/current"
    for b in switchboard switchboard-hook; do
        ln -sfn "$root/current/$b" "$prefix/bin/$b"
    done
    echo "current: $ver"
    # Keep the three most recently activated other releases, like scripts/install.
    # ls -t gives the order; the version pattern filters the names.
    # shellcheck disable=SC2010
    ls -1t "$root/releases" | grep -E '^[0-9]+\.[0-9]+\.[0-9]+\+[0-9A-Za-z.-]+$' | grep -vxF "$ver" | tail -n +4 |
        while IFS= read -r r; do
            rm -rf "${root:?}/releases/$r"
            echo "pruned: $r"
        done
    bash "$rel/scripts/install-launchd.sh" "$prefix/bin/switchboard" </dev/null
}

enable_service() {
    cmd="systemctl --user daemon-reload && systemctl --user enable --now switchboard.service"
    if [ "$prefix" != "$HOME/.local" ]; then
        note "$prefix/share/systemd/user is not on systemd's search path; link the unit there and run: $cmd"
        return 0
    fi
    if ! command -v systemctl >/dev/null 2>&1; then
        note "no systemctl; start $prefix/bin/switchboard yourself"
        return 0
    fi
    if ! systemctl --user show-environment >/dev/null 2>&1 </dev/null; then
        note "no systemd user session; later run: $cmd"
        return 0
    fi
    active=0
    if systemctl --user is-active --quiet switchboard.service </dev/null; then
        active=1
    fi
    if ! systemctl --user daemon-reload </dev/null || ! systemctl --user enable --now switchboard.service </dev/null; then
        note "could not enable switchboard.service; run: $cmd"
        return 0
    fi
    if [ "$active" = 1 ]; then
        systemctl --user restart switchboard.service </dev/null || note "could not restart switchboard.service"
    fi
    echo "install.sh: switchboard.service is enabled and running"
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
    SWITCHBOARD_HOOK=$prefix/bin/switchboard-hook SWITCHBOARD_BIN=$prefix/bin/switchboard bash "$script" "$1" "$2" </dev/null
}

offer_hooks() {
    script=$prefix/share/switchboard/current/scripts/install-hooks.sh
    run=$script
    if [ "$prefix" != "$HOME/.local" ]; then
        run="SWITCHBOARD_HOOK=$prefix/bin/switchboard-hook SWITCHBOARD_BIN=$prefix/bin/switchboard $script"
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
        if ask "Install switchboard hooks for $label? This edits $path."; then
            if hook "$harness" "$path"; then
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

    for arg do
        shift
        case $arg in
        --yes) hooks=yes; continue ;;
        --no-hooks) hooks=no; continue ;;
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

    detect
    download
    case $os in
    Linux) install_linux "$@" ;;
    Darwin) install_macos "$@" ;;
    esac
    if [ "$dry" = 1 ]; then
        return 0
    fi
    if [ "$os" = Linux ]; then
        enable_service
    fi
    offer_hooks
}

# Everything runs from main so `curl | sh` has read the whole script before it starts.
main "$@"
