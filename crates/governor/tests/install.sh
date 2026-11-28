#!/bin/sh
# Exercise a release candidate offline with a fresh HOME and a download fixture.
set -eu
installer=$(cd "$(dirname "$0")/../../.." && pwd)/install.sh
archive_dir=$(cd "$1" && pwd)
tag=$2
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" TMPDIR="$work/tmp" FIXTURE="$work/release" TAG="$tag"
mkdir -p "$HOME" "$TMPDIR" "$FIXTURE" "$work/tools"
cp "$archive_dir"/*.tar.gz "$FIXTURE/"
(cd "$FIXTURE" && shasum -a 256 ./*.tar.gz | sed 's|  \./|  |' > SHA256SUMS)
cat > "$work/tools/curl" <<'CURL'
#!/bin/sh
set -eu
while [ "$#" -gt 1 ]; do
    case "$1" in -o) dest=$2; shift 2 ;; *) shift ;; esac
done
base=https://github.com/New1Direction/korg/releases
case "$1" in
    "$base/latest") printf '%s' "$base/tag/$TAG" ;;
    "$base/download/$TAG/"*) cp "$FIXTURE/${1##*/}" "$dest" ;;
    *) exit 1 ;;
esac
CURL
chmod +x "$work/tools/curl"
export PATH="$work/tools:$PATH"
unset GOVERNOR_VERSION GOVERNOR_INSTALL_DIR
sh "$installer"
"$HOME/.local/bin/governor" --version
export GOVERNOR_VERSION="$tag" GOVERNOR_INSTALL_DIR="$work/custom dir"
sh "$installer"
cmp "$HOME/.local/bin/governor" "$GOVERNOR_INSTALL_DIR/governor"
for archive in "$FIXTURE"/*.tar.gz; do printf 'changed' >> "$archive"; done
if sh "$installer"; then echo 'accepted corrupt archive' >&2; exit 1; fi
cmp "$HOME/.local/bin/governor" "$GOVERNOR_INSTALL_DIR/governor"
[ -z "$(ls -A "$TMPDIR")" ]
[ "$(ls -A "$GOVERNOR_INSTALL_DIR")" = governor ]
cat > "$work/tools/uname" <<'UNAME'
#!/bin/sh
echo unsupported
UNAME
chmod +x "$work/tools/uname"
if sh "$installer"; then echo 'accepted unsupported platform' >&2; exit 1; fi
