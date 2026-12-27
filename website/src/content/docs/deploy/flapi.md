---
title: In Claude or ChatGPT, with flAPI
description: Serve a dashboard as an MCP App — shown in the chat, usable by the reader and by the model.
---

[flAPI](https://flapi.io) turns SQL into REST APIs and MCP tools. It also serves dashboards as MCP Apps: the chat shows the dashboard, the reader uses its tabs and inputs, and the model can open it, change its view and read its panels.

```yaml
# flapi.yaml
dashboards:
  ui-assets-dir: ./ui-assets
connections:
  sales:
    init: |
      INSTALL anofox_visualization FROM community;
      LOAD anofox_visualization;
    properties:
      path: ./sales.duckdb
mcp:
  enabled: true
```

```yaml
# dashboards/sales.yaml
dashboard:
  id: sales
  source: sales.sql
  connection: [sales]
```

1. Unpack `anofox-visualization-flapi-v<version>.tar.gz` of the [release](https://github.com/DataZooDE/anofox-visualization/releases) into `ui-assets/`. Its version must be the extension's.
2. `flapi --config flapi.yaml --validate-config` checks every dashboard and names what flAPI can't serve.
3. `flapi --config flapi.yaml`, then add its `/mcp` address to the MCP host.

The page never gets a query. Inputs need constant options (`FROM (VALUES …)`) and hold one value each; `redact-columns` and `allowed-roles` in the dashboard's YAML limit what a reader sees. Where a host blocks WebAssembly, flAPI falls back to a picture and plain tables.

Details, limits and the check's codes: [Dashboards through flAPI](https://github.com/DataZooDE/anofox-visualization/blob/master/docs/flapi.md).
