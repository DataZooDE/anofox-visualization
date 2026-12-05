#!/usr/bin/env bash
# Build <web>/pkg-typeset — the builder's on-demand PDF typesetter (#1468,
# #1479 P1): Typst compiled to WebAssembly (crates/anofox-viz-typeset). The
# page loads it only on the first ⤓ PDF, so web/pkg stays Typst-free.
#
#   scripts/build-typeset-pkg.sh [<web dir>]     (default: web)
#
# Pages, the release's web archive (scripts/release/build-web.sh, into its
# staging copy) and CI's browser e2e get it. The builders embedded in the
# extension and the `serve` CLI (include_dir! of web/) don't: there ⤓ PDF
# hides itself (app.js checks for the file), so the binaries stay 22 MB
# smaller. Uses wasm-pack, as the main module does (ci.yml, pages.yml).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$(cd "${1:-$ROOT/web}" && pwd)/pkg-typeset"
# smaller. With a wasm-bindgen CLI (a dev box, scripts/build-wasm-pkg.sh's
# route): cargo + wasm-bindgen + wasm-opt; else wasm-pack (CI, pages.yml).
if command -v wasm-bindgen >/dev/null; then
  TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
  ( cd "$ROOT" && cargo build --locked -p anofox-viz-typeset --lib --target wasm32-unknown-unknown --profile wasm )
  rm -rf "$OUT"
  wasm-bindgen --target web --out-dir "$OUT" --out-name anofox_viz_typeset \
    "$TARGET_DIR/wasm32-unknown-unknown/wasm/anofox_viz_typeset.wasm"
  if command -v wasm-opt >/dev/null; then
    wasm-opt -Oz "$OUT/anofox_viz_typeset_bg.wasm" -o "$OUT/anofox_viz_typeset_bg.wasm"
  fi
else
  ( cd "$ROOT/crates/anofox-viz-typeset" && wasm-pack build --target web --out-dir "$OUT" --out-name anofox_viz_typeset --profile wasm --no-pack )
fi
rm -f "$OUT/.gitignore" "$OUT/package.json"
ls -l "$OUT/anofox_viz_typeset_bg.wasm"
