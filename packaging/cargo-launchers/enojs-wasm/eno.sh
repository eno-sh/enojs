#!/bin/sh
# Shared by the npm bin entry and the Rust launcher.
set -eu
fail() { printf 'eno: %s\n' "$*" >&2; exit 1; }
version=0.1.0
release_url="https://github.com/eno-sh/enojs/releases/tag/v$version"

raw_os=$(uname -s)
raw_arch=$(uname -m)
case "$raw_os" in
  Linux) os=linux ;;
  Darwin) os=macos ;;
  MINGW*|MSYS*|CYGWIN*) os=windows ;;
  *)
    fail "Eno v$version has no launcher for $raw_os yet. Other operating systems are coming soon. See $release_url" ;;
esac
case "$raw_arch" in
  x86_64|amd64) arch=x86_64 ;;
  arm64|aarch64) arch=aarch64 ;;
  *)
    fail "Eno v$version has no launcher for $os-$raw_arch yet. Other platforms are coming soon. See $release_url" ;;
esac
target="$os-$arch"

if [ "$os" = windows ] && [ "$arch" != x86_64 ]; then
  fail "Eno v$version has no launcher for $target yet. Other platforms are coming soon. See $release_url"
fi

edition=${ENO_EDITION:-auto}
if [ "$edition" = auto ]; then
  case "$target" in
    macos-aarch64) edition=epic ;;
    windows-*) edition=wasm ;;
    *) edition=go ;;
  esac
fi

if [ "$edition" = core ]; then edition=go; fi
if [ "$os" = windows ] && [ "$edition" = go ]; then edition=wasm; fi
case "$edition" in core|core-ai|core-container|epic|go|wasm) ;; *) fail "Unknown ENO_EDITION '$edition'" ;; esac

available_editions() {
  case "$1" in
    linux-x86_64|linux-aarch64) printf '%s' "go, core (go), wasm, core-ai, core-container, epic" ;;
    macos-x86_64|macos-aarch64) printf '%s' "core (go), go, wasm, core-ai, core-container, epic" ;;
    windows-x86_64) printf '%s' "core/go (Wasm fallback), wasm" ;;
  esac
}

format=tar
ext=tar.gz
case "$edition:$target" in
  go:linux-x86_64)
    variant=go-linux-x86_64
    digest=990a6d7c03abfb357b36049277bd91ededa459b115cda70c80d50d74ea8009eb ;;
  wasm:linux-x86_64)
    variant=wasm-linux-x86_64
    digest=b8b99cc0bc4fda2352b626585f031a43492935f34618284d6a0da071514053ce ;;
  core-ai:linux-x86_64)
    variant=core-ai-linux-x86_64
    digest=06ae30f9acb7d8be5d6100a0c7241929ce441274584ca0fa1dca489c467c81df ;;
  core-container:linux-x86_64)
    variant=core-container-linux-x86_64
    digest=9d063b18817d37fd10717f1da4afceac20a28c2798ef1b25eb9b84415b2a517a ;;
  epic:linux-x86_64)
    variant=epic-linux-x86_64
    digest=3be4b6a821a3f2ca4ff7a16fca275e41ee574fe4f6ccca86dc88d62469c72bcd ;;
  go:linux-aarch64)
    variant=go-linux-aarch64
    digest=a72ed84d72436aa375294221419a76616eea8d16e063a05f8b55992c9079abb2 ;;
  wasm:linux-aarch64)
    variant=wasm-linux-aarch64
    digest=6cdfb084718418436e2bf823657c6e774b59f99a8c64cef72346e7d3d511113d ;;
  core-ai:linux-aarch64)
    variant=core-ai-linux-aarch64
    digest=32650b8d1fa666c331d86dc730c960a2864a657fcc256a566eb1a0dd8f8f2c0b ;;
  core-container:linux-aarch64)
    variant=core-container-linux-aarch64
    digest=2345c206cba424969bacacdaa198d4b952e8c3e8d412ee2c02ae46dd667f2fdb ;;
  epic:linux-aarch64)
    variant=epic-linux-aarch64
    digest=01a0280f82bfe1697c0dd154be0ed132bf599712194cfc8cfe8697b25aa17bf2 ;;
  go:macos-x86_64)
    variant=go-macos-x86_64
    digest=5446016dbad1ca0388a77fdfae548a9ba5ff5712a61bcc7ca19d5aec560e7610 ;;
  wasm:macos-x86_64)
    variant=wasm-macos-x86_64
    digest=cd4b404857b2e1dc847d00018b579a8b68e5fcad41e022b78845a3af25e155b3 ;;
  core-ai:macos-x86_64)
    variant=core-ai-macos-x86_64
    digest=b34f700f09b15c5b30c441392cea94b507fba3f19a2cb1c15b36ba2512e0afdc ;;
  core-container:macos-x86_64)
    variant=core-container-macos-x86_64
    digest=7b1dd04870b1d8eae872bb3359bd45eff8e1a2393d1de2017337a10eb51c0094 ;;
  epic:macos-x86_64)
    variant=epic-macos-x86_64
    digest=e0d1a3dfbf541c3b377a39b28b78369c433ceda0f17c9282444ffb4a0025569a ;;
  go:macos-aarch64)
    variant=go-macos-aarch64
    digest=f929554741dec095b57ad70bf64a2508bf062d3d95e289dedd28d4a75ae1d5f2 ;;
  wasm:macos-aarch64)
    variant=wasm-macos-aarch64
    digest=55c418a48e02b3d2af5749bc54ae8966a243911a9f633d08340cbc777e7c93a2 ;;
  core-ai:macos-aarch64)
    variant=core-ai-macos-aarch64
    digest=bc5e1ed77d94247a13b5f9be66dd7c32a2664efed9a4e1bc2a6481b6e3057387 ;;
  core-container:macos-aarch64)
    variant=core-container-macos-aarch64
    digest=147e25ad28e9d27ad19be512bcec8ff70c5c6d8350a52cf257a6a80b470abac8 ;;
  epic:macos-aarch64)
    variant=epic-macos-aarch64
    digest=43cf5780b8f2b79eeca32523adb16d7b2c6e38548080c9ad06a9d17647ffd8a4 ;;
  wasm:windows-x86_64)
    variant=wasm-experimental-windows-x86_64
    digest=cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96
    format=exe
    ext=exe ;;
  *) fail "Eno v$version has no '$edition' edition for $target. Available editions: $(available_editions "$target"). See $release_url" ;;
esac

exe_name=eno
if [ "$format" = exe ]; then exe_name=eno.exe; fi
base=${XDG_CACHE_HOME:-${HOME:?HOME must be set}/.cache}/eno-sh
case "$base" in /*) ;; *) fail "Cache directory must be absolute" ;; esac
root="$base/$digest"
if [ ! -x "$root/$exe_name" ]; then
  (
    umask 077
    mkdir -p "$base"
    work=$(mktemp -d "$base/.download.XXXXXXXX")
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    archive="eno-$version-$variant.$ext"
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
    if [ "$format" = exe ]; then
      cp "$work/archive" "$work/runtime/eno.exe"
      chmod 755 "$work/runtime/eno.exe"
    else
      tar -xzf "$work/archive" -C "$work/runtime"
      [ -f "$work/runtime/eno" ] && [ ! -L "$work/runtime/eno" ] || fail "Archive missing eno"
      chmod 755 "$work/runtime/eno"
    fi
    # Publish the completed tree in one rename. Concurrent launches may share a winner.
    if mkdir "$root.lock" 2>/dev/null; then
      trap 'rmdir "$root.lock"; rm -rf "$work"' EXIT
      if [ ! -x "$root/$exe_name" ]; then
        [ ! -e "$root" ] || fail "Remove incomplete cache $root and retry"
        mv "$work/runtime" "$root"
      fi
    else
      [ -x "$root/$exe_name" ] || sleep 1
      [ -x "$root/$exe_name" ] || fail "Cache busy. Retry or inspect $root.lock"
    fi
  )
fi
case "$os" in
  linux) export LD_LIBRARY_PATH="$root/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
  macos) export DYLD_LIBRARY_PATH="$root/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" ;;
esac
exec "$root/$exe_name" "$@"
