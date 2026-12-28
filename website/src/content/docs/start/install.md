---
title: Install
description: The community extension, the full toolkit from a release, or a source build.
---

## The community extension (rendering)

```sql
INSTALL anofox_visualization FROM community;
LOAD anofox_visualization;

WITH sales AS (SELECT * FROM (VALUES ('app', 30), ('web', 22), ('api', 12)) t(ch, n))
SELECT anofox_bar(ch, n) FROM sales;   -- one <svg> per group
```

It provides `anofox_render` and the `anofox_bar` / `_line` / `_scatter` / `_area` / `_xy` / `_xyc` macros. Serving and the builder are in the full toolkit.

## The full toolkit (from a release)

Every [release](https://github.com/DataZooDE/anofox-visualization/releases) carries the extension with the servers and the embedded builder, the `dashboard` and `serve` CLIs, for Linux (x86_64, arm64), macOS (Apple silicon, Intel) and Windows, with a signed `SHA256SUMS`.

```sh
TAG=v2026.12.28 PLATFORM=linux_amd64      # linux_arm64, osx_arm64, osx_amd64, windows_amd64
EXT=anofox_visualization.$TAG.duckdb-v1.5.6.$PLATFORM.duckdb_extension
curl -fLO https://github.com/DataZooDE/anofox-visualization/releases/download/$TAG/$EXT
curl -fLO https://github.com/DataZooDE/anofox-visualization/releases/download/$TAG/SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
duckdb -unsigned -c "LOAD './$EXT'; SELECT anofox_contract_version();"
```

The file works on DuckDB 1.5.6 and 2.0.1 (the name says 1.5.6 either way).

The release extensions are unsigned: start DuckDB with `-unsigned` (or `SET allow_unsigned_extensions = true`). The site also serves them as a DuckDB extension repository:

```sql
SET allow_unsigned_extensions = true;
INSTALL anofox_visualization FROM 'https://datazoode.github.io/anofox-visualization/extensions';
```

### The skills of a release

Each release carries its agent skills (the Claude Code plugin `plugins/anofox-visualization/`) as `anofox-visualization-skills-$TAG.zip`, listed in the signed `SHA256SUMS`. The same folder is in every CLI archive (`skills/anofox-visualization/`). Use these when the tools you run are a release, so the skills describe exactly that version. `/plugin install anofox-visualization@anofox-visualization` follows `master`.

```sh
curl -fLO https://github.com/DataZooDE/anofox-visualization/releases/download/$TAG/anofox-visualization-skills-$TAG.zip
sha256sum --check --ignore-missing SHA256SUMS
unzip anofox-visualization-skills-$TAG.zip   # → anofox-visualization/ (.claude-plugin/plugin.json, skills/*/SKILL.md)
claude --plugin-dir ./anofox-visualization
```

## From source

See [BUILD.md](https://github.com/DataZooDE/anofox-visualization/blob/master/BUILD.md): the render-only `make` build (the community binary) and the full toolkit with `duckext/scripts/build-native.sh` (Rust, libclang, wasm-bindgen + wasm-opt, Python 3 and a `duckdb` CLI).
