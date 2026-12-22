#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LADYBIRD_DIR="$ROOT_DIR/vendor/ladybird"
PATCH_FILE="$ROOT_DIR/patches/ladybird.patch"

if [ ! -e "$LADYBIRD_DIR/.git" ]; then
  echo "vendor/ladybird is not initialized. Run: git submodule update --init --recursive" >&2
  exit 1
fi

if [ ! -s "$PATCH_FILE" ]; then
  echo "patches/ladybird.patch is empty; keeping upstream vendor/ladybird untouched."
  exit 0
fi

if git -C "$LADYBIRD_DIR" -c core.autocrlf=false apply --ignore-whitespace --reverse --check "$PATCH_FILE" >/dev/null 2>&1; then
  echo "patches/ladybird.patch is already applied."
  exit 0
fi

git -C "$LADYBIRD_DIR" -c core.autocrlf=false apply --ignore-whitespace --check "$PATCH_FILE"
git -C "$LADYBIRD_DIR" -c core.autocrlf=false apply --ignore-whitespace "$PATCH_FILE"
echo "Applied patches/ladybird.patch to vendor/ladybird."
