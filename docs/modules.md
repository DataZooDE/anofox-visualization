# Writing a module

A **module** is a feature built in its own crate, public or private, that plugs into anofox-visualization without being part of this repository (#1156). It brings roles (`::MY_PANEL`), the panels they draw, SQL macros, `--check` warnings and browser files.

Modules are linked at build time, or loaded at run time as a sandboxed WebAssembly **plugin** (see *Plugins* below, #1213). A **distribution** is a small crate that depends on `anofox-visualization` and its modules. It registers the modules once at start-up and builds its own dashboard CLI, server, DuckDB extension and browser bundle. The public builds include no modules.

> **Unstable.** The module interface is `#[doc(hidden)]` and may change without a semver bump until a first real module exists.

`examples/hello_module.rs` is a complete, trivial module (`::HELLO`). The examples below are cut from it.

## The trait

```rust
use anofox_visualization::module::{Module, ModuleRole};
use anofox_visualization::{Column, RenderOptions};

pub struct Hello;

impl Module for Hello {
    /// A short, unique name: the module's id in ::REQUIRES and /modules/<name>/.
    fn name(&self) -> &'static str { "hello" }

    /// The roles it brings. A statement carrying one is drawn by `render`.
    fn roles(&self) -> &'static [ModuleRole] {
        &[ModuleRole { token: "HELLO", aliases: &["GREETING"], summary: "a greeting" }]
    }

    /// The panel's SVG body (inside an <svg> of width × height).
    fn render(&self, cols: &[Column], width: u32, height: u32, o: &RenderOptions)
        -> Result<String, String> { /* … */ }

    // Optional:
    // fn lint(&self, cols: &[Column]) -> Vec<String>          --check warnings (module/lint)
    // fn macros(&self) -> &'static [MacroSpec]                 SQL macros
    // fn render_contract(&self, plot, rows, options, w, h, o)  draws a contract macro's plot
    // fn assets(&self) -> &'static [(&'static str, &'static [u8])]   browser files
}

pub static HELLO: Hello = Hello;
```

Register a module before anything renders:

```rust
anofox_visualization::module::register(&HELLO)?;
```

Registration is refused when the module's name, one of its role tokens or aliases, or one of its macro names is already taken, by a built-in or by another module. A refused module adds nothing.

## Roles and panels

A module's tokens parse to `Role::Module(id)`. They appear in `dashboard --roles`, the role list the browser uses, and `--check`. `SELECT 'world'::HELLO` is drawn by the module's `render`, which returns the SVG body. Escape any text you put in it (`anofox_visualization::format::escape_xml`).

## `::REQUIRES`

A dashboard declares the modules it needs:

```sql
SELECT 'hello'::REQUIRES;          -- or 'hello, maps'
```

The names are read from the string literal before anything runs. A build without the module says so instead of failing on the module's roles as unknown DuckDB types:

| Host | What happens |
|---|---|
| `dashboard` CLI | stops with *This dashboard needs the module 'hello', which this build does not include.* (exit 2) |
| `dashboard --check` | one `module/missing` error, nothing else |
| servers | the dashboard is not served; a start-up line names the file and the module |
| browser | the message instead of the dashboard |

With the module present, `::REQUIRES` is a directive that draws nothing.

## SQL macros and contract plots

A module can bring macros next to the built-in `anofox_plot_*` ones. `anofox_visualization::macros::all()` is the built-in table plus the modules'. The DuckDB extension creates them at LOAD, and the CLI, the servers and the browser plan their calls in the same way. A contract macro (`anofox_plot_<plot>`) builds its body with `contract_body!`, and the module draws the plot in `render_contract`:

```rust
fn macros(&self) -> &'static [MacroSpec] {
    &[MacroSpec {
        name: "anofox_plot_hello",
        params: &["tbl"],
        named: &[("greeting", "'Hello'"), ("theme", "NULL"), ("locale", "NULL"),
                 ("width", "640"), ("height", "200")],
        body: anofox_visualization::contract_body!("hello", "'greeting', greeting"),
        description: "Greets every row's name.",
        example: "SELECT anofox_plot_hello(t) FROM (VALUES ('Ada'), ('Max')) t(name)",
        tags: &[],
    }]
}

fn render_contract(&self, plot: &str, rows: &[Map<String, Value>], options: &Map<String, Value>,
                   width: u32, height: u32, o: &RenderOptions) -> Option<Result<String, String>> {
    if plot != "hello" { return None; }
    // … Some(Ok(svg_body))
}
```

## Browser files

`assets()` returns `(path, bytes)` pairs. The builder server (`serve`) and the extension's servers serve them at `/modules/<name>/<path>`. The page loads each `.js` as a module script and each `.css` as a stylesheet after `app.js`. They come from the same origin, so the page's CSP is unchanged. The static dashboard pages (`serve --dashboards`) serve no assets. A static `web/` build (`dashboard --site`, GitHub Pages) copies the files to `web/modules/<name>/<path>`.

## Building a distribution

Each public binary is a thin wrapper around a library function, so a distribution writes the same wrapper with its modules registered first:

| Build | Distribution `main` / entry point | Example |
|---|---|---|
| dashboard CLI | `register(&M)?; anofox_visualization::cli::dashboard::main()` | `examples/hello_dashboard.rs` |
| server | `register(&M)?; anofox_visualization::cli::serve::main()` (feature `serve`) | `examples/hello_serve.rs` |
| DuckDB extension | its own `<name>_init_c_api`: `register(&M)`, then `anofox_visualization_ext::init_c_api(info, access)` | `duckext/examples/hello_ext.rs` |
| browser (`web/pkg`) | a `#[wasm_bindgen(start)]` that registers; build for wasm32, bind with `wasm-bindgen --out-name anofox_visualization` | `examples/hello_wasm.rs` |

The extension is packaged like the public one (`duckext/scripts/append_extension_metadata.py`) under the distribution's own name. The DuckDB entry point is `<name>_init_c_api`. The C++/FFI community build takes no modules.

## Plugins

A **plugin** is a module compiled to one WebAssembly file and loaded at run time, with no distribution build (#1213). It registers through the same registry as a linked module, so its roles, `::REQUIRES` and `--check` work the same way.

**Status (steps 1–5 of #1213):** the `dashboard` CLI and the `serve` command (builder and `--dashboards`) load plugins with `--plugin <file.wasm>`. The `plugins` feature is on by default: the release builds, `duckext/scripts/build-native.sh`, the Docker image and a plain `cargo build` all have it; only the browser build (`--no-default-features --features wasm`, which runs plugins its own way, below) and the render-only extension in DuckDB's community repository (no server, nothing to load into) leave it out. `serve --plugin-assets` also serves their browser files. The browser builder (DuckDB-Wasm) runs the plugins its `plugins.json` lists. The DuckDB extension's locked server (`anofox_serve_dashboards`) loads them from `options.plugins` (a list of paths), `options.plugin_assets` serving their browser files; plugins are loaded only from the options, never from a SQL function, so `enable_external_access`, `allowed_directories` and a locked configuration can't be worked around from SQL. Plugins can bring roles, panels, lint warnings, contract macros with their plots, and browser files.

**Bundled plugins (#1218).** Factor graphs (`anofox_plot_factor_graph`) are a plugin, `modules/factor-graph`: it maps the model's tables onto `::DIAGRAM` columns and the host draws them. A dashboard that uses it says `SELECT 'factor-graph'::REQUIRES;`. The static web builds (GitHub Pages, the release's web tarball, so `dashboard --site`) ship it as `modules/factor-graph/plugin.wasm` in `plugins.json` (`scripts/web-plugins.sh`); each release has it as `anofox-visualization-plugin-factor-graph-<tag>.wasm` for `dashboard --plugin`, `serve --plugin` and the extension's `options.plugins`. The DuckDB extension has no `anofox_plot_factor_graph` macro of its own in plain SQL any more. Bayesian networks (`anofox_plot_bayes_net`, #1275) are a plugin the same way, `modules/bayes-net` (`SELECT 'bayes-net'::REQUIRES;`), shipped and released alongside it.

**Interactive evidence on a network (#1276).** The bayes-net plugin only maps tables; the clicks are the host's, so another plugin that answers with `::DIAGRAM` columns gets them too. With `'ev evidence'::SELECT_AS` before the panel, the page's click handler reads the drawing's DOM: a node's box is `rect[data-node][data-bn]` (`data-bn` the node's `::BELIEF` JSON, its `states` in order), and each state row's name and value are `text[data-state]` inside `[data-of="<node id>"]` (ggplot-rs writes them). A click on a row toggles `{node, state}` in `getvariable('ev')` (JSON text) and keeps the evidence before it in `getvariable('ev_prev')`; the panel re-runs, so the producer's SQL answers. Only those boxes and rows write the evidence: a click on any other mark in the panel (an arc, a shape without `data-bn`) leaves it alone (#1311). A card with `"settable": false` (the node row's `settable`, #1331) writes none either; its name still anchors the paths. A plugin passes `was` per state (from a `previous` column) for the change marks, an `::EDGES` item's `cut: true` for an intervention's cut arc, and the `do` mode in the card's `evidence` for the hand. Active paths go on the panel's root as `data-bn-paths` (`[{"id", "steps": [[from, to], …]}]`), a contract plot's `root_attrs`; a root attribute's value may be up to 64 KiB.

**Policies in a decision's box (#1279).** A node's `::BELIEF` JSON may carry a `policy` (`{parents, options, rows: [{parents, eu, chosen}], current}`): the host draws it as a table in the node's box (ggplot-rs `DrawNode::table`) instead of the state rows, and the card shows it too. Each option's column carries `data-state="<option>"` on its head and cells, so a click on a column toggles `{node, state: option}` like a state row (the nearest cell in the clicked row wins). `::EDGES` takes `style: 'dotted'`, still round dots (an information arc), unlike the moving `flow-dots`. A utility node's value line is a `::METRIC` column.

**Causal views on a network (#1278).** The bayes-net plugin rewrites its tables for a counterfactual twin (beliefs with a `world` column: the nodes a `do` reaches twice, as lanes) and marks its `::DIAGRAM` columns for an adjustment set (`adjust :=`) and a structure diff (`reference :=`) through generic host features any plugin can use: a `::BELIEF` card's `causal` (`treatment` / `outcome` / `mediator` → X / Y / M in a badge, `adjust` → a ring), `world` and `note` (shown in the card; a counterfactual world gets its own line under the graph); an `::EDGES` item's `color` (a status word, `accent`, a palette slot or `#rrggbb`), `blocked: true` (a bar across it), `key` (its entry in a legend under the graph) and `caption` (what the legend ends with). The structural Hamming distance goes on the root as `data-bn-shd`.

**Clarifying a learned graph (#1282).** An arc's `status` `undirected` (the data can't orient it) becomes an `::EDGES` item with `undirected: true` (no arrowhead; any plugin can use it) and `lean` its colour; `expert` an arc with a ✓ `who` label and who / when / why in its `tip`. `answers :=` is linted for unknown nodes and answers that would close a cycle. The answers themselves are a `::FORM` (a `buttons` field with `labels`) saved by `::SAVE` into an `answers` table; on a locked server `options.writeback`'s `stamp` fills who and when from the login (`docs/secure-serving.md`).

### In the browser

The builder reads `plugins.json` next to the page: a list of same-origin URLs of plugin files (`["modules/hello/plugin.wasm"]`). `serve --plugin` writes it and serves each plugin's file at `modules/<name>/plugin.wasm`; on a static host, put both next to `index.html`. An entry can also be `{"url": "modules/hello/plugin.wasm", "assets": true}`: the page then loads the plugin's browser files (its manifest's `assets`, from `modules/<name>/`) the way it loads a linked module's — each `.js` as a module script, each `.css` as a stylesheet. `serve --plugin-assets` and the locked server's `options.plugin_assets` list their plugins this way; without them the entry is the URL alone and the page loads no plugin browser files. The server-rendered `serve --dashboards` pages load them too (a `<link>`/`<script type="module">` per file, same origin) and serve `plugins.json` and `modules/<name>/<path>` the same way, after the login. The page compiles each plugin with **no imports** (one that imports anything is refused and reported on the console), checks its interface version and registers its manifest in the core, which checks the manifest, writes its macros and holds its SVG to the same allow-list as the servers. Differences from the servers: the browser has no fuel metering, so a plugin that loops stalls the viewer's tab (it still reaches nothing outside its own memory); memory is checked after every call (64 MiB).

### Writing one

A plugin is a `cdylib` crate built for `wasm32-unknown-unknown` with the `anofox-viz-plugin` crate (`crates/anofox-viz-plugin`). It does not depend on anofox-visualization. The SDK and the example are under MIT OR Apache-2.0 (unlike the rest of this repository), so a plugin built with them can be shipped under any licence. `examples/plugins/hello` is complete:

```rust
use anofox_viz_plugin::{escape, export_plugin, Manifest, Plugin, RenderInput, Role};

struct Hello;

impl Plugin for Hello {
    const MANIFEST: Manifest = Manifest {
        name: "hello",
        roles: &[Role { token: "HELLO", aliases: &["GREETING"], summary: "a greeting per row" }],
    };
    fn render(input: &RenderInput) -> Result<String, String> {
        let who = input.role("HELLO").ok_or("no ::HELLO column")?;
        Ok(format!("<text x=\"16\" y=\"32\" fill=\"{}\">Hello, {}!</text>",
                   escape(&input.theme.accent), escape(who.str(0).unwrap_or("world"))))
    }
}

export_plugin!(Hello);
```

```sh
cargo build --release --target wasm32-unknown-unknown --manifest-path examples/plugins/hello/Cargo.toml
dashboard --plugin examples/plugins/hello/target/wasm32-unknown-unknown/release/hello_plugin.wasm --svg hello.sql
```

`render` gets the statement's columns (name, role token, one JSON value per row; a timestamp is `{"datetime": seconds}`), the panel's size and the theme (dark or light, the palette, ink, muted, card and accent colours as `#RRGGBB`). `lint` (optional) returns `--check` warnings. A plugin that draws charts can depend on ggplot-rs itself.

### Contract macros

A plugin can bring `anofox_plot_<plot>(tbl, …)` macros like the built-in ones. **It ships no SQL**: it names the macro's parts and the host writes the body, the same `anofox_render(json_object('plot', …))` call a built-in contract macro has:

```rust
const MACROS: &'static [ContractMacro] = &[ContractMacro {
    plot: "hello",
    named: &[("greeting", "'Hello'"), ("height", "200")],
    options: &[ContractOption { key: "greeting", param: "greeting", fallback_var: None }],
    description: "Greets every row's name.",
    example: "SELECT anofox_plot_hello(t) FROM (VALUES ('Ada'), ('Max')) t(name)",
}];

fn render_contract(input: &ContractInput) -> Result<String, String> {
    // input.rows: the table's rows as JSON objects; input.options: {"greeting": …}
}
```

**Answering with columns.** Instead of SVG, `render_contract` may return `ContractOutput::Columns`: columns with role tokens the host knows (`XAXIS`, `BARCHART`, `DIAGRAM`, `SHAPE`, …), drawn by the host with its own renderer and the viewer's theme, like a built-in contract plot. This is how a plugin reuses a built-in panel (the example's `anofox_plot_hello_bars`; factor graphs, #1218). A column with an unknown role is refused, and only `data-…` root attributes are kept.

A parameter's default is a literal (`NULL`, a number, `'text'`, `true`/`false`) or `getvariable('name')`; an option is a parameter, optionally falling back to `getvariable('name')` (never a `__` name). `theme`, `locale`, `width` and `height` are added when not named. Anything else is refused at load.

### Browser files

`ASSETS` (`(path, bytes)`, `.js`, `.css`, `.json`, `.svg`, `.png`, `.woff2`, together at most 8 MiB) are served at `/modules/<name>/<path>` like a linked module's. **They run in the page, outside the sandbox**, so a host takes them only when the operator allows it (`plugin::register_with(…, assets: true)`); otherwise the plugin loads without them.

**Who can download a plugin.** A server with a login (`--auth`, `options.auth`) serves `plugins.json` and everything under `/modules/<name>/` only with a credential, also when embed links or shared dashboards are on (#1284): a signed-in viewer, or an embedded or shared page through its own session. Such a page has no cookie a `<script src>` could send, so it fetches each browser file with its session and puts it inline (a `<style>`, or a `<script type="module">` with the page's nonce): a plugin script there resolves a relative `import` against the page, not its own folder.

**Keeping a plugin on the server** (#1306). On the locked server, list it as `{"path": "x.wasm", "browser": false}` in `options.plugins`. The page then gets only its manifest: its roles, plots and macros, so dashboards plan and check as usual, but no code. `plugins.json` lists it as `{"name", "server": true, "manifest"}`, and its `/modules/<name>/…` files answer 404 to everyone. Its panels are drawn on the server: the page asks `/api/panel` with `"draw": {"width", "height", "ctx"}` (its size and render context), and the first row of the answer carries the SVG (`"__anofox_svg"`), drawn by the same code and held to the same allow-list. Limits:
- the picture is drawn at the dashboard's width and scaled to the card, so a `::HEIGHT` doesn't change its proportions;
- it has no zoom or in-browser re-render (a chart-type switch, "charts as tables");
- browser files (`assets`) are never loaded for it;
- the server draws two such panels at a time, at most one per viewer (the user, else the client's address, #1321); a request beyond that answers 503 and the page retries. Without logins behind a reverse proxy every viewer has the proxy's address, so they draw one at a time.

Contract macros (`anofox_plot_*`) run in the server's SQL as before. Only the locked server takes this option; `serve --plugin` always hands its plugins to the page.

### The sandbox

| What | How |
|---|---|
| No access to the machine | the plugin gets **no imports**: no file system, network, clock or randomness. A module that imports anything is refused at load. |
| CPU | each call runs on a fuel budget (about 2·10⁹ instructions); running out ends the call with an error |
| Memory | capped at 64 MiB |
| Failure | a trap, a panic, a buffer outside its memory or malformed JSON gives the panel an error; the instance is replaced for the next call |
| Output | the SVG may only draw: the allow-list `--site` checks published SVGs with (no script, event handlers, `foreignObject` or external references) |
| SQL | a plugin ships none: the host writes its macros' bodies from a fixed template; defaults and names are checked |
| Browser files | not sandboxed (they run in the page): loaded only when the operator allows them |
| Loading | only files the operator names (`--plugin`); a dashboard names modules (`::REQUIRES`), never files. Browser files only with `serve --plugin-assets` |
| Parallel requests | up to 4 instances per plugin (by the machine's cores), each with its own memory cap and fuel; a call waits for a free one |

### The interface (version 1)

The host speaks to these exports. Byte buffers are `(ptr, len)` in the plugin's memory; a returned buffer is one `i64`, `ptr << 32 | len`, which the host frees with `anofox_plugin_dealloc`. The plugin frees the input it is given.

| Export | Signature | |
|---|---|---|
| `memory` | memory | |
| `anofox_plugin_abi` | `() -> i32` | `1` |
| `anofox_plugin_alloc` | `(len) -> ptr` | |
| `anofox_plugin_dealloc` | `(ptr, len)` | |
| `anofox_plugin_manifest` | `() -> i64` | `{"name", "roles": [{"token", "aliases", "summary"}]}` |
| `anofox_plugin_render` | `(ptr, len) -> i64` | `{"abi", "columns", "width", "height", "theme"}` → `{"ok": svg}` or `{"err": message}` |
| `anofox_plugin_lint` | `(ptr, len) -> i64` | `{"abi", "columns"}` → `["warning", …]` (optional) |
| `anofox_plugin_render_contract` | `(ptr, len) -> i64` | `{"abi", "plot", "rows", "options", "width", "height", "theme"}` → `{"ok": svg}`, `{"columns": [{"name", "role", "values"}], "root_attrs", "warnings"}` or `{"err"}` (needed when the manifest has `"macros"`) |
| `anofox_plugin_asset` | `(ptr, len) -> i64` | `{"path"}` → the file's bytes (needed when the manifest has `"assets"`) |

The manifest's `"macros"` are `{"plot", "named": [[name, default], …], "options": [{"key", "param", "fallback_var"}], "description", "example"}`, its `"assets"` the files' paths.

`export_plugin!` writes all of them. A host refuses a plugin of another interface version.
