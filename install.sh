#!/bin/sh
# Install the governor binary from a Korg GitHub Release.
set -eu

fail() { echo "governor installer: $*" >&2; exit 1; }
fetch() { curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --retry 2 "$@"; }

install_governor() {
    case "${1:-}" in
        --help|-h)
            echo 'Usage: [GOVERNOR_VERSION=vX.Y.Z] [GOVERNOR_INSTALL_DIR=DIR] sh install.sh'
            echo 'Defaults to the latest Korg release and $HOME/.local/bin.'
            return ;;
    esac
    [ "$#" -eq 0 ] || fail 'unexpected arguments (use --help)'
    os=$(uname -s)
    arch=$(uname -m)
    case "$os/$arch" in
        Darwin/arm64|Darwin/aarch64) target=aarch64-apple-darwin ;;
        Linux/x86_64) target=x86_64-unknown-linux-musl ;;
        *) fail "unsupported platform $os/$arch (supported: Apple Silicon macOS, x86_64 Linux)" ;;
    esac

    releases=https://github.com/New1Direction/korg/releases
    tag=${GOVERNOR_VERSION:-}
    if [ -z "$tag" ]; then
        latest=$(fetch -o /dev/null -w '%{url_effective}' "$releases/latest")
        case "$latest" in
            "$releases/tag/"*) tag=${latest#"$releases/tag/"} ;;
            *) fail 'could not resolve the latest Korg release tag' ;;
        esac
    fi
    case "$tag" in v*) ;; *) tag=v$tag ;; esac
    case "$tag" in
        *[!A-Za-z0-9.+-]*) fail 'invalid release version' ;;
        v[0-9]*) ;;
        *) fail 'expected a version such as v0.2.1' ;;
    esac
    archive=governor-${tag#v}-$target.tar.gz
    install_dir=${GOVERNOR_INSTALL_DIR:-"$HOME/.local/bin"}
    case "$install_dir" in /*) ;; *) install_dir=$PWD/$install_dir ;; esac
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/governor-install.XXXXXXXX")
    stage=''
    cleanup() {
        if [ -n "$stage" ]; then rm -f "$stage"; fi
        rm -rf "$tmp"
    }
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    fetch -o "$tmp/SHA256SUMS" "$releases/download/$tag/SHA256SUMS" || fail "missing SHA256SUMS for $tag"
    fetch -o "$tmp/$archive" "$releases/download/$tag/$archive" || fail "missing $archive"
    expected=$(awk -v file="$archive" 'NF == 2 && $2 == file {n++; hash=$1}
        END {if (n != 1 || length(hash) != 64 || hash ~ /[^0-9a-f]/) exit 1; print hash}' "$tmp/SHA256SUMS") ||
        fail "invalid or ambiguous checksum for $archive"
    if command -v sha256sum >/dev/null 2>&1; then
        digest=$(sha256sum < "$tmp/$archive")
    elif command -v shasum >/dev/null 2>&1; then
        digest=$(shasum -a 256 < "$tmp/$archive")
    else
        fail 'install sha256sum or shasum to verify the download'
    fi
    [ "${digest%% *}" = "$expected" ] || fail "SHA-256 mismatch for $archive"

    members=$(tar -tzf "$tmp/$archive")
    [ "$members" = governor ] || fail 'archive must contain only governor'
    listing=$(tar -tvzf "$tmp/$archive")
    case "$listing" in -*) ;; *) fail 'governor must be a regular file' ;; esac
    mkdir -p "$install_dir"
    [ ! -d "$install_dir/governor" ] || fail 'destination governor is a directory'
    stage=$(mktemp "$install_dir/.governor.XXXXXXXX")
    tar -xOzf "$tmp/$archive" governor > "$stage"
    [ -s "$stage" ] || fail 'empty binary'
    chmod 755 "$stage"
    mv -f "$stage" "$install_dir/governor"
    stage=''
    echo "Installed $install_dir/governor from $tag ($target)"
}

install_governor "$@"
