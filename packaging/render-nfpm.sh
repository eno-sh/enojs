#!/usr/bin/env bash
set -euo pipefail

# Renders an nFPM YAML file for a specific edition/arch/stage directory,
# writing the rendered file to stdout or $ENO_NFPM_OUT.

EDITION="${ENO_EDITION:?ENO_EDITION is required}"
NFPM_ARCH="${ENO_NFPM_ARCH:?ENO_NFPM_ARCH is required}"
NFPM_VERSION="${ENO_NFPM_VERSION:?ENO_NFPM_VERSION is required}"
STAGE_DIR="${ENO_STAGE_DIR:?ENO_STAGE_DIR is required}"
OUT_FILE="${ENO_NFPM_OUT:-$(mktemp -t "nfpm-${EDITION}-${NFPM_ARCH}-XXXXXX.yaml")}"

ALL_EDITIONS=(go wasm core-ai core-container epic)

render_conflict_list() {
  for ed in "${ALL_EDITIONS[@]}"; do
    if [ "$ed" != "$EDITION" ]; then
      echo "  - eno-$ed"
    fi
  done
}

{
  cat <<EOF
name: "eno-${EDITION}"
arch: "${NFPM_ARCH}"
platform: "linux"
version: "${NFPM_VERSION}"
section: "devel"
priority: "optional"
maintainer: "Eno Contributors <maintainers@enojs.dev>"
description: "Eno (${EDITION} edition) — JavaScript, TypeScript, WebAssembly, AI & Container runtime"
homepage: "https://eno.js.org"
license: "BSD-2-Clause"

provides:
  - eno
  - enojs

conflicts:
$(render_conflict_list)

replaces:
$(render_conflict_list)

contents:
  - src: "${STAGE_DIR}/eno"
    dst: "/usr/bin/eno"
    file_info:
      mode: 0755
  - src: "${STAGE_DIR}/enojs"
    dst: "/usr/bin/enojs"
    file_info:
      mode: 0755
  - src: "${STAGE_DIR}/LICENSE"
    dst: "/usr/share/doc/eno/LICENSE"
    file_info:
      mode: 0644
EOF

  if compgen -G "${STAGE_DIR}/lib/*.so*" >/dev/null; then
    cat <<EOF
  - src: "${STAGE_DIR}/lib/"
    dst: "/usr/lib/eno/"
    file_info:
      mode: 0755
EOF
  fi

  if [ -d "${STAGE_DIR}/ggml-backends" ] && [ -n "$(ls -A "${STAGE_DIR}/ggml-backends" 2>/dev/null || true)" ]; then
    cat <<EOF
  - src: "${STAGE_DIR}/ggml-backends/"
    dst: "/usr/lib/eno/ggml-backends/"
    file_info:
      mode: 0755
EOF
  fi
} > "$OUT_FILE"

echo "$OUT_FILE"
