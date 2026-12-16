// Writes duckext/icons/material-symbols-outlined.tsv (#1523): every
// outlined Material Symbol (weight 400, not filled) as `name<TAB>path`,
// the path on its 0 -960 960 960 grid, sorted by name. The source is the
// npm package @material-symbols/svg-400 (Apache-2.0), at the version below:
//   npm pack @material-symbols/svg-400@0.51.0 && tar xzf material-symbols-svg-400-0.51.0.tgz
//   node scripts/gen-icons.mjs package/outlined
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const dir = process.argv[2];
if (!dir) throw new Error("usage: node scripts/gen-icons.mjs <package>/outlined");
const rows = [];
for (const f of readdirSync(dir).sort()) {
  if (!f.endsWith(".svg") || f.endsWith("-fill.svg")) continue;
  const svg = readFileSync(join(dir, f), "utf8");
  if (!svg.includes('viewBox="0 -960 960 960"')) throw new Error(`${f}: another viewBox`);
  const paths = [...svg.matchAll(/<path d="([^"]+)"/g)].map((m) => m[1]);
  if (paths.length !== 1) throw new Error(`${f}: ${paths.length} paths`);
  rows.push(`${f.slice(0, -4)}\t${paths[0]}`);
}
writeFileSync(new URL("../duckext/icons/material-symbols-outlined.tsv", import.meta.url), rows.join("\n") + "\n");
console.log(`${rows.length} icons`);
