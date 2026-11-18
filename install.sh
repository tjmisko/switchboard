#!/bin/sh
# Download a switchboard release and install it with scripts/install --from.
# Usage: curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
# Arguments after `sh -s --` go to scripts/install, e.g. --prefix DIR or --dry-run.
# SWITCHBOARD_VERSION picks a release (default latest). SWITCHBOARD_REPO and
# SWITCHBOARD_DOWNLOAD_URL override where it comes from.
set -eu

repo=${SWITCHBOARD_REPO:-tjmisko/switchboard}
version=${SWITCHBOARD_VERSION:-}
version=${version#v}

die() { echo "install.sh: $*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }

os=$(uname -s)
arch=$(uname -m)
case $os in
Linux) ;;
Darwin) die "no macOS release yet; build from source: https://github.com/$repo#macos" ;;
*) die "unsupported OS: $os" ;;
esac
case $arch in
x86_64 | amd64) target=x86_64-unknown-linux-gnu ;;
*) die "no release for $os $arch; build from source: https://github.com/$repo" ;;
esac

case $version in
'') base=https://github.com/$repo/releases/latest/download ;;
*[!0-9A-Za-z.+-]*) die "bad SWITCHBOARD_VERSION: $version" ;;
*) base=https://github.com/$repo/releases/download/v$version ;;
esac
base=${SWITCHBOARD_DOWNLOAD_URL:-$base}

need curl
need tar
need bash
need flock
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
curl -fsSL -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" || die "download failed: $base/$name.tar.gz"
curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS" || die "download failed: $base/SHA256SUMS"

want=$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")
[ -n "$want" ] || die "SHA256SUMS has no entry for $name.tar.gz"
got=$(sha256 "$tmp/$name.tar.gz")
[ "$got" = "$want" ] || die "checksum mismatch for $name.tar.gz: got $got, want $want"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
dir=$tmp/$name
[ -x "$dir/scripts/install" ] || die "archive has no scripts/install"
[ -f "$dir/REVISION" ] || die "archive has no REVISION"
revision=$(cat "$dir/REVISION")

bash "$dir/scripts/install" --from "$dir" --revision "$revision" --no-module "$@"
