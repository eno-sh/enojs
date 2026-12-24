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

case "$edition" in
  core|core-ai|core-container|epic|go|wasm) ;;
  *) fail "Unknown ENO_EDITION '$edition' (expected: core, core-ai, core-container, epic, go or wasm)" ;;
esac

available_editions() {
  case "$1" in
    linux-x86_64|linux-aarch64) printf '%s' "go, wasm, core, core-ai, core-container, epic" ;;
    macos-x86_64) printf '%s' "go, wasm, core-ai, core-container" ;;
    macos-aarch64) printf '%s' "epic, wasm, core-ai" ;;
    windows-x86_64) printf '%s' "wasm" ;;
  esac
}

format=tar
ext=tar.gz
case "$edition:$target" in
  go:linux-x86_64)
    variant=go-linux-x86_64
    digest=18677a87e58f66e73f53b461e8ef1173c01409e8085b73382b688101ff93419d ;;
  go:linux-aarch64)
    variant=go-linux-aarch64
    digest=eecdba30a62e90e59bb58d61ba8e98ff5003a3e7389e8de842a08828829a2bd2 ;;
  go:macos-x86_64)
    variant=go-macos-x86_64
    digest=390a9a040655e83e021ca2d73185c0def55511f61f30f77a8d8624909991ba9f ;;
  epic:linux-x86_64)
    variant=epic-linux-x86_64
    digest=198c7460c661477f7b58a977d700493aaf522aed8281363d92a01aa40b21d926 ;;
  epic:linux-aarch64)
    variant=epic-linux-aarch64
    digest=652a2f1797ea650d5094949587fb7b21a7f592029fa530f9be4aa4f91c610811 ;;
  epic:macos-aarch64)
    variant=epic-macos-aarch64
    digest=3ad053afddba509d39d3231825b847da0a7e3ae08965e8088cc14d02a94467e3 ;;
  core:linux-x86_64)
    variant=core-linux-x86_64
    digest=bac12998aa6358285a565ac8103ef923545881b0d87d3ca536bf2b9b959e0244 ;;
  core:linux-aarch64)
    variant=core-linux-aarch64
    digest=18c559a961ad1bcc6018d9d9c78823446604023216ad2d3c3a2b9fb82d1e8ef3 ;;
  core-ai:linux-x86_64)
    variant=core-ai-linux-x86_64
    digest=30cc666514918f10c4b7f44f624ec88fe0b065ee53ac438d72890ad7bbb66c75 ;;
  core-ai:linux-aarch64)
    variant=core-ai-linux-aarch64
    digest=c19bc62c123319fec2267418ff31dc53f1141e5fe16a233313c54194caf435af ;;
  core-ai:macos-x86_64)
    variant=core-ai-macos-x86_64
    digest=b34f700f09b15c5b30c441392cea94b507fba3f19a2cb1c15b36ba2512e0afdc ;;
  core-ai:macos-aarch64)
    variant=core-ai-macos-aarch64
    digest=bc5e1ed77d94247a13b5f9be66dd7c32a2664efed9a4e1bc2a6481b6e3057387 ;;
  core-container:linux-x86_64)
    variant=core-container-linux-x86_64
    digest=04bf30c44622a568b2f3fdd4003f4d34bde41dc785840e094f1343034cbc50ed ;;
  core-container:linux-aarch64)
    variant=core-container-linux-aarch64
    digest=b14766b410271e3b62988a8f5ef0f8e2d7170800ae6f316fde129d47dad3cbd0 ;;
  core-container:macos-x86_64)
    variant=core-container-macos-x86_64
    digest=a75d466d83d25ab4a43205c760c20ac8e5dfcb365e826a6d10f302693c657c67 ;;
  wasm:linux-x86_64)
    variant=wasm-linux-x86_64
    digest=0f5f6438c7ecdacf9423d5b0ea8291b6069beac79d8808aba927bcbd504fc0ef ;;
  wasm:linux-aarch64)
    variant=wasm-linux-aarch64
    digest=660848cdc2b6c05bf6ec5b29aa6328b967dcdd8160f9758a12c2f4eddae1f7a9 ;;
  wasm:macos-x86_64)
    variant=wasm-macos-x86_64
    digest=cd4b404857b2e1dc847d00018b579a8b68e5fcad41e022b78845a3af25e155b3 ;;
  wasm:macos-aarch64)
    variant=wasm-macos-aarch64
    digest=55c418a48e02b3d2af5749bc54ae8966a243911a9f633d08340cbc777e7c93a2 ;;
  wasm:windows-x86_64)
    variant=wasm-experimental-windows-x86_64
    digest=cef53c298c4c3d03494e34f48faac7d82628091d724004e8a251a2726788ee96
    format=exe
    ext=exe ;;
  *)
    fail "Eno v$version has no '$edition' edition for $target. Available editions: $(available_editions "$target"). See $release_url" ;;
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
