#!/usr/bin/env bash
# Build the renderer bundle that flAPI serves to MCP hosts (#1579), as a
# standalone, platform-independent release asset: unpack it and point flAPI's
# `dashboards.ui-assets-dir` at the folder.
#   app.js         flAPI's entry: loads page.mjs
#   page.mjs       between flAPI's page and dashboard.js
#   dashboard.js   web/app.js, with every module it imports
#   index.html     the page's body
#   renderer.wasm  web/pkg's wasm
#   theme.css      web/theme-base.css
#   data/          the ::MAP boundaries
#   manifest.json  {"version", "entry"}: flAPI only starts when the version is
#                  that of the anofox_visualization extension it loaded
# No DuckDB-Wasm, no plugins, no assistant: flAPI runs the queries.
#   output: $DIST/anofox-visualization-flapi-<tag>.tar.gz
set -euo pipefail
# shellcheck source=scripts/release/common.sh
. "$(dirname "$0")/common.sh"

echo "== build web/pkg (wasm) =="
ensure_web_pkg

mkdir -p "$DIST"
NAME="anofox-visualization-flapi-$TAG"
STAGE="$DIST/stage-flapi/$NAME"
rm -rf "$DIST/stage-flapi"; mkdir -p "$STAGE"
cp "$ROOT/web/flapi/app.js" "$ROOT/web/flapi/page.mjs" "$ROOT/web/index.html" "$STAGE/"
cp "$ROOT/web/theme-base.css" "$STAGE/theme.css"
cp "$ROOT/web/pkg/anofox_visualization_bg.wasm" "$STAGE/renderer.wasm"
mkdir -p "$STAGE/data"
cp -R "$ROOT/web/data/boundaries" "$STAGE/data/"
printf '{"version": "%s", "entry": "app.js"}\n' "$VERSION" > "$STAGE/manifest.json"
# app.js's static imports, and theirs
node --input-type=module - "$ROOT/web" "$STAGE" <<'JS'
import fs from "node:fs";
import path from "node:path";
const [web, stage] = process.argv.slice(2);
const seen = new Set();
const todo = ["app.js"];
while (todo.length) {
  const file = todo.pop();
  if (seen.has(file)) continue;
  seen.add(file);
  const source = fs.readFileSync(path.join(web, file), "utf8");
  for (const m of source.matchAll(/^\s*(?:import|export)\s(?:[^"';]*?\sfrom\s*)?["'](\.[^"']+)["']/gm)) {
    todo.push(path.posix.join(path.posix.dirname(file), m[1]));
  }
  if (file !== "app.js" && /from\s*["'][./]*app\.js["']/.test(source)) throw new Error(`${file} imports app.js, which has another name here`);
  const to = path.join(stage, file === "app.js" ? "dashboard.js" : file);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.copyFileSync(path.join(web, file), to);
}
console.log(`   dashboard.js and ${seen.size - 1} modules`);
JS
tar -czf "$DIST/$NAME.tar.gz" -C "$DIST/stage-flapi" "$NAME"
# What every viewer's browser loads (the boundaries come when a map needs
# them): a jump here is a module that shouldn't be in the bundle.
SIZE=$(($(tar -cz -C "$DIST/stage-flapi" --exclude=data "$NAME" | wc -c) / 1024))
LIMIT=${FLAPI_BUNDLE_LIMIT_KIB:-2200}
rm -rf "$DIST/stage-flapi"
echo "   $SIZE KiB without data/ (limit $LIMIT KiB)"
[ "$SIZE" -le "$LIMIT" ] || { echo "FAIL: the flAPI bundle has $SIZE KiB, over its limit of $LIMIT KiB" >&2; exit 1; }
echo "== done → $DIST/$NAME.tar.gz =="
