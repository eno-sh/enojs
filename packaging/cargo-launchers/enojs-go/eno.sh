#!/bin/sh
# Shared by the npm bin entry and the Rust launcher.
set -eu
fail() { printf 'eno: %s\n' "$*" >&2; exit 1; }
version=0.1.1-alpha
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
    digest=ac0fced33d23c7429fd9ff86ffd611f400e5544c4f0fafd38cfc5ffb8344f57e ;;
  wasm:linux-x86_64)
    variant=wasm-linux-x86_64
    digest=04f5e9e2e3c912033768d2c003757011ddcbd047c67013a6addf57a33227c18a ;;
  core-ai:linux-x86_64)
    variant=core-ai-linux-x86_64
    digest=42ab4c96c6ed0090b7d82af29ee668c4d1bf60aa47288a3c8bf7163265de49f0 ;;
  core-container:linux-x86_64)
    variant=core-container-linux-x86_64
    digest=b078d61acda0b7d1480d25514ba1b2d66faa7a84f23529fb0d3b145036fb780e ;;
  epic:linux-x86_64)
    variant=epic-linux-x86_64
    digest=375507f3ee6e66b67d4e95791dd2e0fa86732c83f35f9c5a56098b8fbfb224a8 ;;
  go:linux-aarch64)
    variant=go-linux-aarch64
    digest=f6700a5b0bd34ee37c5c0abe5db556b36221c6c45e74b1ae5468ab5b4dafc86e ;;
  wasm:linux-aarch64)
    variant=wasm-linux-aarch64
    digest=3681c7d5165d22a28c62f49b184503c36501e22c3f7fc5b784459e9d787fd6bc ;;
  core-ai:linux-aarch64)
    variant=core-ai-linux-aarch64
    digest=014fd93f671fae1b538765ff6de1585170c849ff9c60b58c8b76557d62060d77 ;;
  core-container:linux-aarch64)
    variant=core-container-linux-aarch64
    digest=d319f78d102b216ee8fee2968abd9fad4ae0b006540dc4339cc0786f07ed9025 ;;
  epic:linux-aarch64)
    variant=epic-linux-aarch64
    digest=d893249692187e1b9e58d3466da78803f032ea4165727afcc6a15582de4d16e1 ;;
  go:macos-x86_64)
    variant=go-macos-x86_64
    digest=abea0da3dcb8cea9fca6e2b468517aab986286d8a043a3a761470de00fd28d46 ;;
  wasm:macos-x86_64)
    variant=wasm-macos-x86_64
    digest=c905c03f901033f35e4b34fc8d956a779dba126e5447c14bd7c2e7e0d97a13f1 ;;
  core-ai:macos-x86_64)
    variant=core-ai-macos-x86_64
    digest=c1ad8c24f9e5a5b806645f7ee997112aaeaeb087fdce7e5efd2ab4ed80383a51 ;;
  core-container:macos-x86_64)
    variant=core-container-macos-x86_64
    digest=ddf0b58dab8285a58a4a42aed994baa7733c6d9dd3b946e401df869b22048452 ;;
  epic:macos-x86_64)
    variant=epic-macos-x86_64
    digest=05b8bb924ee29ed1c3725b9e5b284ae53b8d5a14e26688e3bbbbc736529d66e3 ;;
  go:macos-aarch64)
    variant=go-macos-aarch64
    digest=d228ab37b0fd35836e5547e9ce9719602aa8e853ef7765c2e27887700e27edac ;;
  wasm:macos-aarch64)
    variant=wasm-macos-aarch64
    digest=a0c2898a126fffbedf36afacdb602f2921de20740174ebabf33bfa5a897b2701 ;;
  core-ai:macos-aarch64)
    variant=core-ai-macos-aarch64
    digest=fdedc0767f1dd12fd2860df27d408f1b274057c6604399b0627efdf4060914a7 ;;
  core-container:macos-aarch64)
    variant=core-container-macos-aarch64
    digest=6c895575362913e246f174e1b6466b8f62858985b60d9e43d755b548e269ed7b ;;
  epic:macos-aarch64)
    variant=epic-macos-aarch64
    digest=2206fd2938def88eae9d6a16188a114e018706496227c1ee09bd25e586a7172e ;;
  wasm:windows-x86_64)
    variant=wasm-windows-x86_64
    digest=0c6676be9e706fd4abd8214901172719aba0c7490116c96e447e25c487bd797d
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
