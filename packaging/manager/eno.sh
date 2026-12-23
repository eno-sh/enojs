#!/bin/sh
# Shared by the npm bin entry and the Rust launcher.
set -eu
fail() { printf 'eno: %s\n' "$*" >&2; exit 1; }
version=0.1.0
platform="$(uname -s)-$(uname -m)"
case "$platform" in
  Linux-x86_64)
    variant=go-linux-x86_64
    digest=18677a87e58f66e73f53b461e8ef1173c01409e8085b73382b688101ff93419d ;;
  Linux-aarch64|Linux-arm64)
    variant=go-linux-aarch64
    digest=eecdba30a62e90e59bb58d61ba8e98ff5003a3e7389e8de842a08828829a2bd2 ;;
  Darwin-x86_64)
    variant=go-macos-x86_64
    digest=390a9a040655e83e021ca2d73185c0def55511f61f30f77a8d8624909991ba9f ;;
  Darwin-arm64)
    variant=epic-macos-aarch64
    digest=3ad053afddba509d39d3231825b847da0a7e3ae08965e8088cc14d02a94467e3 ;;
  *) fail "No JavaScript build for $platform in v$version. See https://github.com/eno-sh/enojs/releases/tag/v$version" ;;
esac
base=${XDG_CACHE_HOME:-${HOME:?HOME must be set}/.cache}/eno-sh
case "$base" in /*) ;; *) fail "Cache directory must be absolute" ;; esac
root="$base/$digest"
if [ ! -x "$root/eno" ]; then
  (
    umask 077
    mkdir -p "$base"
    work=$(mktemp -d "$base/.download.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    archive="eno-$version-$variant.tar.gz"
    printf 'eno: fetching %s from eno-sh/enojs\n' "$archive" >&2
    curl -q -fsSL --proto '=https' --proto-redir '=https' --retry 2 \
      -o "$work/archive" "https://github.com/eno-sh/enojs/releases/download/v$version/$archive"
    if command -v sha256sum >/dev/null 2>&1; then
      sum=$(sha256sum < "$work/archive")
    else
      sum=$(shasum -a 256 < "$work/archive")
    fi
    [ "${sum%% *}" = "$digest" ] || fail "SHA-256 mismatch for $archive"
    mkdir "$work/runtime"
    tar -xzf "$work/archive" -C "$work/runtime"
    [ -f "$work/runtime/eno" ] && [ ! -L "$work/runtime/eno" ] || fail "Archive missing eno"
    chmod 755 "$work/runtime/eno"
    # Publish the completed tree in one rename. Concurrent launches may share a winner.
    if mkdir "$root.lock" 2>/dev/null; then
      trap 'rmdir "$root.lock"; rm -rf "$work"' EXIT
      if [ ! -x "$root/eno" ]; then
        [ ! -e "$root" ] || fail "Remove incomplete cache $root and retry"
        mv "$work/runtime" "$root"
      fi
    else
      [ -x "$root/eno" ] || sleep 1
      [ -x "$root/eno" ] || fail "Cache busy. Retry or inspect $root.lock"
    fi
  )
fi
case "$platform" in
  Linux-*) export LD_LIBRARY_PATH="$root/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
  Darwin-*) export DYLD_LIBRARY_PATH="$root/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" ;;
esac
exec "$root/eno" "$@"
