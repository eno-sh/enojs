#!/usr/bin/env bash
set -euo pipefail

EDITION="go"
VERSION="latest"
REPO="${ENO_REPO:-eno-sh/enojs}"
INSTALL_ROOT="${ENO_INSTALL:-$HOME/.eno}"

usage() {
  cat <<EOF
Install Eno (enojs)

Usage:
  install.sh [--edition <go|wasm|core-ai|core-container|epic>] [--version <tag|latest>] [--repo <owner/repo>]
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --edition)
      EDITION="${2:-}"
      shift 2
      ;;
    --edition=*)
      EDITION="${1#*=}"
      shift
      ;;
    --version)
      VERSION="${2:-}"
      shift 2
      ;;
    --version=*)
      VERSION="${1#*=}"
      shift
      ;;
    --repo)
      REPO="${2:-}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

case "$EDITION" in
  go|wasm|core-ai|core-container|epic) ;;
  *)
    echo "Unsupported edition '$EDITION' (expected: go, wasm, core-ai, core-container, epic)" >&2
    exit 1
    ;;
esac

case "$REPO" in
  *[!A-Za-z0-9._/-]*|""|*..*|*/*/*)
    echo "Invalid repository slug '$REPO' (expected owner/repo)" >&2
    exit 1
    ;;
  */*) ;;
  *)
    echo "Invalid repository slug '$REPO' (expected owner/repo)" >&2
    exit 1
    ;;
esac

if [ "$VERSION" != "latest" ]; then
  case "$VERSION" in
    *[!A-Za-z0-9._+-]*|""|*..*)
      echo "Invalid version string '$VERSION'" >&2
      exit 1
      ;;
  esac
fi

UNAME_S="$(uname -s)"
UNAME_M="$(uname -m)"

case "$UNAME_S" in
  Linux) OS="linux" ;;
  Darwin) OS="macos" ;;
  *)
    echo "Unsupported OS: $UNAME_S (use scripts/install.ps1 on Windows)" >&2
    exit 1
    ;;
esac

case "$UNAME_M" in
  x86_64|amd64) ARCH="x86_64" ;;
  arm64|aarch64) ARCH="aarch64" ;;
  riscv64) ARCH="riscv64" ;;
  ppc64le|ppc64el) ARCH="ppc64le" ;;
  s390x) ARCH="s390x" ;;
  *)
    echo "Unsupported CPU architecture: $UNAME_M" >&2
    exit 1
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  TAG="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1)"
  if [ -z "$TAG" ]; then
    echo "Failed to resolve latest release tag from GitHub (${REPO}). Pass --version <tag> explicitly." >&2
    exit 1
  fi
else
  case "$VERSION" in
    v*) TAG="$VERSION" ;;
    *) TAG="v${VERSION}" ;;
  esac
fi

VER="${TAG#v}"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

SUMS_FILE="$TMP_DIR/SHA256SUMS.txt"
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "$SUMS_FILE"

CAND_STD="eno-${VER}-${EDITION}-${OS}-${ARCH}.tar.gz"
CAND_EXP="eno-${VER}-${EDITION}-experimental-${OS}-${ARCH}.tar.gz"

if grep -Fq "  ${CAND_STD}" "$SUMS_FILE"; then
  ARCHIVE_NAME="$CAND_STD"
elif grep -Fq "  ${CAND_EXP}" "$SUMS_FILE"; then
  ARCHIVE_NAME="$CAND_EXP"
  echo "Note: installing experimental target build (${ARCHIVE_NAME})."
else
  echo "No release asset found for edition=${EDITION}, os=${OS}, arch=${ARCH} in ${TAG}." >&2
  exit 1
fi

ARCHIVE_PATH="$TMP_DIR/${ARCHIVE_NAME}"
echo "Downloading ${BASE_URL}/${ARCHIVE_NAME}..."
curl -fL --progress-bar "${BASE_URL}/${ARCHIVE_NAME}" -o "$ARCHIVE_PATH"

EXPECTED_SHA="$(awk -v f="$ARCHIVE_NAME" '$2 == f { print $1; exit }' "$SUMS_FILE")"
if [ -z "$EXPECTED_SHA" ]; then
  echo "Missing SHA256 entry for ${ARCHIVE_NAME} in SHA256SUMS.txt" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA="$(sha256sum "$ARCHIVE_PATH" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA="$(shasum -a 256 "$ARCHIVE_PATH" | awk '{print $1}')"
else
  echo "Neither sha256sum nor shasum found for verification." >&2
  exit 1
fi

if [ "$EXPECTED_SHA" != "$ACTUAL_SHA" ]; then
  echo "SHA256 checksum mismatch for ${ARCHIVE_NAME}!" >&2
  echo "  expected: $EXPECTED_SHA" >&2
  echo "  actual:   $ACTUAL_SHA" >&2
  exit 1
fi

STAGE="$TMP_DIR/extract"
mkdir -p "$STAGE" "$INSTALL_ROOT/bin" "$INSTALL_ROOT/lib/eno"
tar --no-same-owner --no-same-permissions -xzf "$ARCHIVE_PATH" -C "$STAGE"

install -m 0755 "$STAGE/eno" "$INSTALL_ROOT/bin/eno"
ln -sf eno "$INSTALL_ROOT/bin/enojs"
if [ -d "$STAGE/lib" ]; then
  cp -a "$STAGE/lib/"* "$INSTALL_ROOT/lib/eno/" 2>/dev/null || true
fi
if [ -d "$STAGE/ggml-backends" ]; then
  rm -rf "$INSTALL_ROOT/bin/ggml-backends"
  cp -a "$STAGE/ggml-backends" "$INSTALL_ROOT/bin/ggml-backends"
fi

echo ""
echo "Installed Eno (${EDITION}, ${TAG}) to ${INSTALL_ROOT}/bin/eno"
echo "Also available as ${INSTALL_ROOT}/bin/enojs"

# Check if already in PATH
case ":${PATH}:" in
  *":${INSTALL_ROOT}/bin:"*)
    echo "✓ Already in PATH. Run 'eno --version' to verify."
    exit 0
    ;;
esac

# Auto-configure shell PATH
SHELL_CONFIGURED=false
EXPORT_LINE="export PATH=\"${INSTALL_ROOT}/bin:\$PATH\""

# Detect and configure bash
if [ -n "${BASH_VERSION:-}" ] || [ -f "$HOME/.bashrc" ]; then
  BASHRC="$HOME/.bashrc"
  if [ -f "$BASHRC" ] && ! grep -q "\.eno/bin" "$BASHRC" 2>/dev/null; then
    echo "" >> "$BASHRC"
    echo "# Added by Eno installer" >> "$BASHRC"
    echo "$EXPORT_LINE" >> "$BASHRC"
    echo "✓ Added to $BASHRC"
    SHELL_CONFIGURED=true
  fi
fi

# Detect and configure zsh
if [ -n "${ZSH_VERSION:-}" ] || [ -f "$HOME/.zshrc" ]; then
  ZSHRC="$HOME/.zshrc"
  if [ -f "$ZSHRC" ] && ! grep -q "\.eno/bin" "$ZSHRC" 2>/dev/null; then
    echo "" >> "$ZSHRC"
    echo "# Added by Eno installer" >> "$ZSHRC"
    echo "$EXPORT_LINE" >> "$ZSHRC"
    echo "✓ Added to $ZSHRC"
    SHELL_CONFIGURED=true
  fi
fi

# Detect and configure fish
if command -v fish >/dev/null 2>&1; then
  FISH_CONFIG="$HOME/.config/fish/config.fish"
  mkdir -p "$(dirname "$FISH_CONFIG")"
  if [ -f "$FISH_CONFIG" ] && ! grep -q "\.eno/bin" "$FISH_CONFIG" 2>/dev/null; then
    echo "" >> "$FISH_CONFIG"
    echo "# Added by Eno installer" >> "$FISH_CONFIG"
    echo "fish_add_path ${INSTALL_ROOT}/bin" >> "$FISH_CONFIG"
    echo "✓ Added to $FISH_CONFIG"
    SHELL_CONFIGURED=true
  elif [ ! -f "$FISH_CONFIG" ]; then
    echo "# Added by Eno installer" > "$FISH_CONFIG"
    echo "fish_add_path ${INSTALL_ROOT}/bin" >> "$FISH_CONFIG"
    echo "✓ Added to $FISH_CONFIG"
    SHELL_CONFIGURED=true
  fi
fi

if [ "$SHELL_CONFIGURED" = true ]; then
  echo ""
  echo "⚠ Restart your shell or run:"
  echo "  export PATH=\"${INSTALL_ROOT}/bin:\$PATH\""
  echo "Then run 'eno --version' to verify."
else
  echo ""
  echo "⚠ Could not auto-configure shell. Add Eno to your PATH manually:"
  echo ""
  echo "  # bash (~/.bashrc) / zsh (~/.zshrc):"
  echo "  export PATH=\"${INSTALL_ROOT}/bin:\$PATH\""
  echo ""
  echo "  # fish (~/.config/fish/config.fish):"
  echo "  fish_add_path ${INSTALL_ROOT}/bin"
fi
