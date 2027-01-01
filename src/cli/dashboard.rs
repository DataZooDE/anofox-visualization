//! `dashboard` — the viewer. Takes a `.sql` file of annotated
//! queries, runs them through the DuckDB CLI, renders each annotated `SELECT`
//! with the anofox-visualization core (ggplot-rs), and writes an interactive HTML dashboard.
//!
//! Usage:  cargo run --bin dashboard -- dashboards/sessions.sql [out.html]
//!
//! The SQL parsing (`::ROLE` casts, comments, statement splitting) lives in
//! `crate::sql`, shared with the wasm browser build.
//!
//! #1156: this is the library's `dashboard` command (`src/bin/dashboard.rs`
//! only calls [`main`]), so a distribution crate can run it with its
//! modules registered.

use crate::format::{escape_xml, Locale};
use crate::host::app_brand::AppBrand;
use crate::host::serving as sv;
use crate::inputs;
use crate::lint::{self, Severity};
use crate::theme::{self, DashboardChrome, Variant};
use crate::{
    dashboard, error_pre, page, render_with_title, roles, sql, track, RenderOptions, Role,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use sv::{CDN_APACHE_ARROW, CDN_FLATBUFFERS, CDN_TSLIB};

/// A statement's own `::KPI_SIZE` cell, read from its already-queried JSON
/// rows (#405) — `Some(true)` 'compact', `Some(false)` 'normal', `None` with
/// no (or an unparseable) value or no `::KPI_SIZE` role at all.
fn kpi_size_json(
    roles: &[(usize, Role)],
    rows: &Result<Vec<serde_json::Map<String, serde_json::Value>>, String>,
) -> Option<bool> {
    let idx = roles.iter().find(|(_, r)| *r == Role::KpiSize)?.0;
    let v = rows
        .as_ref()
        .ok()?
        .first()?
        .get(&format!("c{idx}"))?
        .as_str()?;
    match v.trim().to_ascii_lowercase().as_str() {
        "compact" => Some(true),
        "normal" => Some(false),
        _ => None,
    }
}

const USAGE: &str = "usage:\n  \
     dashboard <file.sql> [out.html] [--theme T] [--dark] [--data <dir>]\n  \
                                             render to interactive HTML (T: a built-in theme,\n  \
                                             'colorblind+dark', or a theme .json file); --data sets\n  \
                                             getvariable('anofox_data'), as a locked server\n  \
     dashboard <file.sql|report.md> out.pdf [--paper P] [--theme T] [--data <dir>] [-P name=value]\n  \
                                             a story or report as a paginated PDF, typeset\n  \
                                             in-process (P: a4, us-letter, a5, …; default a4)\n  \
     dashboard <file.sql|report.md> deck.pptx [-P name=value] [--embed-source]\n  \
                                             the same document as PowerPoint slides\n  \
     dashboard edit <report.md> [--port N] [--no-open]\n  \
                                             edit a report together: the Reports page on\n  \
                                             the file — changes to it (an AI CLI, an editor)\n  \
                                             show live, what you type saves back\n  \
     dashboard template check <brand.potx> [--pdf layouts.pdf]\n  \
                                             a PowerPoint template's layouts, and what\n  \
                                             will go wrong; --pdf: a slide per layout\n  \
     dashboard template from <deck.pptx> -o <brand.potx>\n  \
                                             a template from a deck whose look is drawn\n  \
                                             per slide: a layout per look, placeholders\n  \
     dashboard import <deck.pptx> [-o dir] [--template t.potx] [--map m.txt]\n  \
                                             a PowerPoint deck as deck.md + assets/\n  \
     dashboard <file.sql|report.md> [out.pdf|deck.pptx] --layout [--json]\n  \
                                             where every heading, figure and table landed,\n  \
                                             page by page (or slide by slide), how full each\n  \
                                             is, and warnings: a figure pushed on, a table\n  \
                                             split, an overfull slide — no image needed\n  \
     dashboard <file.sql|report.md> out.docx [--paper P] [--data <dir>] [-P name=value]\n  \
                                             the same document for Word (charts as\n  \
                                             pictures, tables as Word tables)\n  \
                                             -P sets a -- @param (params:) to one of its\n  \
                                             values; every render binds the defaults\n  \
     dashboard --svg <file.sql> [out.svg] [--theme T] [--dark] [--width N] [--data <dir>]\n  \
                                             render the whole dashboard headless to one SVG\n  \
                                             (--basemap <json|file>: options.basemap's tiles\n  \
                                             under ::MAPTILES maps, fetched now)\n  \
     dashboard --check <file.sql> [--json]   lint: which panels break / are empty\n  \
     dashboard --check <folder> [--json]     …every .sql of a served folder, plus duplicate\n  \
                                             titles and file names the servers skip\n  \
               [--db f --policy policy.json]  …and what an access policy refuses / hides\n  \
               [--data <dir>]                 getvariable('anofox_data') = dir, as a locked server\n  \
               [--agent]                      …and what publishing as an agent needs (#862)
  [--digest]                     …and what each chart draws (chart/drawn notes, #1095)\n  \
     dashboard --publish <file.sql> --out d [--mapping v.sql --contract c.sql]  the agent bundle of its -- @question lines: agent.json,\n  \
                                             mcp-tools.json, capabilities.md, questions.jsonl, a copy\n  \
                                             of the .sql (and the mapping), and the digest to pin as\n  \
                                             options.agent.digest (from the texts alone; no query runs)\n  \
     dashboard --conform <contract.sql> --views <views.sql> --db <source.duckdb>\n  \
               [--dashboard f.sql] [--scope name=a,b] [--json]\n  \
                                             check a customer's mapping against a canonical\n  \
                                             contract (#194), in a locked instance with only\n  \
                                             the source attached read-only; --dashboard: which\n  \
                                             of its -- @question lines this customer can answer\n  \
     dashboard --site <folder> <out-dir>     publish a served folder as a static DuckDB-Wasm\n  \
               [--data <dir|url>]             site (#417) — a GitHub Pages workflow runs this\n  \
               [--options locked.json]        after a scheduled data refresh. --options accepts\n  \
               [--app <web dir|tarball>]      the locked server's own options file unedited:\n  \
                                             path_vars/nav_picker/app/home/theme are used,\n  \
                                             server-only limits (max_rows, threads, …) are\n  \
                                             ignored (named on stderr), auth/policy still refuse.\n  \
                                             --app is the unpacked or packed\n  \
                                             `anofox-visualization-web-*` release asset (default:\n  \
                                             next to this binary) — never downloaded.\n  \
     dashboard --describe <source> [--db f]  schema + stats (SUMMARIZE)\n  \
     dashboard state export <state.jsonl>    an options.state store (#517), offline — a live\n  \
               [--user U] [--format jsonl|csv] server's own flock still refuses this while it's\n  \
               [--out FILE] [--force]         running. Read-only: never creates, truncates or\n  \
                                             touches the file's permissions. --user (exact,\n  \
                                             case-sensitive — matches the stored claim) scopes\n  \
                                             a data-subject export, and must not be empty;\n  \
                                             --format csv is one row per recorded variable\n  \
                                             (seq, ts, user, dashboard, submit, name, value,\n  \
                                             value_list — the last two as literal JSON text,\n  \
                                             lossless even for a list), jsonl (default) is the\n  \
                                             store's own record shape. --out FILE writes a new\n  \
                                             file (0600, never through a symlink); refuses one\n  \
                                             that already exists unless --force.\n  \
     dashboard state erase --user U <file>   remove every record of U from the store, offline;\n  \
               [--yes] [--audit stderr|f]    --user is exact/case-sensitive and must not be\n  \
                                             empty. Without --yes: read-only dry run, nothing\n  \
                                             is written. --yes rewrites the store via a\n  \
                                             temp-file-then-rename (crash-safe: the original is\n  \
                                             never touched in place) and takes --audit (default\n  \
                                             stderr) for one JSON line per attempt — outcome\n  \
                                             ok/error, the operator's uid, never the values.\n  \
     dashboard --roles                       list every valid ::ROLE token\n  \
     dashboard --themes                      list the built-in themes\n  \
     dashboard --theme-css <T> [--dark]      print a theme's CSS design tokens\n  \
     dashboard --version                     print the version\n\n\
     Any command takes --plugin <file.wasm> (repeatable): a runtime plugin's roles\n  \
     and panels, sandboxed (builds with the `plugins` feature, #1213).\n\n\
     Queries run through the `duckdb` CLI on PATH. The render, --svg and --check\n  \
     each run a whole script in one `duckdb` process (#435), so DuckDB session\n  \
     semantics across statements (SET VARIABLE, TEMP views/tables, and other\n  \
     setup all stay in scope for every later statement) comes for free.";

static BOUNDARY_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// A layer's CSV from the `--boundaries` folder (#1057), read once: the
/// renderer asks whether a layer is there before it draws it.
fn boundary_file(name: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static READ: std::sync::OnceLock<Mutex<HashMap<String, Option<&'static str>>>> =
        std::sync::OnceLock::new();
    let mut read = READ.get_or_init(Default::default).lock().ok()?;
    *read.entry(name.to_string()).or_insert_with(|| {
        let p = BOUNDARY_DIR.get()?.join(format!("{name}.csv"));
        std::fs::read_to_string(p)
            .ok()
            .map(|s| &*Box::leak(s.into_boxed_str()))
    })
}

#[cfg(feature = "plugins")]
fn load_plugin(file: &str) -> Result<(), String> {
    crate::plugin::register_file(std::path::Path::new(file)).map(|_| ())
}

#[cfg(not(feature = "plugins"))]
fn load_plugin(file: &str) -> Result<(), String> {
    Err(format!(
        "{file}: this build has no plugin support (feature `plugins`)"
    ))
}

/// The `dashboard` command: reads its arguments from the process and exits
/// with its status. A distribution crate registers its modules
/// ([`crate::module::register`], #1156) and then calls this as its `main`.
pub fn main() {
    // Owner decision (#333): the anofox extensions this binary's `duckdb`
    // child processes may LOAD default to no telemetry. Must run before any
    // thread or `duckdb` child exists — first line of `main`, see
    // `host::telemetry` for the default and its thread-safety reasoning.
    crate::host::telemetry::ensure_default_once();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // #1057: `--boundaries <dir>` (or ANOFOX_BOUNDARIES): a folder with the
    // optional boundary layers (web/data/boundaries: world-states.csv, …),
    // so --svg / --check draw state and province maps outside Germany
    let dir = match args.iter().position(|a| a == "--boundaries") {
        Some(i) if i + 1 < args.len() => {
            let d = args.remove(i + 1);
            args.remove(i);
            Some(d)
        }
        _ => std::env::var("ANOFOX_BOUNDARIES")
            .ok()
            .filter(|d| !d.is_empty()),
    };
    if let Some(d) = dir {
        let _ = BOUNDARY_DIR.set(std::path::PathBuf::from(d));
        crate::set_boundary_source(boundary_file);
    }
    // #1213: `--plugin <file.wasm>` (repeatable): runtime plugins, loaded
    // and registered before anything parses a role
    while let Some(i) = args.iter().position(|a| a == "--plugin") {
        if i + 1 >= args.len() {
            eprintln!("--plugin needs a .wasm file");
            std::process::exit(2);
        }
        let file = args.remove(i + 1);
        args.remove(i);
        if let Err(e) = load_plugin(&file) {
            eprintln!("--plugin {e}");
            std::process::exit(2);
        }
    }
    match args.first().map(String::as_str) {
        Some("--check") => cmd_check(&args[1..]),
        Some("--publish") => cmd_publish(&args[1..]),
        Some("--conform") => cmd_conform(&args[1..]),
        Some("--site") => cmd_site(&args[1..]),
        Some("--describe") => cmd_describe(&args[1..]),
        Some("state") => cmd_state(&args[1..]),
        // #1530: a PowerPoint template, checked
        Some("template") => cmd_template(&args[1..]),
        // #1530: a PowerPoint deck as a Markdown deck
        Some("import") => cmd_import(&args[1..]),
        // #1538: a deck and its rebuild side by side
        Some("compare") => cmd_compare(&args[1..]),
        // #1504: a report file, edited together (the page and an AI CLI)
        #[cfg(feature = "serve")]
        Some("edit") => crate::cli::serve::edit_main(&args[1..]),
        #[cfg(not(feature = "serve"))]
        Some("edit") => {
            eprintln!("error: dashboard edit needs a build with --features serve");
            std::process::exit(2)
        }
        Some("--roles") => print!("{}", crate::roles::text()),
        Some("--themes") => cmd_themes(),
        Some("--svg") => cmd_svg(&args[1..]),
        Some("--theme-css") => cmd_theme_css(&args[1..]),
        // The DOCS.md role table (generated from the registry).
        Some("--roles-md") => print!("{}", crate::roles::markdown_table()),
        Some("--version") | Some("-V") => {
            println!("dashboard {}", crate::BUILD_VERSION)
        }
        // An explicit --help is a successful request (exit 0, stdout); no
        // arguments at all is a usage error (exit 2, stderr).
        Some("--help") | Some("-h") => println!("{USAGE}"),
        None => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
        Some(_) => cmd_render(&args),
    }
}

/// `dashboard --publish <file.sql> --out <dir>` (#862): the files a
/// dashboard published as an agent exposes (`agent.json`, `mcp-tools.json`,
/// `capabilities.md`, `questions.jsonl`), from its SQL text alone — no query
/// runs. Refused (exit 1) while `--check --agent`'s static checks fail.
/// `dashboard --conform <contract.sql> --views <views.sql> --db <source.duckdb>
/// [--dashboard <file.sql>] [--scope name=a,b …] [--json]` (#194 A3, plan
/// §4): a customer's mapping against a canonical contract, built in a fresh
/// DuckDB with only the source attached read-only, external access off and
/// the configuration locked (H1) — never a session holding anything else.
/// Exit 0 when it conforms, 1 when not, 2 on a usage error.
fn cmd_conform(args: &[String]) {
    use crate::canonical;
    let usage = || -> ! {
        eprintln!(
            "usage: dashboard --conform <contract.sql> --views <views.sql> --db <source.duckdb> \
             [--dashboard <file.sql>] [--policy <policy.json>] [--scope name=a,b] [--memory-limit 4GB] \
             [--timeout-s 120] [--json]"
        );
        std::process::exit(2);
    };
    let (mut contract, mut views, mut db, mut dash) = (None, None, None, None);
    let mut opts = canonical::Options::default();
    let mut json = false;
    let mut memory_limit = "4GB".to_string();
    let mut timeout_s: u64 = 120;
    let mut policy_file: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--policy" => policy_file = it.next().cloned(),
            "--views" => views = it.next().cloned(),
            "--db" => db = it.next().cloned(),
            "--dashboard" => dash = it.next().cloned(),
            "--json" => json = true,
            // #980: what one check of a customer's mapping may take
            "--memory-limit" => {
                memory_limit = it
                    .next()
                    .filter(|v| {
                        let v = v.trim().to_ascii_uppercase();
                        let n = v.trim_end_matches(|c: char| c.is_ascii_alphabetic()).trim();
                        let unit = v[n.len()..].trim();
                        n.parse::<f64>().is_ok_and(|n| n > 0.0)
                            && ["KB", "MB", "GB", "TB", "KIB", "MIB", "GIB", "TIB"].contains(&unit)
                    })
                    .cloned()
                    .unwrap_or_else(|| usage())
            }
            "--timeout-s" => {
                timeout_s = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n > 0)
                    .unwrap_or_else(|| usage())
            }
            "--scope" => {
                let Some((k, v)) = it.next().and_then(|s| s.split_once('=')) else {
                    usage()
                };
                // #984: `--scope tenant=` (an empty list) is a mistake, not
                // "check nothing"
                let (k, vals) = canonical::scope_entry(k, &v.split(',').collect::<Vec<_>>())
                    .unwrap_or_else(|e| {
                        eprintln!("--conform: --scope: {e}");
                        std::process::exit(2);
                    });
                opts.scope_values.entry(k).or_default().extend(vals);
            }
            _ if !a.starts_with("--") && contract.is_none() => contract = Some(a.clone()),
            _ => usage(),
        }
    }
    let (Some(contract), Some(views), Some(db)) = (contract, views, db) else {
        usage()
    };
    let fail = |m: String| -> ! {
        eprintln!("--conform: {m}");
        std::process::exit(2);
    };
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| fail(format!("{p}: {e}")));
    let c = canonical::parse_contract(&read(&contract))
        .unwrap_or_else(|e| fail(format!("{contract}: {e}")));
    // #988: a scope the contract doesn't declare is a typo, not "unchecked"
    if let Some(k) = canonical::unknown_scopes(&c, &opts.scope_values).first() {
        fail(format!("--scope {k}: the contract declares no such scope"));
    }
    let db = std::fs::canonicalize(&db).unwrap_or_else(|e| fail(format!("--db {db}: {e}")));
    // read before the build directory exists (#986: no exit leaves it behind)
    let dash_sql = dash.as_deref().map(read);
    // #982 (M9): the policy is written against the contract's names
    let policy = policy_file.as_deref().map(|p| {
        crate::host::policy::Policy::parse(&read(p))
            .unwrap_or_else(|e| fail(format!("--policy {p}: {e}")))
    });
    let mut out = serde_json::Map::new();
    let ok;
    let mut build_dir = std::path::PathBuf::new();
    let mut text = String::new();
    match canonical::parse_mapping(&read(&views), &c) {
        Err(errs) => {
            ok = false;
            for e in &errs {
                text.push_str(&format!("error [mapping/parse] {views}: {e}\n"));
            }
            text.push_str("the mapping does not conform\n");
            out.insert("ok".into(), false.into());
            out.insert(
                "findings".into(),
                errs.iter()
                    .map(|e| serde_json::json!({"severity": "error", "table": null, "column": null, "code": "mapping/parse", "message": e}))
                    .collect::<Vec<_>>()
                    .into(),
            );
        }
        Ok(m) => {
            // #980: the build instance is a fresh database file (its catalog
            // is `memory`, as the checks expect), one `duckdb` run per check
            // under a deadline. Tables and views stay in the file; only the
            // session's own state (the attach, the settings and the lock,
            // `USE`, TEMP objects) is replayed before each check. (A
            // long-lived session can't be used: its end-of-round marker
            // reads a file, which external access off forbids.)
            let dir = std::env::temp_dir().join(format!(
                "anofox-conform-{}-{}",
                std::process::id(),
                crate::host::serving::random_token()
            ));
            // #989: owner-only (the dashboard's setup copies source rows into
            // it), and a fresh one — never one that already exists
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
                .create(&dir)
                .unwrap_or_else(|e| fail(format!("{}: {e}", dir.display())));
            let file = dir.join("memory.duckdb");
            build_dir = dir.clone();
            // #986: past this point an error removes the directory first
            let fail = |m: String| -> ! {
                let _ = std::fs::remove_dir_all(&dir);
                fail(m)
            };
            // #989: so does Ctrl-C / SIGTERM, once the running check stops
            on_interrupt_stop_checks();
            let mut dash_schema = false;
            let mut state = String::new();
            let mut duck = |sql: &str| -> Result<Vec<Vec<Option<String>>>, String> {
                let sql = sql.trim().trim_end_matches(';');
                // #986: a TEMP table or view lands in the (private, removed)
                // build file instead, so it isn't replayed — re-run — before
                // every later check
                // #989: in a schema of their own, first on the search path —
                // they shadow the mapping's views as TEMP objects do, never
                // replace them
                let persisted = untemp(sql, DASH_SCHEMA);
                if persisted.is_some() && !dash_schema {
                    run_query_rw(
                        &file,
                        &format!("{state}CREATE SCHEMA IF NOT EXISTS memory.{DASH_SCHEMA}\n;"),
                        timeout_s,
                    )?;
                    state.push_str(&format!(
                        "SET search_path = 'memory.{DASH_SCHEMA},memory.main'\n;\n"
                    ));
                    dash_schema = true;
                }
                let sql = persisted.as_deref().unwrap_or(sql);
                // a newline before each `;`: a statement may end in a `--` comment
                let rows = run_query_rw(&file, &format!("{state}{sql}\n;"), timeout_s);
                if INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst) {
                    fail("interrupted".into());
                }
                let rows = rows?;
                let first = sql::strip_comments(sql)
                    .split_whitespace()
                    .next()
                    .map(|w| w.to_ascii_lowercase());
                let session = matches!(first.as_deref(), Some("use" | "attach" | "set"));
                if session {
                    state.push_str(sql);
                    state.push_str("\n;\n");
                }
                Ok(rows
                    .into_iter()
                    .map(|r| {
                        r.into_values()
                            .map(|v| match v {
                                serde_json::Value::Null => None,
                                serde_json::Value::String(s) => Some(s),
                                other => Some(other.to_string()),
                            })
                            .collect()
                    })
                    .collect())
            };
            for s in canonical::instance_setup(&db.to_string_lossy(), &memory_limit, 4) {
                duck(&s).unwrap_or_else(|e| fail(format!("the build instance: {e}")));
            }
            // #986: a check that fails (or hits --timeout-s) is a
            // `conform/error` finding: the mapping doesn't conform (exit 1)
            let mut r = canonical::conform(&mut duck, &c, &m, &opts).unwrap_or_else(|e| {
                let mut r = canonical::Report::default();
                r.push(true, "", None, "conform/error", e);
                r
            });
            if let Some(p) = &policy {
                canonical::check_policy(&mut duck, &c, p, &mut r);
            }
            ok = r.ok();
            text = r.to_text();
            if let serde_json::Value::Object(o) = r.to_json() {
                out = o;
            }
            if let Some(d) = dash_sql.as_deref() {
                let qs = canonical::questions(&mut duck, d);
                for q in &qs {
                    text.push_str(&match &q.off {
                        None => format!("question on  [{}] {}\n", q.id, q.text),
                        Some(why) => format!("question off [{}] {} — {why}\n", q.id, q.text),
                    });
                }
                out.insert(
                    "questions".into(),
                    qs.iter()
                        .map(|q| serde_json::json!({"id": q.id, "text": q.text, "available": q.off.is_none(), "reason": q.off}))
                        .collect::<Vec<_>>()
                        .into(),
                );
            }
        }
    }
    // #989: removed before anything is written (a closed stdout panics)
    let _ = std::fs::remove_dir_all(&build_dir);
    if json {
        println!("{}", serde_json::Value::Object(out));
    } else {
        print!("{text}");
    }
    std::process::exit(if ok { 0 } else { 1 });
}

/// `dashboard --check --agent` on a dashboard with `-- @schema <id>` (#982,
/// plan §2.2): the contract `canonical/<id>.sql` (next to the dashboard,
/// or one folder up) must exist, and every statement reads only its
/// tables, the dashboard's TEMP objects and CTEs, through the agent's
/// classifier (`agent/non-canonical-read`, `agent/no-contract`).
type Rows = Result<Vec<Vec<Option<String>>>, String>;

fn contract_diags(
    script: &str,
    file: &Path,
    duck: &mut dyn FnMut(&str) -> Rows,
) -> Vec<lint::Diagnostic> {
    let diag = |stmt: usize, code: &'static str, message: String| lint::Diagnostic {
        severity: Severity::Error,
        stmt,
        code,
        message,
        sql: String::new(),
    };
    let Some(id) = sv::parse_dashboard_meta("", script).schema else {
        return Vec::new();
    };
    let dir = file.parent().unwrap_or(Path::new("."));
    let found = [dir.join("canonical"), dir.join("../canonical")]
        .into_iter()
        .map(|d| d.join(format!("{id}.sql")))
        .find(|p| p.is_file());
    let Some(path) = found else {
        return vec![diag(
            0,
            "agent/no-contract",
            format!(
                "-- @schema {id}: no canonical/{id}.sql next to the dashboard or one folder up"
            ),
        )];
    };
    let contract = match std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| crate::canonical::parse_contract(&t))
    {
        Ok(c) => c,
        Err(e) => {
            return vec![diag(
                0,
                "agent/no-contract",
                format!("{}: {e}", path.display()),
            )]
        }
    };
    let tables: std::collections::HashSet<String> = contract
        .tables
        .iter()
        .map(|t| t.name.to_ascii_lowercase())
        .collect();
    let stmts: Vec<(bool, String)> = sql::plan(script)
        .into_iter()
        .map(|p| (p.setup, p.sql))
        .collect();
    let default_db = duck("SELECT current_database()::VARCHAR")
        .ok()
        .and_then(|r| r.into_iter().next())
        .and_then(|r| r.into_iter().next().flatten())
        .unwrap_or_else(|| "memory".into());
    match crate::host::policy::check_panels(
        &mut |s: &str| duck(s),
        &stmts,
        &default_db,
        Some(&tables),
    ) {
        Ok(()) => Vec::new(),
        Err((i, e)) => vec![diag(
            i + 1,
            "agent/non-canonical-read",
            e.trim_start_matches("agent/non-canonical-read: ")
                .to_string(),
        )],
    }
}

/// The schema of the build file a dashboard's TEMP objects go to (#989).
const DASH_SCHEMA: &str = "anofox_dashboard";

/// `CREATE [OR REPLACE] TEMP|TEMPORARY <kind> [IF NOT EXISTS] <name> …`
/// as a plain CREATE of `schema.<name>`, or `None` when `sql` is no such
/// statement (or names a qualified object: kept as written).
fn untemp(sql: &str, schema: &str) -> Option<String> {
    use crate::sql::lex;
    let toks = lex::tokenize(sql);
    let code: Vec<&lex::Token> = toks.iter().filter(|t| !t.is_trivia()).collect();
    if !code.first()?.is_word(sql, "create") {
        return None;
    }
    let mut i = if code.get(1)?.is_word(sql, "or") && code.get(2)?.is_word(sql, "replace") {
        3
    } else {
        1
    };
    let t = code.get(i)?;
    if !(t.is_word(sql, "temp") || t.is_word(sql, "temporary")) {
        return None;
    }
    i += 2; // TEMP, then TABLE / VIEW / …
    if code.get(i).is_some_and(|w| w.is_word(sql, "if")) {
        i += 3; // IF NOT EXISTS
    }
    let name = code.get(i)?;
    if code.get(i + 1).is_some_and(|d| d.is_punct(sql, '.')) {
        return None;
    }
    Some(format!(
        "{}{}{}.{}",
        &sql[..t.start],
        &sql[t.end..name.start],
        schema,
        &sql[name.start..]
    ))
}

/// Set by SIGINT / SIGTERM once [`on_interrupt_stop_checks`] ran: the
/// running check is stopped and `--conform` cleans up and exits (#989).
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn on_interrupt_stop_checks() {
    #[cfg(unix)]
    {
        extern "C" fn on_signal(_: libc::c_int) {
            INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        // SAFETY: the handler only stores to an atomic (async-signal-safe)
        unsafe {
            libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        }
    }
}

fn cmd_publish(args: &[String]) {
    let mut path: Option<String> = None;
    let mut out: Option<String> = None;
    let (mut views, mut contract): (Option<String>, Option<String>) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().cloned(),
            "--mapping" => views = it.next().cloned(),
            "--contract" => contract = it.next().cloned(),
            _ if !a.starts_with("--") => path = Some(a.clone()),
            _ => {}
        }
    }
    let (Some(path), Some(out)) = (path, out) else {
        eprintln!("usage: dashboard --publish <file.sql> --out <dir> [--mapping <views.sql> --contract <contract.sql>]");
        std::process::exit(2);
    };
    if views.is_some() != contract.is_some() {
        eprintln!("--publish: --mapping and --contract go together (the mapping the agent is deployed with)");
        std::process::exit(2);
    }
    // #1468: a report (.md / .qmd) reads as its compiled story dashboard
    let read = |p: &str| {
        std::fs::read_to_string(p)
            .map(|t| crate::report::source_sql(p, &t))
            .unwrap_or_else(|e| {
                eprintln!("read {p}: {e}");
                std::process::exit(2);
            })
    };
    let script = read(&path);
    let mapping = views
        .as_deref()
        .zip(contract.as_deref())
        .map(|(v, c)| (read(v), read(c)));
    let p = Path::new(&path);
    let id = sv::dashboard_id(p, &sv::parse_dashboard_meta("", &script)).unwrap_or_else(|| {
        p.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    // #194 A4 (C4.1): the whole bundle — the generated files, the dashboard
    // itself and the mapping it is deployed with — and its digest, which the
    // deployment config pins (agent.digest); the bundle holds no copy of it.
    let files = match crate::agent::bundle_files(
        &id,
        &script,
        mapping.as_ref().map(|(v, c)| (v.as_str(), c.as_str())),
    ) {
        Err(errors) => {
            for d in &errors {
                eprintln!("error: [stmt {}] {} — {}", d.stmt, d.code, d.message);
            }
            eprintln!("\n{} error(s): not published", errors.len());
            std::process::exit(1);
        }
        Ok(files) => files,
    };
    for (name, bytes) in &files {
        let dest = Path::new(&out).join(name);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).unwrap_or_else(|e| {
                eprintln!("create {}: {e}", parent.display());
                std::process::exit(2);
            });
        }
        std::fs::write(&dest, bytes).unwrap_or_else(|e| {
            eprintln!("write {}: {e}", dest.display());
            std::process::exit(2);
        });
        println!("wrote {}", dest.display());
    }
    println!(
        "digest: {}\n(pin it in the deployment config as options.agent.digest, with options.agent.bundle = \"{out}\")",
        crate::agent::bundle_digest(&files)
    );
}

/// Render an annotated `.sql` file to an interactive HTML dashboard.
///
/// `dashboard <file.sql> [out.html] [--theme NAME|file.json] [--dark] [--data <dir>]`:
/// the script's own `::THEME` wins over `--theme`; `--dark` picks the dark
/// variant of a theme that follows the viewer; `--data` sets `anofox_data`
/// (a locked server's `options.data`). An `out.pdf` typesets it as a
/// paginated document instead (#1468 R3, feature `pdf`; `--paper`), an
/// `out.docx` writes it for Word (R7).
fn cmd_render(args: &[String]) {
    let mut pos: Vec<String> = Vec::new();
    let mut theme_arg: Option<String> = None;
    let mut variant = Variant::Light;
    let mut data: Option<String> = None;
    let mut paper = String::new();
    let mut chosen: Vec<(String, String)> = Vec::new();
    // #1507: `--layout [--json]` — where the blocks landed, as text
    let (mut layout, mut json_out) = (false, false);
    // #1597: the report's Markdown and SQL stored in the .pptx
    let mut embed = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--paper" => paper = it.next().cloned().unwrap_or_default(),
            "--layout" => layout = true,
            "--embed-source" => embed = true,
            "--json" => json_out = true,
            "-P" | "--param" => {
                let v = it.next().cloned().unwrap_or_default();
                let Some((n, val)) = v.split_once('=') else {
                    eprintln!("error: -P takes name=value, got {v:?}");
                    std::process::exit(2);
                };
                chosen.push((n.trim().to_string(), val.to_string()));
            }
            "--theme" => theme_arg = it.next().map(|v| theme_spec_arg(v)),
            "--dark" => variant = Variant::Dark,
            "--data" => data = it.next().cloned(),
            _ => pos.push(a.clone()),
        }
    }
    let Some(path) = pos.first().cloned() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let out_given = pos.get(1).is_some();
    let out = pos
        .get(1)
        .cloned()
        .unwrap_or_else(|| "dashboard.html".to_string());
    let script = std::fs::read_to_string(&path)
        .map(|t| report_source(&path, &t))
        .unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    // #1156: a module this build lacks — say so, run nothing
    if let Some(m) = crate::module::missing_message(&script) {
        eprintln!("{path}: {m}");
        std::process::exit(2);
    }
    let asset_root = dashboard_assets_root(Path::new(&path));
    let setup = header_setup(&script, &chosen).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(2);
    });

    // #1468 R3: `out.pdf` typesets it as a paginated document; R7:
    // `out.docx` writes the same document for Word
    let lower = out.to_ascii_lowercase();
    let is_doc = lower.ends_with(".pdf") || lower.ends_with(".docx") || lower.ends_with(".pptx");
    if embed && !(lower.ends_with(".pptx") && crate::report::is_report_path(&path)) {
        eprintln!("--embed-source stores a report (.md) in a PowerPoint deck: dashboard report.md deck.pptx --embed-source");
        std::process::exit(2);
    }
    if layout && out_given && !(lower.ends_with(".pdf") || lower.ends_with(".pptx")) {
        eprintln!("--layout reports a PDF's pages or a PowerPoint deck's slides: give out.pdf, deck.pptx or no output file");
        std::process::exit(2);
    }
    if is_doc || layout {
        let o = dashboard::DashboardOptions {
            theme: theme_arg,
            variant,
            asset_root,
            ..Default::default()
        };
        let session = crate::host::duckdb_cli::SessionRunner::spawn(None).unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(1);
        });
        let mut p = CliProvider { session };
        if let Some(dir) = data.as_deref() {
            if let Err(e) = p.session.run(&data_set_stmt(dir)) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        for stmt in &setup {
            let _ = p.session.run(stmt);
        }
        let done = dashboard::render_dashboard_doc(&script, &mut p, &o).and_then(|mut doc| {
            if !paper.is_empty() {
                doc.paper = paper;
            }
            // #1525: the PDF slides in the template's look
            #[cfg(feature = "pdf")]
            if doc.slides {
                doc.template = template_of(&doc, Path::new(&path))?;
                if doc.template.is_some() {
                    let dir = Path::new(&path)
                        .parent()
                        .filter(|d| !d.as_os_str().is_empty())
                        .unwrap_or(Path::new("."));
                    doc.fonts = crate::report_pdf::report_fonts(dir);
                }
            }
            let wrote = if is_doc {
                Some(
                    write_doc(&doc, &out, Path::new(&path), embed)
                        .map(|size| (doc.blocks.len(), size))?,
                )
            } else {
                None
            };
            let lay = if layout {
                Some(layout_doc(
                    &doc,
                    lower.ends_with(".pptx"),
                    Path::new(&path),
                )?)
            } else {
                None
            };
            // #1604: the native charts, and which stay pictures
            #[allow(unused_mut)]
            let mut said: Vec<String> = Vec::new();
            #[cfg(feature = "pdf")]
            if is_doc && lower.ends_with(".pptx") {
                use crate::native_chart::Native;
                let mut charts = 0;
                for (at, c) in &doc.native {
                    match c {
                        Native::Chart(_) => charts += 1,
                        Native::Picture(why) if !layout => {
                            let name = match doc.blocks.get(*at) {
                                Some(crate::report_pdf::Block::Figure { name: Some(n), .. }) => {
                                    format!("chart {n}")
                                }
                                _ => "a chart".into(),
                            };
                            eprintln!("note: {path}: {name} stays a picture: {why}");
                        }
                        Native::Picture(_) => {}
                    }
                }
                if charts > 0 {
                    said.push(format!(
                        "\n  - {charts} editable chart{}: whoever has the file can read the numbers behind {}",
                        if charts == 1 { "" } else { "s" },
                        if charts == 1 { "it" } else { "them" }
                    ));
                }
            }
            Ok((wrote, lay, doc.dropped, said.concat()))
        });
        match done {
            Ok((wrote, lay, dropped, said)) => {
                if let Some((n, size)) = wrote {
                    let mut line = format!("wrote {out} ({n} blocks, {} KB)", size.div_ceil(1024));
                    if embed {
                        line.push_str("\n  - the report's Markdown, SQL and pictures are in the file: whoever has it can read them");
                    }
                    line.push_str(&said);
                    // stdout stays JSON for --layout --json
                    if json_out && layout {
                        eprintln!("{line}");
                    } else {
                        println!("{line}");
                    }
                }
                if let Some(l) = lay {
                    if json_out {
                        println!("{}", l.json());
                    } else {
                        print!("{}", l.text());
                    }
                }
                exit_dropped(&path, &dropped);
            }
            Err(e) => {
                eprintln!("{}: {e}", if is_doc { &out } else { &path });
                std::process::exit(1);
            }
        }
        return;
    }
    let (html, n, failed) = render_dashboard_html(
        &script,
        &path,
        data.as_deref(),
        &setup,
        theme_arg.as_deref(),
        variant,
        asset_root.as_deref(),
    );
    std::fs::write(&out, html).unwrap_or_else(|e| fail(&format!("write {out}: {e}")));
    if failed.is_empty() {
        println!("wrote {out} ({n} panels) — open it in a browser");
        return;
    }
    println!("wrote {out} ({n} panels)");
    exit_failed(&path, &failed);
}

/// A user's file that can't be read or written: one line, exit 1 (#1585).
fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1);
}

/// The statements a written export is missing, `(statement, reason)`: named on
/// stderr, and exit 1, so a scheduled job doesn't publish it as good (#1583).
fn exit_failed(path: &str, failed: &[(usize, String)]) -> ! {
    for (stmt, reason) in failed {
        eprintln!("error: {path}: statement {stmt}: {}", reason.trim_end());
    }
    let n = failed.len();
    eprintln!(
        "{n} statement{} failed; the file was still written",
        if n == 1 { "" } else { "s" }
    );
    std::process::exit(1);
}

/// The panels a picture or document left out: named, and exit 1 unless each
/// only lacks its optional (`-- @requires`) input.
fn exit_dropped(path: &str, dropped: &[dashboard::DroppedPanel]) {
    let (optional, failed): (Vec<_>, Vec<_>) = dropped.iter().partition(|d| d.optional);
    for d in optional {
        eprintln!(
            "note: {path}: statement {} not drawn: {}",
            d.stmt + 1,
            d.reason
        );
    }
    if !failed.is_empty() {
        let failed: Vec<_> = failed
            .iter()
            .map(|d| (d.stmt + 1, d.reason.clone()))
            .collect();
        exit_failed(path, &failed);
    }
}

/// `e` with what to change, when its roles caused it.
fn with_hint(e: &str, sql: &str) -> String {
    match sql::error_hint(e, sql) {
        Some(h) => format!("{}\n{h}", e.trim_end()),
        None => e.to_string(),
    }
}

/// `dashboard template check brand.potx [--pdf layouts.pdf]` (#1530): the
/// template's layouts and what will go wrong; `--pdf` writes a slide per
/// layout in its look.
fn cmd_template(args: &[String]) {
    let usage = "usage: dashboard template check <brand.potx|deck.pptx> [--pdf layouts.pdf]\n       dashboard template from <deck.pptx> -o <brand.potx>";
    if args.first().map(String::as_str) == Some("from") {
        return template_from(&args[1..], usage);
    }
    let (Some("check"), Some(file)) = (args.first().map(String::as_str), args.get(1)) else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let pdf = args
        .iter()
        .position(|a| a == "--pdf")
        .and_then(|i| args.get(i + 1));
    let bytes = std::fs::read(file).unwrap_or_else(|e| {
        eprintln!("error: {file}: {e}");
        std::process::exit(1)
    });
    #[cfg(feature = "pdf")]
    {
        match crate::report_pptx::template_check(&bytes) {
            Ok(t) => print!("{t}"),
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1)
            }
        }
        if let Some(out) = pdf {
            let doc = crate::report_pptx::layout_sheet(&bytes).unwrap_or_else(|e| {
                eprintln!("error: {e}");
                std::process::exit(1)
            });
            match crate::report_pdf::pdf(&doc) {
                Ok(b) => {
                    std::fs::write(out, &b).unwrap_or_else(|e| fail(&format!("write {out}: {e}")));
                    println!("wrote {out} (a slide per layout)");
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1)
                }
            }
        }
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = (bytes, pdf);
        eprintln!("error: dashboard template needs a build with --features pdf");
        std::process::exit(2)
    }
}

/// `dashboard template from deck.pptx -o brand.potx` (#1530): a layout per
/// look of the deck's slides (`report_template_from`), what went where.
fn template_from(args: &[String], usage: &str) {
    let file = args.first().filter(|a| !a.starts_with('-'));
    let out = args
        .iter()
        .position(|a| a == "-o")
        .and_then(|i| args.get(i + 1));
    let (Some(file), Some(out)) = (file, out) else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let bytes = std::fs::read(file).unwrap_or_else(|e| {
        eprintln!("error: {file}: {e}");
        std::process::exit(1)
    });
    #[cfg(feature = "pdf")]
    {
        let t = crate::report_template_from::template_from(&bytes).unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(1)
        });
        std::fs::write(out, &t.potx).unwrap_or_else(|e| {
            eprintln!("error: write {out}: {e}");
            std::process::exit(1)
        });
        println!("wrote {out} ({} layouts)", t.layouts.len());
        for (name, slides) in &t.layouts {
            let s: Vec<String> = slides.iter().map(usize::to_string).collect();
            println!("  {name:<22} slides {}", s.join(", "));
        }
        for n in &t.notes {
            println!("  - {n}");
        }
        println!("check it: dashboard template check {out} --pdf layouts.pdf");
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = (bytes, out);
        eprintln!("error: dashboard template needs a build with --features pdf");
        std::process::exit(2)
    }
}

/// `dashboard import deck.pptx [-o dir] [--force]` (#1530): the deck as
/// `dir/deck.md`, its pictures in `dir/assets/`, the deck itself as
/// `dir/template.pptx`; what was left out is printed.
fn cmd_import(args: &[String]) {
    let usage = "usage: dashboard import <deck.pptx> [-o dir] [--template brand.potx | --lift] [--map layouts.txt] [--force]";
    let Some(file) = args
        .iter()
        .find(|a| !a.starts_with('-') && a.to_ascii_lowercase().ends_with(".pptx"))
    else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let force = args.iter().any(|a| a == "--force");
    let opt = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
    };
    let template = opt("--template");
    let map = opt("--map")
        .map(|m| {
            std::fs::read_to_string(m).unwrap_or_else(|e| {
                eprintln!("error: --map {m}: {e}");
                std::process::exit(1)
            })
        })
        .unwrap_or_default();
    let dir = args
        .iter()
        .position(|a| a == "-o")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(file).with_extension(""));
    let bytes = std::fs::read(file).unwrap_or_else(|e| {
        eprintln!("error: {file}: {e}");
        std::process::exit(1)
    });
    #[cfg(feature = "pdf")]
    {
        let md_path = dir.join("deck.md");
        if md_path.exists() && !force {
            eprintln!(
                "error: {} exists — --force to write over it",
                md_path.display()
            );
            std::process::exit(1);
        }
        // --lift: a template made from the deck's own looks, each slide on
        // the layout of its look
        let lifted = args.iter().any(|a| a == "--lift").then(|| {
            crate::report_template_from::template_from(&bytes).unwrap_or_else(|e| {
                eprintln!("error: --lift: {e}");
                std::process::exit(1)
            })
        });
        let tpl_name = if lifted.is_some() {
            "brand.potx".to_string()
        } else {
            template
                .and_then(|t| Path::new(t).file_name())
                .map_or("template.pptx".to_string(), |n| {
                    n.to_string_lossy().into_owned()
                })
        };
        let mut map = crate::report_import::parse_map(&map);
        if let Some(l) = &lifted {
            map.extend(
                l.slide_layout
                    .iter()
                    .map(|(n, name)| (format!("#{n}"), name.clone())),
            );
        }
        // a new look asked for: the slides are read, not their stored source
        let restyle = template.is_some() || lifted.is_some() || !map.is_empty();
        let imp = if restyle {
            crate::report_import::import(&bytes, &map, &tpl_name)
        } else {
            crate::report_import::import_with_source(&bytes, &tpl_name)
        }
        .unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(1)
        });
        let write = |p: &Path, b: &[u8]| {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            std::fs::write(p, b).unwrap_or_else(|e| {
                eprintln!("error: write {}: {e}", p.display());
                std::process::exit(1)
            });
        };
        write(&md_path, imp.md.as_bytes());
        match (template, &lifted) {
            (_, Some(l)) => {
                write(&dir.join(&tpl_name), &l.potx);
                for (name, slides) in &l.layouts {
                    let s: Vec<String> = slides.iter().map(usize::to_string).collect();
                    println!("  layout {name:<22} slides {}", s.join(", "));
                }
            }
            (Some(t), None) => {
                let b = std::fs::read(t).unwrap_or_else(|e| {
                    eprintln!("error: --template {t}: {e}");
                    std::process::exit(1)
                });
                write(&dir.join(&tpl_name), &b);
            }
            // the deck itself, under the name the report has for it (a plain
            // file name; a stored report without one has the built-in look)
            (None, None) => {
                if let Some(t) = imp.template.as_deref().filter(|t| {
                    Path::new(t).components().count() == 1
                        && Path::new(t).file_name().is_some()
                        && matches!(t.rsplit('.').next(), Some("pptx" | "potx"))
                }) {
                    write(&dir.join(t), &bytes);
                }
            }
        }
        if let Some(s) = &imp.source {
            write(&dir.join("source.md"), s.as_bytes());
        }
        for (name, b) in &imp.assets {
            write(&dir.join(name), b);
        }
        let slides = imp.md.matches("\n# ").count();
        let tpl_name = imp.template.clone().unwrap_or_default();
        println!(
            "wrote {} ({slides} slides), {} pictures in {}{}{tpl_name}",
            md_path.display(),
            imp.assets.len(),
            dir.join("assets").display(),
            if tpl_name.is_empty() { "" } else { ", " }
        );
        for r in &imp.report {
            println!("  - {r}");
        }
        if imp.stored {
            println!(
                "  - the SQL is the deck's: read it before you run it, if the deck isn't yours"
            );
        }
        if tpl_name.is_empty() {
            return;
        }
        println!(
            "next: dashboard template check {}",
            dir.join(&tpl_name).display()
        );
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = (bytes, dir, force);
        eprintln!("error: dashboard import needs a build with --features pdf");
        std::process::exit(2)
    }
}

/// The report compiler's codes, for `--check` (#1597).
const REPORT_CODES: &[&str] = &[
    "report/arrow",
    "report/bibliography",
    "report/box",
    "report/citation-locator",
    "report/citations-off",
    "report/csl",
    "report/diagram",
    "report/reference-doc",
    "report/unknown-citation",
    "report/unknown-footnote",
    "report/unknown-option",
    "report/unknown-ref",
    "report/unused-footnote",
];

/// A report's (or script's) SQL; the report compiler's warnings go to
/// stderr (#1597).
fn report_source(path: &str, text: &str) -> String {
    let (sql, warnings) = crate::report::source_sql_warned(path, text);
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    sql
}

/// `dashboard compare original.pptx rebuilt.pptx [-o dir]` (#1538): both
/// decks rendered, each slide pair side by side in `dir`, a difference per
/// slide, the largest first.
fn cmd_compare(args: &[String]) {
    let decks: Vec<&String> = args
        .iter()
        .filter(|a| a.to_ascii_lowercase().ends_with(".pptx"))
        .collect();
    let [a, b] = decks[..] else {
        eprintln!("usage: dashboard compare <original.pptx> <rebuilt.pptx> [-o dir]");
        std::process::exit(2);
    };
    let out = args
        .iter()
        .position(|x| x == "-o")
        .and_then(|i| args.get(i + 1))
        .map_or_else(|| PathBuf::from("compare"), PathBuf::from);
    #[cfg(feature = "pdf")]
    {
        match crate::report_compare::compare(Path::new(a), Path::new(b), &out) {
            Ok((mut pairs, na, nb)) => {
                if na != nb {
                    println!("the decks differ in length: {na} and {nb} slides — pairs as far as both go");
                }
                pairs.sort_by(|x, y| {
                    y.diff
                        .partial_cmp(&x.diff)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                println!(
                    "slide  difference  (largest first; side by side in {})",
                    out.display()
                );
                for p in &pairs {
                    println!("{:>5}  {:>9.1} %  {}", p.n, p.diff, p.file.display());
                }
                println!("all pairs: {}", out.join("sheet.png").display());
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1)
            }
        }
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = (a, b, out);
        eprintln!("error: dashboard compare needs a build with --features pdf");
        std::process::exit(2)
    }
}

/// The bytes of `doc`'s `reference-doc` (#1506 P2), read from the folder
/// of `source`; `None` without one.
#[cfg(feature = "pdf")]
fn template_of(doc: &crate::report_pdf::Doc, source: &Path) -> Result<Option<Vec<u8>>, String> {
    match doc.reference_doc.as_str() {
        "" => Ok(None),
        name => {
            let file = source.parent().unwrap_or(Path::new("")).join(name);
            std::fs::read(&file).map(Some).map_err(|e| {
                format!(
                    "reference-doc {name} could not be read ({}): {e}",
                    file.display()
                )
            })
        }
    }
}

/// Where `doc`'s blocks land (#1507): on PowerPoint's slides (`pptx`),
/// else on the PDF's pages or slides.
#[cfg(feature = "pdf")]
fn layout_doc(
    doc: &crate::report_pdf::Doc,
    pptx: bool,
    source: &Path,
) -> Result<crate::report_pdf::Layout, String> {
    if pptx {
        crate::report_pptx::pptx_layout(doc, template_of(doc, source)?.as_deref())
    } else {
        crate::report_pdf::layout(doc)
    }
}

#[cfg(not(feature = "pdf"))]
fn layout_doc(
    _: &crate::report_pdf::Doc,
    _: bool,
    _: &Path,
) -> Result<crate::report_pdf::Layout, String> {
    Err("this build has no PDF output (build with `--features pdf`)".into())
}

/// Write `doc` to `out`: typeset as a PDF, or a Word file for `.docx`
/// (#1468 R7), PowerPoint for `.pptx` (#1506; its `reference-doc` read
/// from the folder of `source`); its size in bytes.
#[cfg(feature = "pdf")]
fn write_doc(
    doc: &crate::report_pdf::Doc,
    out: &str,
    source: &Path,
    embed: bool,
) -> Result<usize, String> {
    let lower = out.to_ascii_lowercase();
    let bytes = if embed {
        use crate::report_pdf::Block;
        let (deck, starts) =
            crate::report_pptx::pptx_with_heads(doc, template_of(doc, source)?.as_deref())?;
        let md = std::fs::read_to_string(source).map_err(|e| e.to_string())?;
        let dir = source
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let heads: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Part(t) | Block::Section(t) | Block::Appendix(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let known = crate::report_source::same_heads(&crate::report_source::pieces(&md).1, &heads);
        let n = crate::report_source::pieces(&md).1.len();
        // (slides the compiler adds, as the notes, go with the last piece)
        let starts: Vec<usize> = starts.into_iter().map(|h| h.min(n)).collect();
        if !known {
            eprintln!("warning: the report's slides could not be matched to its headings: with a slide changed in PowerPoint, dashboard import reads them all from the deck");
        }
        crate::report_source::embed(
            &deck,
            &md,
            &crate::report_source::files_of(&md, dir),
            known.then_some(&starts[..]),
        )?
    } else if lower.ends_with(".pptx") {
        crate::report_pptx::pptx_with(doc, template_of(doc, source)?.as_deref())?
    } else if lower.ends_with(".docx") {
        crate::report_docx::docx(doc)?
    } else {
        crate::report_pdf::pdf(doc)?
    };
    std::fs::write(out, &bytes).map_err(|e| format!("write: {e}"))?;
    Ok(bytes.len())
}

#[cfg(not(feature = "pdf"))]
fn write_doc(_: &crate::report_pdf::Doc, _: &str, _: &Path, _: bool) -> Result<usize, String> {
    Err("this build has no PDF or Word output (build with `--features pdf`)".into())
}

/// The statements a script's header asks for before its own (#1133): its
/// `-- @load` extensions and its `-- @param` values — the default, or the
/// value `-P name=value` chose (#1468 R8: a report rendered with its
/// parameters), which must be one the parameter allows.
fn header_setup(script: &str, chosen: &[(String, String)]) -> Result<Vec<String>, String> {
    let meta = sv::parse_dashboard_meta("", script);
    for (name, _) in chosen {
        if !meta.params.iter().any(|p| &p.name == name) {
            return Err(format!("-P {name}: the dashboard has no parameter {name}"));
        }
    }
    let mut out: Vec<String> = meta
        .loads
        .iter()
        .map(|ext| format!("LOAD {ext};")) // identifier-validated by the parser
        .collect();
    for p in &meta.params {
        let value = match chosen.iter().rev().find(|(n, _)| n == &p.name) {
            Some((_, v)) if p.allowed.is_empty() || p.allowed.contains(v) => v.clone(),
            Some((_, v)) => {
                return Err(format!(
                    "-P {}={v}: not one of its values ({})",
                    p.name,
                    p.allowed.join(", ")
                ))
            }
            None => p.default.clone(),
        };
        out.push(format!(
            "{};",
            sv::set_variable(&p.name, &sv::sql_string_literal(&value))
        ));
    }
    Ok(out)
}

/// A queued marker's prefix (#1345), in place of a panel's ready HTML:
/// `\u{1}tab:` + `t` (a ::TAB), `s` (a ::SUBTAB) or `n` (an input's note) +
/// its name.
const TAB_MARK: &str = "\u{1}tab:";

/// Render one annotated dashboard script to a self-contained HTML page, in
/// one DuckDB session: every statement runs with everything before it
/// (setup DDL, `SET VARIABLE`, `LOAD`, TEMP views/tables, input defaults)
/// still in scope, in script order — the same session semantics as the
/// locked server's cold path and `dashboard --check`. #435: a single
/// persistent `duckdb` CLI child (`SessionRunner`) backs this, fed one
/// statement at a time — not a fresh process per statement replaying a
/// growing prelude of everything run so far (#414's original fix for this
/// session semantics, which worked but cost O(panels × setup): a setup
/// statement that reads a large file was re-run for every later panel).
/// An ordinary SQL error on one statement does not disturb the session —
/// later panels still see everything genuine setup before it left in
/// scope, and still render.
///
/// `data`: `anofox_data`, as `--data <dir>` / a locked server's
/// `options.data` set it — applied before any statement of the script runs,
/// so `-- @requires ${anofox_data}/…` and `getvariable('anofox_data')`
/// panels see it from the first statement.
///
/// `path_label` is cosmetic (the page's "rendered from <code>…</code>"
/// subtitle) — pass the dashboard's file name for a single-file render, or
/// its id for a folder/site render (#417), which can call this once per
/// dashboard.
///
/// `asset_root` (#514 PR B): the dashboard's own `assets/` folder,
/// canonicalized — a relative `::IMAGE`/`::IMAGE_DARK` source is inlined
/// from it as a `data:` URI; `None` (no such folder) draws the alt-text
/// placeholder for every relative source, as before PR B.
///
/// Returns the HTML and the number of rendered panels.
fn render_dashboard_html(
    script: &str,
    path_label: &str,
    data: Option<&str>,
    setup: &[String],
    theme_arg: Option<&str>,
    variant: Variant,
    asset_root: Option<&Path>,
) -> (String, usize, Vec<(usize, String)>) {
    // #1583: what failed, by statement — an optional input that is missing
    // (`-- @requires`) is no failure
    let failed = std::cell::RefCell::new(Vec::<(usize, String)>::new());
    let note = |i: usize, p: &sql::Panel, e: &str| {
        let optional =
            !(p.requires.is_empty() && p.tab_requires.is_empty()) && sql::is_missing_input_error(e);
        if !optional {
            failed.borrow_mut().push((i + 1, with_hint(e, &p.sql)));
        }
    };
    // Phase 1: run the script in order; collect chrome directives and the
    // panels' rows (a ::THEME anywhere applies to every panel).
    let mut chrome = DashboardChrome::default();
    type Rows = Result<Vec<serde_json::Map<String, serde_json::Value>>, String>;
    // The third element is each panel's own `::KPI_SIZE` ('compact') (#405);
    // the fourth is pre-rendered static HTML to push verbatim instead of the
    // usual chart render (#551: a `::SUBMIT` panel's disabled-button card —
    // this never needs the theme/opts the usual render does, so phase 1
    // builds it directly rather than threading a marker through to phase 2).
    // The last element: the panel's `::SPAN` / `::HEIGHT` (#1292).
    let mut queried: Vec<(sql::Panel, Rows, bool, Option<String>, page::Slot)> = Vec::new();
    let mut slot = page::Slot::default();
    let mut session = crate::host::duckdb_cli::SessionRunner::spawn(None).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(1);
    });
    let mut exec = |sql: &str| session.run(sql);
    // `SET VARIABLE anofox_data = …` opens the session, before the script's
    // own statements — as `--data` does for `--check` and a locked server.
    if let Some(dir) = data {
        let _ = exec(&data_set_stmt(dir));
    }
    // its `-- @load`s and `-- @param` values (#1468 R8), as a server opens it
    for stmt in setup {
        let _ = exec(stmt);
    }
    let mut sections = sql::requires::Sections::default();
    // A static HTML render shows only a ::VIEW group's first shown
    // alternative (#214) — the other alternatives' non-setup statements
    // never even run.
    let mut view_pick = sql::views::StaticPick::default();
    // The enclosing ::GROUP's own ::KPI_SIZE (#405) — a tile's own wins.
    let mut group_compact = false;
    // `::SHOW_IF` (#515): each condition's result, by plan index — a
    // condition always precedes what it governs (`sql::show_if::assign`), so
    // by the time a later statement's `show_if` is checked below, its
    // conditions were already run and cached here.
    let mut show_if_cache: std::collections::HashMap<usize, bool> =
        std::collections::HashMap::new();
    // `::GUIDE_STEP` (#516): each group's running count of shown markers —
    // see `dashboard::execute`'s identical `step_n` for why "of N" can't be
    // filled in here (phase 2 does it, once every step is collected).
    let mut step_n: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
    for (i, p) in sql::plan(script).into_iter().enumerate() {
        // A ::TAB / ::VIEW alternative whose `-- @requires` input is missing
        // is hidden: none of its panels are drawn (the tabs themselves are
        // flattened here).
        // `exec` is backed by a persistent session (#435), so there is no
        // prelude text to replay — it already has everything in scope.
        let hidden = sections.step(&p, |reqs| {
            lint::unmet_requirement(&mut exec, "", reqs).missing
        });
        if hidden.is_some() || view_pick.drop_panel(&p) {
            continue;
        }
        if !p.setup
            && !p.show_if.is_empty()
            && !p
                .show_if
                .iter()
                .all(|c| show_if_cache.get(c).copied().unwrap_or(false))
        {
            continue;
        }
        if p.roles.len() == 1 && matches!(p.roles[0].1, Role::ShowIf) {
            let v = exec(&format!("{};", p.sql))
                .ok()
                .and_then(|rows| rows.first().and_then(|r| r.values().next().cloned()));
            show_if_cache.insert(i, sql::condition::holds_json(v.as_ref()));
            continue;
        }
        if p.setup {
            // Genuine setup (DDL / SET / TEMP views and tables / …): it
            // already ran in the session `exec` backs, so it's already in
            // scope for every later statement — there's no prelude text to
            // grow and replay (#435).
            if let Err(e) = exec(&format!("{};", p.sql)) {
                note(i, &p, &e);
            }
            continue;
        }
        // An input renders nothing in the static output, but binds its default
        // (as the browser does on first load) for the getvariable() panels.
        if let Some(kind) = inputs::input_kind(&p.roles) {
            // #1345: in its place a note names the choice the page shows
            let mut shown = Vec::new();
            let mut label = None;
            let rows = exec(&format!("{};", p.sql));
            if let Err(e) = &rows {
                note(i, &p, e);
            }
            if let Ok(rows) = rows {
                // #435: sent to the session right away instead of a
                // prelude text to replay before later statements.
                let (idx, def) = (
                    inputs::input_index(&p.roles),
                    inputs::default_index(&p.roles),
                );
                for set in inputs::input_defaults_with(kind, idx, def, &rows) {
                    let _ = exec(&format!("{set};"));
                    if let Some((_, v)) = set.split_once(" = ") {
                        shown.push(v.trim().trim_matches('\'').replace("''", "'"));
                    }
                }
                let col = p
                    .roles
                    .iter()
                    .find(|(_, r)| *r == Role::Label)
                    .map(|(i, _)| *i);
                label = col
                    .and_then(|i| rows.first().and_then(|r| r.values().nth(i).cloned()))
                    .and_then(|v| v.as_str().map(str::to_string));
            }
            let label = label
                .or_else(|| {
                    let col = inputs::input_index(&p.roles);
                    p.names
                        .iter()
                        .find(|(i, _)| *i == col)
                        .map(|(_, n)| n.clone())
                })
                .unwrap_or_default();
            let mark = format!("{TAB_MARK}n{label}\u{1}{}", shown.join(", "));
            queried.push((
                p,
                Ok(Vec::new()),
                false,
                Some(mark),
                std::mem::take(&mut slot),
            ));
            continue;
        }
        if let Some(r) = p
            .roles
            .iter()
            .map(|(_, r)| *r)
            .find(|r| roles::is_chrome_directive(*r))
        {
            let rows = exec(&format!("{};", p.sql)).unwrap_or_default();
            let cell = |v: &serde_json::Value| match v {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Null => None,
                v => Some(v.to_string()),
            };
            // The first row's cells (an ::ASOF also reads its 'stale=…' cell).
            let cells = rows
                .first()
                .map(|r| r.values().map(cell).collect())
                .unwrap_or_default();
            chrome.apply_row(r, cells);
            continue;
        }
        // ::GROUP / ::ENDGROUP (#405): no box here (the static CLI output
        // is one figure per panel, no grid), but a ::GROUP's own
        // ::KPI_SIZE still cascades onto its tiles' own cards.
        if p.roles.iter().any(|(_, r)| *r == Role::GroupStart) {
            group_compact = if p.roles.iter().any(|(_, r)| *r == Role::KpiSize) {
                let rows = exec(&format!("{};", p.sql));
                kpi_size_json(&p.roles, &rows).unwrap_or(false)
            } else {
                false
            };
            continue;
        }
        if p.roles.iter().any(|(_, r)| *r == Role::GroupEnd) {
            group_compact = false;
            continue;
        }
        let section = p.roles.iter().any(|(_, r)| *r == Role::Section);
        let step_marker = p.step.as_ref().is_some_and(|s| s.marker);
        // `::GUIDE_STEP` (#516, decision 8): bind this step's 1-based
        // number (among the ones shown so far) before its own panels run,
        // exactly like an input's default (#435: sent to the session right
        // away, no prelude text to replay).
        if step_marker {
            let s = p.step.as_ref().unwrap();
            let n = step_n.entry(s.group).or_insert(0);
            *n += 1;
            let _ = exec(&format!("{};", sv::set_variable(&s.var, &n.to_string())));
        }
        // `::SUBMIT` (#551): a static export can never POST `/api/submit`
        // (no script runs it), so this renders a disabled button naming
        // why instead of nothing — the plan §6 "never a silent no-op" rule
        // `web/app.js`'s `mkSubmit` already follows in the browser.
        // #684: a ::SAVE likewise.
        let save = p.roles.iter().any(|(_, r)| *r == Role::Save);
        if save || p.roles.iter().any(|(_, r)| *r == Role::Submit) {
            let rows = exec(&format!("{};", p.sql)).unwrap_or_default();
            let idx = p
                .roles
                .iter()
                .find(|(_, r)| *r == Role::Submit || *r == Role::Save)
                .map(|(i, _)| *i);
            let label = idx
                .and_then(|i| rows.first().and_then(|r| r.get(&format!("c{i}"))))
                .and_then(|v| v.as_str())
                .unwrap_or(if save { "Save" } else { "Submit" });
            let reason = if save {
                "Saving needs the dashboard server"
            } else {
                "Submitting needs the dashboard server"
            };
            let html = sv::submit_disabled_html(label, i, reason);
            queried.push((
                p,
                Ok(Vec::new()),
                false,
                Some(html),
                std::mem::take(&mut slot),
            ));
            continue;
        }
        // A ::FIGURE (#661) draws its cells (the statements after it, each
        // carrying `figure`) as one picture — its own row holds its options.
        let figure = p.roles.iter().any(|(_, r)| *r == Role::FigureStart);
        // Layout directives are interactive — the browser builder / `serve`
        // handle them; the static CLI output skips them (role registry).
        if crate::page::Slot::is_layout(&p.roles) {
            let row = exec(&format!("{};", crate::page::Slot::query(&p.roles, &p.sql)))
                .ok()
                .and_then(|r| r.into_iter().next());
            slot.read(&p.roles, |i| {
                row.as_ref()
                    .and_then(|r| r.get(&format!("c{i}")))
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        v => v.to_string(),
                    })
            });
            continue;
        }
        // #1345: a ::TAB / ::SUBTAB keeps its place — a marker for phase 2
        // (TAB_MARK + the tab's name), which opens the tab's section.
        if let Some(sub) = p.tab_kind() {
            let col = p
                .roles
                .iter()
                .position(|(_, r)| matches!(r, Role::Tab | Role::SubTab))
                .unwrap_or(0);
            let label = exec(&format!("{};", p.sql))
                .ok()
                .and_then(|r| r.into_iter().next())
                .and_then(|r| r.values().nth(col).cloned())
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let mark = format!("{TAB_MARK}{}{label}", if sub { "s" } else { "t" });
            queried.push((
                p,
                Ok(Vec::new()),
                false,
                Some(mark),
                std::mem::take(&mut slot),
            ));
            continue;
        }
        if roles::is_directive_panel(&p.roles) && !section && !step_marker && !figure {
            continue;
        }
        let rows = exec(&format!("{};", p.sql));
        if let Err(e) = &rows {
            note(i, &p, e);
        }
        // #682: an editable ::DIAGRAM binds its graph variable for the panels
        // after it.
        if let Ok(r) = &rows {
            let cols = sql::columns_from_rows(r, &p.roles);
            if let Some(set) = crate::diagram_edit::default_set(&p.roles, &p.names, &cols) {
                let _ = exec(&format!("{set};"));
            }
        }
        let compact = kpi_size_json(&p.roles, &rows).unwrap_or(group_compact);
        queried.push((p, rows, compact, None, std::mem::take(&mut slot)));
    }

    // #1421: 'acme+dark'::THEME reads themes/acme.json
    chrome.load_custom_themes(|q| {
        let rows = exec(&format!("{q};")).ok()?;
        match rows.first()?.values().next()? {
            serde_json::Value::String(t) => Some(t.clone()),
            _ => None,
        }
    });
    let set = chrome.resolve(theme_arg).unwrap_or_else(|e| {
        eprintln!("theme: {e}");
        std::process::exit(2);
    });
    let t = set.pick(variant).clone();
    let opts = RenderOptions {
        locale: t
            .locale
            .as_deref()
            .and_then(Locale::from_tag)
            .unwrap_or_default(),
        theme: Arc::new(t.clone()),
        asset_root: asset_root.map(Path::to_path_buf),
        ..RenderOptions::default()
    };

    // #536: this dashboard's own `-- @markdown_style` default, read once —
    // every ::MARKDOWN panel without its own ::MARKDOWN_STYLE (and without
    // ::CALLOUT, which always draws 'callout') falls back to it. Static
    // output draws the chosen chrome through the same CSS classes the
    // browser uses (web/theme-base.css, embedded by `page::render` below).
    let meta = sv::parse_dashboard_meta("", script);
    let md_default = meta.markdown_style.clone();
    // #1468: a story reads as one column, every panel its width
    let story = meta.layout.as_deref() == Some("story");
    // Phase 2: render.
    let mut panels = String::new();
    let mut n = 0;
    // `::GUIDE_STEP` (#516): `queried` only ever holds what phase 1 kept
    // shown, so its total marker count per group ("of N") is known now.
    let mut static_steps = {
        let shown: Vec<&sql::Panel> = queried.iter().map(|(p, ..)| p).collect();
        sql::steps::StaticSteps::new(&shown)
    };
    // a page with any ::SPAN lays its panels on the 12-column grid (#1345)
    let spans = queried.iter().any(|(.., slot)| slot.span.is_some());
    // #1345: each panel also drawn at phone width, unless the page fits its
    // panels to the window (its layout needs the drawing as the card's last
    // child)
    let fit = page::static_fit(&sql::plan(script));
    let phone = !fit;
    let mut queried = queried.into_iter().peekable();
    let mut in_tab = false;
    let at: std::collections::HashMap<String, usize> = sql::plan(script)
        .into_iter()
        .enumerate()
        .map(|(i, p)| (p.sql, i))
        .collect();
    // a panel that has its rows and still can't be drawn
    let undrawn = |p: &sql::Panel, e: &dyn std::fmt::Display| {
        let e = e.to_string();
        let i = at.get(&p.sql).copied().unwrap_or(0);
        let mut f = failed.borrow_mut();
        // (once, though a panel is drawn at two widths)
        if !f.iter().any(|(s, r)| *s == i + 1 && *r == e) {
            f.push((i + 1, e.clone()));
        }
        error_pre(&format!("error: {e}"))
    };
    while let Some((p, rows, compact, static_html, slot)) = queried.next() {
        let (pw, ph) = if story {
            slot.size_at(page::STORY_PX)
        } else {
            slot.size(spans)
        };
        let span = if story { String::new() } else { slot.class() };
        if let Some(html) = static_html {
            // a tab's marker (#1345): opens its section, a sub-tab's a heading
            if let Some(m) = html.strip_prefix(TAB_MARK) {
                match m.split_at(1) {
                    ("t", label) => {
                        panels.push_str(&page::tab_open(label, in_tab));
                        in_tab = true;
                    }
                    ("n", note) => {
                        let (label, shown) = note.split_once('\u{1}').unwrap_or((note, ""));
                        panels.push_str(&page::input_note(label, shown));
                    }
                    (_, label) => panels.push_str(&format!(
                        "<h3 class=\"section dp-subtab\">{}</h3>",
                        escape_xml(label)
                    )),
                }
                continue;
            }
            panels.push_str(&html);
            n += 1;
            continue;
        }
        let rows = match rows {
            Ok(r) => r,
            Err(e) => {
                panels.push_str(&format!(
                    "<figure class=\"panel\">{}</figure>",
                    error_pre(&with_hint(&e, &p.sql))
                ));
                n += 1;
                continue;
            }
        };
        // A ::FIGURE (#661): its cells (the entries right after it) composed
        // into one picture.
        if p.roles.iter().any(|(_, r)| *r == Role::FigureStart) {
            let mut cells = Vec::new();
            while let Some((q, r, ..)) = queried.next_if(|(q, ..)| q.figure.is_some()) {
                let r = r.ok();
                cells.push(crate::figure::Cell {
                    name: q.name.clone(),
                    zoom: None,
                    cols: r
                        .as_ref()
                        .map(|r| sql::columns_from_rows(r, &q.roles))
                        .unwrap_or_default(),
                    // #694: a non-chart cell is drawn from the whole result
                    raw: r.map(|r| crate::figure::CellRows {
                        rows: sql::result_columns(&r),
                        roles: q.roles.clone(),
                        names: q.names.clone(),
                    }),
                });
            }
            let svg = crate::figure::render_with_title(
                &sql::columns_from_rows(&rows, &p.roles),
                &cells,
                920,
                460,
                &opts,
            )
            .unwrap_or_else(|e| undrawn(&p, &e));
            panels.push_str(&format!(
                "<figure class=\"panel dp-figure{span}\">{svg}</figure>"
            ));
            n += 1;
            continue;
        }
        // A contract plot call: one figure per result row (GROUP BY key).
        if let Some(cp) = &p.contract {
            let narrow = if phone {
                sql::contract_call::render_titled_rows(
                    cp,
                    &rows,
                    &p.roles,
                    page::PHONE_PX,
                    ph,
                    &opts,
                )
            } else {
                Vec::new()
            };
            let mut narrow = narrow.into_iter();
            // #1520: 'caption'::MARKDOWN_STYLE texts right after it go under
            // its last plot
            let mut captions = String::new();
            while let Some(c) = queried.peek().and_then(|(q, r, ..)| {
                dashboard::contract_caption_html(r.as_ref().ok()?, &q.roles, &opts)
            }) {
                queried.next();
                captions.push_str(&c);
            }
            let plots = sql::contract_call::render_titled_rows(cp, &rows, &p.roles, pw, ph, &opts);
            let last = plots.len().saturating_sub(1);
            for (k, r) in plots.into_iter().enumerate() {
                let wide = r.unwrap_or_else(|e| undrawn(&p, &e));
                let svg = page::with_phone(wide, narrow.next().and_then(|r| r.ok()));
                let cap = if k == last { captions.as_str() } else { "" };
                panels.push_str(&format!(
                    "<figure class=\"panel{span}\">{svg}{cap}</figure>"
                ));
                n += 1;
            }
            continue;
        }
        // A label-only panel / ::SECTION is a spanning section heading, not
        // a card — so is a ::GUIDE_STEP marker (#516 decision 8: the static
        // output flattens the stepper into a run of these headings).
        let section = p.roles.iter().any(|(_, r)| *r == Role::Section);
        let step_n_of = p.step.as_ref().filter(|s| s.marker).and_then(|_| {
            static_steps.step(&p).into_iter().find_map(|e| match e {
                sql::steps::StaticEvent::Heading { n, of, .. } => Some((n, of)),
                _ => None,
            })
        });
        if section
            || (p.roles.len() == 1 && matches!(p.roles[0].1, Role::Label))
            || step_n_of.is_some()
        {
            let text = match step_n_of {
                Some((n, of)) => {
                    let idx = p
                        .roles
                        .iter()
                        .find(|(_, r)| *r == Role::GuideStep)
                        .map(|(i, _)| *i);
                    let label = idx
                        .and_then(|i| rows.first().and_then(|r| r.get(&format!("c{i}"))))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if label.is_empty() {
                        format!("Step {n} of {of}")
                    } else {
                        format!("Step {n} of {of} · {label}")
                    }
                }
                None => rows
                    .first()
                    .and_then(|r| r.values().next())
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            };
            panels.push_str(&format!("<h2 class=\"section\">{}</h2>", escape_xml(&text)));
            continue;
        }
        let mut cols =
            crate::name_columns(sql::columns_from_rows(&rows, &p.roles), &p.roles, &p.names);
        // A ::GROUP's ::KPI_SIZE cascading onto this tile (#405): a synthetic
        // column, since this isn't a tile's own cast — kpi::Kpi::from_columns
        // reads the first ::KPI_SIZE column it finds, own one first.
        if compact {
            cols.push(crate::Column::new(
                "_kpi_size",
                Role::KpiSize,
                vec![crate::Value::Str("compact".into())],
            ));
        }
        // ::TRACKs right after a chart sit under it, in its figure.
        let mut tracks = Vec::new();
        while let Some((q, r, ..)) = queried.next_if(|(q, ..)| track::is_track(&q.roles)) {
            if let Ok(r) = r {
                tracks.push((sql::columns_from_rows(&r, &q.roles), 0));
            }
        }
        // #692: 'caption'::MARKDOWN_STYLE texts right after a chart go under
        // it, in its figure.
        let mut captions = String::new();
        while let Some(c) = queried.peek().and_then(|(q, r, ..)| {
            dashboard::caption_html(&rows, &p.roles, r.as_ref().ok()?, &q.roles, &opts)
        }) {
            queried.next();
            captions.push_str(&c);
        }
        // A ::TABLE / ::PAGED panel (#427): its rewrite keeps each column's
        // own name rather than aliasing it to `cN` (`sql::rewrite_list`'s
        // `keep_intact`), so the `cols` built above (indexed by `cN`) can't
        // see most of its columns — the same raw, name-keyed rows `--svg`
        // and `serve` already read instead, through the shared table
        // renderer (`dashboard::render_panel_doc_svg`).
        // #536: a ::MARKDOWN panel's chrome — same resolution as the
        // browser's resolveMdChrome(), drawn through the same CSS classes
        // (web/theme-base.css, embedded in this page by `page::render`).
        let text_of = |role: Role| -> Option<String> {
            let (i, _) = p.roles.iter().find(|(_, r)| *r == role)?;
            rows.first()?
                .get(&format!("c{i}"))
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        let is_md = p.roles.iter().any(|(_, r)| matches!(r, Role::Markdown));
        let callout = p
            .roles
            .iter()
            .any(|(_, r)| matches!(r, Role::Callout))
            .then(|| text_of(Role::Callout).unwrap_or_default());
        let md_chrome = |default: Option<&str>| {
            roles::resolve_markdown_chrome(
                text_of(Role::MarkdownStyle).as_deref(),
                callout.is_some(),
                text_of(Role::MarkdownTone).as_deref(),
                default,
            )
        };
        // a 'details' tone (#691) folds the text under its label, shown open
        let fold = match md_chrome(md_default.as_deref()).1 {
            Some(("details", label)) => Some(label.unwrap_or_else(|| "Details".into())),
            _ => None,
        };
        // #1345: a ::MARKDOWN text as HTML, by the browser's own rules
        let md_html = is_md
            .then(|| dashboard::markdown_panel_html(&rows, &p.roles, fold.as_deref(), &opts))
            .flatten();
        // the panel drawn at `w` wide (`h` high, a table all its rows)
        let draw = |w: u32, h: u32| {
            if p.roles
                .iter()
                .any(|(_, r)| matches!(r, Role::Table | Role::Record | Role::PagedTable))
            {
                let named_rows = sql::result_columns(&rows);
                // #1345: all its rows (up to a cap) unless its ::HEIGHT says
                let h = match slot.height {
                    Some(_) => h,
                    None => dashboard::static_table_height(&named_rows, &p.roles, w as f64),
                };
                dashboard::render_panel_doc_svg(
                    &named_rows,
                    &p.roles,
                    &p.names,
                    w as f64,
                    h as f64,
                    &opts,
                    false,
                    &tracks,
                    Default::default(),
                    compact,
                )
            } else {
                // Its ::TITLE bar, as on a dashboard card (#232).
                render_with_title(&cols, &tracks, w, h, &opts).unwrap_or_else(|e| undrawn(&p, &e))
            }
        };
        let svg = match md_html {
            Some(html) => html,
            None => page::with_phone(draw(pw, ph), phone.then(|| page::phone_drawing(draw, ph))),
        };
        let (class, icon_attrs) = if is_md {
            let (class, attrs) = roles::markdown_figure_attrs(
                text_of(Role::MarkdownStyle).as_deref(),
                callout.as_deref(),
                text_of(Role::MarkdownTone).as_deref(),
                md_default.as_deref(),
            );
            // a folded text's label is its <summary>, not a tone label
            (class, if fold.is_some() { String::new() } else { attrs })
        } else {
            ("panel".to_string(), String::new())
        };
        // #1468: a story's `-- @name`d panel is the target of its
        // cross-references (`[Figure 1](#fig-x)`)
        let id = match (&p.name, story) {
            (Some(name), true) => format!(" id=\"{}\"", escape_xml(name)),
            _ => String::new(),
        };
        panels.push_str(&format!(
            "<figure class=\"{class}{span}\"{id}{icon_attrs}>{svg}{captions}</figure>"
        ));
        n += 1;
    }

    if in_tab {
        panels.push_str("</section>");
    }
    // #1345: the page is named by the dashboard's `-- @title` and
    // `-- @description` (a `::DASHBOARD_TITLE` / brand still wins).
    let html = page::render(&page::StaticPage {
        theme: &t,
        fallback_title: if meta.title.trim().is_empty() {
            "anofox-visualization dashboard"
        } else {
            meta.title.trim()
        },
        description: meta.description.as_deref(),
        subtitle_html: format!(
            "rendered from <code>{}</code> · {n} panels",
            escape_xml(path_label)
        ),
        head_extra: String::new(),
        controls_html: String::new(),
        panels_html: panels,
        fit,
        story: story.then(|| page::StoryHead::of(&meta)),
    });
    let mut failed = failed.into_inner();
    failed.sort_by_key(|(stmt, _)| *stmt);
    (html, n, failed)
}

/// The DuckDB CLI as a headless [`dashboard::DataProvider`]: #435, one
/// persistent `duckdb :memory:` child (`SessionRunner`), fed one statement
/// at a time — a real connection's session state (`SET VARIABLE`, `LOAD`,
/// TEMP views/tables, any other setup) just carries forward on its own, so
/// a `::TEMP VIEW`/`SET VARIABLE` a panel depends on is still in scope
/// however many statements separate them, without replaying anything.
struct CliProvider {
    session: crate::host::duckdb_cli::SessionRunner,
}

impl CliProvider {
    /// `sql`'s real DuckDB column types (`DESCRIBE`, as a round in the same
    /// session — #435, no prelude replay needed) — `name → column_type`
    /// (`"VARCHAR"`, `"DECIMAL(10,2)"`, …). Empty on any failure (a
    /// provider-level detail, not a panel error): `query` then falls back
    /// to `result_columns_typed`'s old per-value numeric guess, same as
    /// before #424 fixed it for the common case.
    fn column_types(&mut self, sql: &str) -> std::collections::HashMap<String, String> {
        let describe = format!("DESCRIBE {};", sql.trim().trim_end_matches(';'));
        let Ok(rows) = self.session.run(&describe) else {
            return std::collections::HashMap::new();
        };
        rows.into_iter()
            .filter_map(|r| {
                let name = r.get("column_name")?.as_str()?.to_string();
                let ty = r.get("column_type")?.as_str()?.to_string();
                Some((name, ty))
            })
            .collect()
    }
}

impl dashboard::DataProvider for CliProvider {
    fn execute(&mut self, sql: &str) -> Result<(), String> {
        self.session.run(&format!("{sql};"))?;
        Ok(())
    }
    fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<crate::Value>)>, String> {
        // #424: a VARCHAR column whose values happen to parse as numbers
        // (binary-classifier labels `'0'`/`'1'`) must stay discrete — ask
        // DuckDB's own types rather than guessing from the JSON text.
        // #435: both rounds run in the same session, no prelude replay.
        let types = self.column_types(sql);
        let rows = self.session.run(&format!("{sql};"))?;
        Ok(sql::result_columns_typed(&rows, &types))
    }
}

/// `sql_path`'s own `assets/` folder (its parent directory's `assets/`),
/// canonicalized — `None` when there is no such folder next to it. Shared
/// by `cmd_svg` and `cmd_render` ([`render_dashboard_html`]'s `asset_root`
/// argument). `cmd_check`'s `image_root` and `cmd_site`'s asset copy use
/// [`crate::image::canonical_assets_dir`] directly — they
/// already have the dashboards *folder*, not a single `.sql` file's path.
fn dashboard_assets_root(sql_path: &Path) -> Option<PathBuf> {
    sql_path
        .parent()
        .and_then(crate::image::canonical_assets_dir)
}

/// The most tiles `--site --basemap` writes (#946): a tile source's usage
/// policy (OpenStreetMap's forbids bulk downloads) and the site's size.
#[cfg(feature = "auth")]
const SITE_MAX_TILES: usize = 3000;

/// `dashboard --site --basemap` (#946): fetch the tiles every `::MAPTILES`
/// dashboard's maps draw on the page ([`dashboard::site_map_tiles`]) into
/// `<out>/tiles/<z>/<x>/<y>`; returns site.json's `basemap`.
#[cfg(feature = "auth")]
fn site_write_tiles(
    arg: &str,
    dashboards: &[SiteDash],
    data: Option<&str>,
    out: &Path,
) -> Result<serde_json::Value, String> {
    use crate::host::tiles::{uses_map_tiles, Tiles};
    let tiles = Tiles::from_arg(arg)?;
    let mut want = std::collections::BTreeSet::new();
    for d in dashboards.iter().filter(|d| uses_map_tiles(&d.sql)) {
        let session = crate::host::duckdb_cli::SessionRunner::spawn(None)?;
        let mut p = CliProvider { session };
        if let Some(dir) = data {
            p.session.run(&data_set_stmt(dir))?;
        }
        want.extend(dashboard::site_map_tiles(
            &d.sql,
            &mut p,
            &tiles.opts.attribution,
            tiles.opts.max_zoom,
        ));
    }
    if want.len() > SITE_MAX_TILES {
        return Err(format!(
            "--basemap: the maps need {} tiles, more than {SITE_MAX_TILES} — narrow the maps' areas, \
             lower options.basemap.max_zoom or use your own tile server",
            want.len()
        ));
    }
    let (mut wrote, mut missing) = (0, 0);
    // as the server: at most upstream_per_minute fetches from the source
    let gap = std::time::Duration::from_secs(60) / tiles.opts.upstream_per_minute.max(1);
    let mut last: Option<std::time::Instant> = None;
    for &(z, x, y) in &want {
        if tiles.is_upstream(z, x, y) {
            if let Some(t) = last {
                std::thread::sleep(gap.saturating_sub(t.elapsed()));
            }
            last = Some(std::time::Instant::now());
        }
        match tiles.get(z, x, y) {
            Ok((bytes, _)) => {
                let dir = out.join("tiles").join(z.to_string()).join(x.to_string());
                std::fs::create_dir_all(&dir).map_err(|e| format!("tiles: {e}"))?;
                std::fs::write(dir.join(y.to_string()), bytes)
                    .map_err(|e| format!("tiles: {e}"))?;
                wrote += 1;
            }
            Err(e) => {
                missing += 1;
                if missing <= 3 {
                    eprintln!("--site: tile {z}/{x}/{y}: {e:?}");
                }
            }
        }
    }
    eprintln!("--site: wrote {wrote} map tiles ({missing} missing)");
    Ok(serde_json::json!({
        "attribution": tiles.opts.attribution,
        "max_zoom": tiles.opts.max_zoom,
    }))
}

#[cfg(not(feature = "auth"))]
fn site_write_tiles(
    _: &str,
    _: &[SiteDash],
    _: Option<&str>,
    _: &Path,
) -> Result<serde_json::Value, String> {
    Err("--basemap needs a build with the serve feature".into())
}

/// `--basemap <json | file>` (#760): `options.basemap`'s object; the tiles
/// are fetched now and embedded in the SVG.
#[cfg(feature = "auth")]
fn basemap_arg(v: &str) -> crate::Basemap {
    use crate::host::tiles::Tiles;
    match Tiles::from_arg(v) {
        Ok(t) => std::sync::Arc::new(t).basemap(|| true),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    }
}

#[cfg(not(feature = "auth"))]
fn basemap_arg(_: &str) -> crate::Basemap {
    eprintln!("error: --basemap needs a build with the serve feature");
    std::process::exit(2);
}

/// `dashboard --svg <file.sql> [out.svg] [--theme T] [--dark] [--width N] [--data <dir>]
/// [--basemap <json | file>]`:
/// the whole dashboard (KPIs, tables, charts, header) as one SVG.
fn cmd_svg(args: &[String]) {
    let mut pos: Vec<String> = Vec::new();
    let mut o = dashboard::DashboardOptions::default();
    let mut data: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--theme" => o.theme = it.next().map(|v| theme_spec_arg(v)),
            "--dark" => o.variant = Variant::Dark,
            "--width" => o.width = it.next().and_then(|v| v.parse().ok()).unwrap_or(o.width),
            "--data" => data = it.next().cloned(),
            "--basemap" => o.basemap = it.next().map(|v| basemap_arg(v)),
            _ => pos.push(a.clone()),
        }
    }
    let Some(path) = pos.first().cloned() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let out = pos
        .get(1)
        .cloned()
        .unwrap_or_else(|| "dashboard.svg".into());
    let script = std::fs::read_to_string(&path)
        .map(|t| report_source(&path, &t))
        .unwrap_or_else(|e| fail(&format!("{path}: {e}")));
    // #1156: a module this build lacks — say so, run nothing
    if let Some(m) = crate::module::missing_message(&script) {
        eprintln!("{path}: {m}");
        std::process::exit(2);
    }
    // #514 PR B: a relative `::IMAGE` source means `assets/` next to the
    // .sql file; missing (no such folder) is not an error — every relative
    // source just draws its placeholder, as before PR B.
    o.asset_root = dashboard_assets_root(Path::new(&path));
    let session = crate::host::duckdb_cli::SessionRunner::spawn(None).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(1);
    });
    let mut p = CliProvider { session };
    // `anofox_data` opens the session, before the script's own statements.
    if let Some(dir) = data.as_deref() {
        if let Err(e) = p.session.run(&data_set_stmt(dir)) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
    match dashboard::render_dashboard(&script, &mut p, &o) {
        Ok(r) => {
            std::fs::write(&out, r.svg).unwrap_or_else(|e| fail(&format!("write {out}: {e}")));
            println!("wrote {out}");
            // #1267: say which panels are missing from the picture
            exit_dropped(&path, &r.dropped);
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

/// `--theme` value: a `.json` path is read (a theme definition file),
/// anything else is a theme spec (`dark`, `colorblind+dark`, inline JSON).
fn theme_spec_arg(v: &str) -> String {
    if v.ends_with(".json") && std::path::Path::new(v).exists() {
        std::fs::read_to_string(v).unwrap_or_else(|e| {
            eprintln!("read {v}: {e}");
            std::process::exit(2);
        })
    } else {
        v.to_string()
    }
}

/// `dashboard --theme-css <spec> [--dark]`: print the theme's CSS token block.
fn cmd_theme_css(args: &[String]) {
    let spec = args.first().map(|v| theme_spec_arg(v)).unwrap_or_default();
    let dark = args.iter().any(|a| a == "--dark");
    match theme::resolve(&spec) {
        Ok(set) => println!(
            "{}",
            set.pick(if dark { Variant::Dark } else { Variant::Light })
                .css_vars()
        ),
        Err(e) => {
            eprintln!("theme: {e}");
            std::process::exit(2);
        }
    }
}

/// `dashboard --themes`: the built-in themes.
fn cmd_themes() {
    for (name, about) in theme::BUILTINS {
        let set = theme::resolve(name).expect("built-in");
        let sw: Vec<String> = set
            .default_variant()
            .palette
            .iter()
            .take(6)
            .map(|c| theme::hex(*c))
            .collect();
        println!(
            "{name:<14} {about}\n               palette {}  mode {}",
            sw.join(" "),
            set.mode.as_str()
        );
    }
}

/// Lint a dashboard: report panels that error, render wrong, are silently
/// dropped to setup, or return no rows. Exit 1 if there are errors. A folder
/// (a served folder) lints each `.sql` in it, plus the folder checks
/// (`lint::folder_diags`: a duplicate `-- @title`, a file name the servers
/// skip).
fn cmd_check(args: &[String]) {
    let json_out = args.iter().any(|a| a == "--json");
    // --db <file>: validate against a prebuilt (read-only) database — its views
    // and tables are already in scope, so the dashboards are pure queries.
    let mut db: Option<String> = None;
    // --policy <file.json>: also check the dashboard against an access policy
    // (needs --db: the policy is checked against that database's tables).
    let mut policy: Option<String> = None;
    let mut path = None;
    let mut design = true; // --no-design turns off the design/* advisory pass
    let mut strict = false; // --strict makes design/* warnings fail the exit code
                            // --data <dir>: the data root a locked server sets as anofox_data.
    let mut data: Option<String> = None;
    // --options locked.json (#517 S2): the locked server's own options
    // file, for submit/not-enabled and state/not-enabled — whether this
    // dashboard's id is actually named in that file's options.state.
    let mut options: Option<String> = None;
    // --agent (#862): also what publishing as an agent needs (agent/*).
    let mut agent = false;
    // --digest (#1095): a chart/drawn note per chart, what it draws.
    let mut digest = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--agent" => agent = true,
            "--digest" => digest = true,
            "--db" => db = it.next().cloned(),
            "--data" => data = it.next().cloned(),
            "--policy" => policy = it.next().cloned(),
            "--options" => options = it.next().cloned(),
            "--json" => {}
            "--no-design" => design = false,
            "--strict" => strict = true,
            _ if !a.starts_with("--") => path = Some(a.clone()),
            _ => {}
        }
    }
    let Some(path) = path else {
        eprintln!(
            "usage: dashboard --check <file.sql | folder> [--json] [--db prebuilt.duckdb] \
             [--policy policy.json] [--data dir] [--options locked.json] [--strict] [--no-design] \
             [--agent]"
        );
        std::process::exit(2);
    };
    if policy.is_some() && db.is_none() {
        eprintln!("--policy needs --db <the database the server snapshots>");
        std::process::exit(2);
    }
    // #1468: a report (.md / .qmd) reads as its compiled story dashboard
    let read = |p: &str| {
        std::fs::read_to_string(p)
            .map(|t| crate::report::source_sql(p, &t))
            .unwrap_or_else(|e| {
                eprintln!("read {p}: {e}");
                std::process::exit(2);
            })
    };
    // `SET VARIABLE anofox_data = '<dir>'` opens every session (as on a
    // locked server, before the dashboard's own statements).
    let data_set = data.as_deref().map(data_set_stmt).unwrap_or_default();
    // (submit-enabled dashboards, state-enabled dashboards) from
    // `--options`'s `options.state`, or `None` when `--options` wasn't
    // given — submit/not-enabled and state/not-enabled are skipped
    // entirely then (plan §3: "With --options locked.json").
    // #772: `options.folders` — the server serves the subfolders too.
    let mut folders = false;
    let state_enablement: Option<(Vec<String>, Vec<String>)> = options.as_deref().map(|p| {
        let json = read(p);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_else(|e| {
            eprintln!("--options: bad JSON: {e}");
            std::process::exit(2);
        });
        let m = v.as_object().unwrap_or_else(|| {
            eprintln!("--options must be a JSON object");
            std::process::exit(2);
        });
        folders = m.get("folders").and_then(serde_json::Value::as_bool) == Some(true);
        match m.get("state") {
            Some(state_val) => {
                let parsed =
                    crate::host::state::StateOptions::parse(state_val).unwrap_or_else(|e| {
                        eprintln!("--options: state: {e}");
                        std::process::exit(2);
                    });
                let state_enabled: Vec<String> = parsed
                    .named_dashboards()
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                (parsed.dashboards.clone(), state_enabled)
            }
            None => (Vec::new(), Vec::new()),
        }
    });
    let folder = std::path::Path::new(&path).is_dir();
    // #514 PR B: `image/missing-file` needs the dashboard's own folder —
    // `--check <file.sql>` uses its directory, `--check <folder>` the
    // folder itself (plan-514's own rule, mirrored by `--site` below).
    let image_root = if folder {
        crate::image::canonical_assets_dir(Path::new(&path))
    } else {
        dashboard_assets_root(Path::new(&path))
    };
    let lint_one = |script: &str, file: &Path| -> Vec<lint::Diagnostic> {
        // #435: one persistent session per file (in-memory, or read-only
        // against --db) backs the whole check — not a fresh process per
        // statement replaying everything run so far. A folder's dashboards
        // each get their own fresh session (one per `lint_one` call), same
        // isolation the old per-statement replay gave them implicitly.
        let mut session = crate::host::duckdb_cli::SessionRunner::spawn(db.as_deref())
            .unwrap_or_else(|e| {
                eprintln!("error: {e}");
                std::process::exit(1);
            });
        if !data_set.is_empty() {
            let _ = session.run(&data_set);
        }
        // #1133: as `serve --dashboards` opens each page — its `-- @load`
        // extensions loaded and its `-- @param` defaults bound — so a panel
        // filtered by a param isn't reported empty, nor an extension's
        // function missing.
        for stmt in header_setup(script, &[]).unwrap_or_default() {
            let _ = session.run(&stmt);
        }
        let mut diags = lint::check_opts(
            script,
            |sql| session.run(sql),
            lint::LintOptions {
                design,
                stateful_session: true,
                image_root: image_root.clone(),
                digest,
            },
        );
        if let (Some(p), Some(db)) = (&policy, db.as_deref()) {
            diags.extend(policy_diags(script, db, p));
        }
        if agent {
            diags.extend(lint::agent_diags(script));
            // #982: `-- @schema <id>` — only the contract's tables
            let mut duck = |sql: &str| -> Result<Vec<Vec<Option<String>>>, String> {
                // the session reads a statement up to its `;` (a newline
                // first: one may end in a `--` comment)
                let sql = format!("{}\n;", sql.trim().trim_end_matches(';'));
                Ok(session
                    .run(&sql)?
                    .into_iter()
                    .map(|r| {
                        r.into_values()
                            .map(|v| match v {
                                serde_json::Value::Null => None,
                                serde_json::Value::String(s) => Some(s),
                                other => Some(other.to_string()),
                            })
                            .collect()
                    })
                    .collect())
            };
            diags.extend(contract_diags(script, file, &mut duck));
        }
        diags
    };
    // (file, its diagnostics): one entry for a file, one per .sql for a folder
    let mut files: Vec<(String, Vec<lint::Diagnostic>)> = Vec::new();
    if folder {
        // The folder's `.sql` files (relative names), and with `folders`
        // those one level down, as the server reads them (#772).
        let list = |dir: &str| -> Vec<std::fs::DirEntry> {
            std::fs::read_dir(dir)
                .unwrap_or_else(|e| {
                    eprintln!("read {dir}: {e}");
                    std::process::exit(2);
                })
                .flatten()
                .collect()
        };
        let mut names: Vec<String> = Vec::new();
        for e in list(&path) {
            let n = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() {
                if folders && sv::is_dashboard_subfolder(&n) {
                    for f in list(&e.path().to_string_lossy()) {
                        let m = f.file_name().to_string_lossy().into_owned();
                        if m.ends_with(".sql") && f.path().is_file() {
                            names.push(format!("{n}/{m}"));
                        }
                    }
                }
            } else if n.ends_with(".sql") {
                names.push(n);
            }
        }
        names.sort();
        if names.is_empty() {
            eprintln!("no .sql dashboards in {path}");
            std::process::exit(2);
        }
        let scripts: Vec<(String, String)> = names
            .iter()
            .map(|n| {
                (
                    n.clone(),
                    read(&format!("{}/{n}", path.trim_end_matches('/'))),
                )
            })
            .collect();
        let extra = lint::folder_diags(&scripts);
        for (n, script) in &scripts {
            let mut d = lint_one(script, &Path::new(&path).join(n));
            d.extend(extra.iter().filter(|(f, _)| f == n).map(|(_, d)| d.clone()));
            // The exact id the running server's own loader would derive
            // for this file (review of #538 round 2: reuse
            // `dashboard_id_from_path`, not a hand-rolled ".sql" trim —
            // `str::trim_end_matches` repeats, `Path::file_stem` doesn't,
            // so they disagree on a name like "d.sql.sql"). `None`: the
            // server would skip this file outright (not even load it as
            // a dashboard), so there is no submit/state enablement to
            // report either way.
            let id = sv::dashboard_id(Path::new(n), &sv::parse_dashboard_meta("", script));
            if let (Some((submit_ok, state_ok)), Some(id)) = (&state_enablement, id) {
                d.extend(lint::state_enablement_diags(
                    script, &id, submit_ok, state_ok,
                ));
            }
            files.push((n.clone(), d));
        }
    } else {
        let script = read(&path);
        let mut d = lint_one(&script, Path::new(&path));
        // #1597: what the report compiler noticed (an arrow to no box, …)
        if crate::report::is_report_path(&path) {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            for w in crate::report::source_sql_warned(&path, &text).1 {
                let (code, message) = w.split_once(": ").unwrap_or(("report/warning", &w));
                d.push(lint::Diagnostic {
                    severity: lint::Severity::Warning,
                    stmt: 0,
                    code: REPORT_CODES
                        .iter()
                        .copied()
                        .find(|c| *c == code)
                        .unwrap_or("report/warning"),
                    message: message.to_string(),
                    sql: String::new(),
                });
            }
        }
        if let (Some((submit_ok, state_ok)), Some(id)) = (
            &state_enablement,
            sv::dashboard_id(Path::new(&path), &sv::parse_dashboard_meta("", &script)),
        ) {
            d.extend(lint::state_enablement_diags(
                &script, &id, submit_ok, state_ok,
            ));
        }
        files.push((path.clone(), d));
    }

    let all = || files.iter().flat_map(|(_, d)| d.iter());
    // --strict: a design/* advisory or a requires/* warning also fails the
    // exit code (for CI gating).
    let failed = !files.iter().all(|(_, d)| lint::passes(d, strict));
    let json = |diags: &[lint::Diagnostic]| -> String {
        let items: Vec<String> = diags
            .iter()
            .map(|d| {
                format!(
                    "{{\"severity\":{:?},\"stmt\":{},\"code\":{:?},\"message\":{:?},\"sql\":{:?}}}",
                    d.severity.label(),
                    d.stmt,
                    d.code,
                    d.message,
                    d.sql
                )
            })
            .collect();
        items.join(",")
    };
    if json_out {
        if folder {
            let per: Vec<String> = files
                .iter()
                .map(|(f, d)| format!("{{\"file\":{f:?},\"diagnostics\":[{}]}}", json(d)))
                .collect();
            println!("{{\"ok\":{},\"files\":[{}]}}", !failed, per.join(","));
        } else {
            println!(
                "{{\"ok\":{},\"diagnostics\":[{}]}}",
                !failed,
                json(&files[0].1)
            );
        }
    } else {
        for (f, diags) in &files {
            if folder {
                println!("== {f}: {}", lint::summary(diags));
            }
            for d in diags {
                println!(
                    "{}: [stmt {}] {} — {}\n    {}",
                    d.severity.label(),
                    d.stmt,
                    d.code,
                    d.message,
                    d.sql
                );
            }
        }
        let flat: Vec<lint::Diagnostic> = all().cloned().collect();
        println!("\n{}", lint::summary(&flat));
    }
    if failed {
        std::process::exit(1);
    }
}

/// `--check --policy`: compile the policy against `db` (as the locked server
/// does against its snapshot) and lint the script with it.
fn policy_diags(script: &str, db: &str, path: &str) -> Vec<lint::Diagnostic> {
    use crate::host::policy::{Enforcer, Policy};
    let fail = |message: String| {
        vec![lint::Diagnostic {
            severity: Severity::Error,
            stmt: 0,
            code: "policy/invalid",
            message,
            sql: String::new(),
        }]
    };
    let policy = match std::fs::read_to_string(path)
        .map_err(|e| format!("read {path}: {e}"))
        .and_then(|t| Policy::parse(&t))
    {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let mut duck = |sql: &str| -> Result<Vec<Vec<Option<String>>>, String> {
        Ok(run_query(Some(db), sql)?
            .into_iter()
            .map(|r| {
                r.into_values()
                    .map(|v| match v {
                        serde_json::Value::Null => None,
                        serde_json::Value::String(s) => Some(s),
                        other => Some(other.to_string()),
                    })
                    .collect()
            })
            .collect())
    };
    // The function list was reviewed against the supported DuckDBs; another
    // version parses (and lists macros) its own way.
    let mut out = Vec::new();
    if let Ok(v) = duck("SELECT version()::VARCHAR") {
        let v = v
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next().flatten())
            .unwrap_or_default();
        let supported = crate::host::duckdb_cli::supported_versions();
        if !supported.contains(&v.as_str()) {
            out.push(lint::Diagnostic {
                severity: Severity::Warning,
                stmt: 0,
                code: "policy/duckdb-version",
                message: format!(
                    "the duckdb CLI on PATH is {v}, the access policy is tested with {}: parse trees and the built-in macros can differ (the server checks again at start)",
                    supported.join(" and ")
                ),
                sql: String::new(),
            });
        }
    }
    let default_db = match duck("SELECT current_database()::VARCHAR") {
        Ok(r) => r
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next().flatten())
            .unwrap_or_default(),
        Err(e) => return fail(e),
    };
    match Enforcer::compile(&policy, &mut duck, &default_db) {
        Ok(enf) => out.extend(lint::check_policy(script, &enf, &mut duck)),
        Err(e) => out.extend(fail(e)),
    }
    out
}

// ------------------------------------------------------------- --site ---
// #417: turn a served folder (the one `anofox_serve_dashboards(dir, …)`
// would open) into a static site that runs in DuckDB-Wasm — no server, no
// patches by the publisher. Reuses the locked server's own rules
// (`host::serving::{read_only_statement, nav_picker_rows_to_options, …}`,
// `DashboardMeta::nav_json`) through the `duckdb` CLI (this binary has no
// embedded DuckDB), so a published site never accepts a folder, or shows a
// `nav_picker` option, the locked server itself would refuse.

/// A loaded dashboard, enough of `duckext::serve::Dash` for `--site`: no
/// `requires`/`tabs`/`info` (those drive live serving, not the static
/// export — the browser plans the script itself, as the builder does).
struct SiteDash {
    id: String,
    meta: sv::DashboardMeta,
    sql: String,
    /// `(is a setup statement, its SQL)` — [`sql::plan`]'s own split.
    stmts: Vec<(bool, String)>,
}

/// Load every `*.sql` of `dir`, sorted the same way the locked server does
/// (`-- @order`, then id — [`sv::DashboardMeta::order_key`]), so `site.json`'s
/// `dashboards` array is already in nav order.
fn load_site_dashboards(dir: &Path, folders: bool) -> Result<Vec<SiteDash>, String> {
    let mut out = Vec::new();
    for f in sv::dashboard_files(dir, folders)? {
        let stmts = sql::plan(&f.sql)
            .into_iter()
            .map(|p| (p.setup, p.sql.trim().to_string()))
            .collect();
        out.push(SiteDash {
            id: f.id,
            meta: f.meta,
            sql: f.sql,
            stmts,
        });
    }
    if out.is_empty() {
        return Err(format!("no .sql dashboards found in '{}'", dir.display()));
    }
    out.sort_by(|a, b| a.meta.order_key(&a.id).cmp(&b.meta.order_key(&b.id)));
    Ok(out)
}

/// `options.nav_picker` for `--site` — the same shape as
/// `LockedOptions.nav_picker` (`duckext/src/serve.rs`), parsed again here
/// because the full `LockedOptions` also carries live-serving-only state
/// (`auth`, `policy`, a `Conn`) this binary has no use for.
#[derive(Debug)]
struct SiteNavPicker {
    var: String,
    sql: String,
    label: Option<String>,
}

/// `--options locked.json` for `--site`: the subset of `anofox_serve_dashboards`'s
/// options that make sense for a site with no server behind it (no `auth`,
/// no `policy` — the plan's own parity point: every query the browser runs
/// is the author's, exactly as in the builder; see docs/secure-serving.md,
/// "Publish as a static site"). `--site` also accepts the locked server's
/// own `options` file unedited (#501): a server-only limit such as
/// `max_rows` is harmless here (it has no effect without a server) and ends
/// up in `ignored` instead of refusing the whole file.
#[derive(Default, Debug)]
struct SiteOptions {
    path_vars: Vec<String>,
    nav_picker: Option<SiteNavPicker>,
    app: Option<serde_json::Value>,
    home: Option<String>,
    theme: Option<String>,
    /// The same cap the locked server would apply to its own `GET
    /// /d/<id>/assets/<rest>` route (review of #554 N3) — `None` when
    /// unset, so `cmd_site` falls back to
    /// [`crate::image::DEFAULT_MAX_ASSET_BYTES`] exactly as
    /// `LockedOptions::parse`'s own default does.
    max_asset_bytes: Option<u64>,
    /// `folders` (#772): the subfolders' dashboards too, as on the server.
    folders: bool,
    /// `site_ask` (#941): Ask on the published pages through the operator's
    /// own same-origin, OpenAI-compatible endpoint.
    site_ask: Option<SiteAsk>,
    /// Server-only keys this file had, that `--site` skipped — named once
    /// on stderr by the caller ([`cmd_site`]), sorted for a stable message.
    ignored: Vec<String>,
}

/// `options.site_ask` (#941): `{"endpoint": "/api/llm", "model": "…"}`. The endpoint is a path on the site's own origin — the
/// operator's proxy, which holds the model key, checks the viewer and keeps
/// the budget; no key, token or other origin is ever accepted here, so none
/// can end up in the published files.
#[derive(Debug, Clone, PartialEq)]
struct SiteAsk {
    endpoint: String,
    model: String,
}

impl SiteAsk {
    fn parse(v: &serde_json::Value) -> Result<SiteAsk, String> {
        let m = v.as_object().ok_or(
            "options.site_ask must be an object like {\"endpoint\": \"/api/llm\", \"model\": \"…\"}",
        )?;
        if let Some(k) = m
            .keys()
            .find(|k| !matches!(k.as_str(), "endpoint" | "model"))
        {
            return Err(format!(
                "options.site_ask: unknown key '{k}' (endpoint, model) — a model key \
                 belongs on the endpoint's proxy, never in a published site"
            ));
        }
        let endpoint = m
            .get("endpoint")
            .and_then(|v| v.as_str())
            .filter(|e| site_path_ok(e))
            .ok_or(
                "options.site_ask.endpoint must be a path on the site's own origin, like \
                 \"/api/llm\" (letters, digits, - _ . / only; the proxy there answers \
                 POST <endpoint>/chat/completions)",
            )?
            .trim_end_matches('/')
            .to_string();
        let model_ok = |s: &str| {
            !s.is_empty()
                && s.len() <= 128
                && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c))
        };
        let model = m
            .get("model")
            .and_then(|v| v.as_str())
            .filter(|s| model_ok(s))
            .ok_or("options.site_ask.model must be a model id, like \"gemini-2.5-flash\"")?
            .to_string();
        Ok(SiteAsk { endpoint, model })
    }
}

/// A same-origin path for `site_ask.endpoint`: `/` then segments of
/// letters, digits, `-` `_` `.`, none of them `.` or `..`.
fn site_path_ok(p: &str) -> bool {
    let Some(rest) = p.strip_prefix('/') else {
        return false;
    };
    p.len() <= 200
        && !rest.trim_end_matches('/').is_empty()
        && rest.trim_end_matches('/').split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
}

fn parse_site_options(json: Option<&str>) -> Result<SiteOptions, String> {
    use crate::host::serve_options::{self, SiteOptionKind};
    let mut o = SiteOptions::default();
    let Some(json) = json.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(o);
    };
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("--options: bad JSON: {e}"))?;
    let m = v.as_object().ok_or("--options must be a JSON object")?;
    let valid_var = |v: &str| sv::valid_ident(v) && !crate::host::access::is_reserved_var(v);
    for (k, val) in m {
        match k.as_str() {
            "path_vars" => {
                let arr = val
                    .as_array()
                    .ok_or("options.path_vars must be a list of variable names")?;
                for v in arr {
                    let v = v
                        .as_str()
                        .filter(|v| valid_var(v))
                        .ok_or("options.path_vars: invalid variable name")?;
                    o.path_vars.push(v.to_string());
                }
            }
            "nav_picker" => {
                let m = val.as_object().ok_or(
                    "options.nav_picker must be an object like {\"var\": \"model\", \"sql\": \"SELECT …\", \"label\": \"Model\"}",
                )?;
                // Review of #556 (review-582 SF1): the locked server
                // accepts `"type": "dropdown"` on the singular
                // `nav_picker` (it's the default, explicit or not —
                // `parse_dropdown_nav_picker` in duckext/src/serve.rs).
                // `--site` used to reject that same key as "unknown",
                // so one options file would work on the server and fail
                // on the static export. Accept it here too, and give
                // `"type": "daterange"` the same clear "needs the locked
                // server" message `nav_pickers` already gets below,
                // instead of falling through to the generic unknown-key
                // error.
                match m.get("type").and_then(|v| v.as_str()) {
                    None | Some("dropdown") => {}
                    Some("daterange") => {
                        return Err(
                            "options.nav_picker: type \"daterange\" needs the locked server \
                             (anofox_serve_dashboards) — --site only supports a dropdown picker \
                             for now"
                                .into(),
                        );
                    }
                    Some(other) => {
                        return Err(format!(
                            "options.nav_picker.type: unknown '{other}' (dropdown; daterange \
                             needs the locked server)"
                        ));
                    }
                }
                if let Some(other) = m
                    .keys()
                    .find(|k| !matches!(k.as_str(), "type" | "var" | "sql" | "label"))
                {
                    return Err(format!(
                        "options.nav_picker: unknown key '{other}' (type, var, sql, label)"
                    ));
                }
                let var = m
                    .get("var")
                    .and_then(|v| v.as_str())
                    .filter(|v| valid_var(v))
                    .ok_or("options.nav_picker.var must be a variable name")?;
                let sql = m
                    .get("sql")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("options.nav_picker.sql must be a SELECT query")?;
                let label = match m.get("label") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(s))
                        if !s.trim().is_empty() && s.chars().count() <= 100 =>
                    {
                        Some(s.clone())
                    }
                    _ => {
                        return Err(
                            "options.nav_picker.label must be a short (<=100 character) string"
                                .into(),
                        )
                    }
                };
                o.nav_picker = Some(SiteNavPicker {
                    var: var.to_string(),
                    sql: sql.to_string(),
                    label,
                });
            }
            "app" => {
                if !val.is_object() {
                    return Err(
                        "options.app must be an object like {\"name\": \"…\", \"tagline\": \"…\", \"logo\": \"https://…\"}"
                            .into(),
                    );
                }
                let a = AppBrand::from_json(&val.to_string())
                    .map_err(|e| format!("options.app: {e}"))?;
                a.check().map_err(|e| format!("options.app: {e}"))?;
                o.app = Some(val.clone());
            }
            "home" => {
                let h = val
                    .as_str()
                    .map(str::trim)
                    .filter(|h| sv::valid_dashboard_id(h))
                    .ok_or("options.home must be a dashboard id (its file name without .sql)")?;
                o.home = Some(h.to_string());
            }
            "theme" => {
                let spec = match val {
                    serde_json::Value::String(t) => t.clone(),
                    serde_json::Value::Object(_) => val.to_string(),
                    _ => return Err("options.theme must be a theme name or a JSON object".into()),
                };
                theme::resolve(&spec).map_err(|e| format!("options.theme: {e}"))?;
                o.theme = Some(spec);
            }
            // Review of #554 N3: the same cap the locked server would
            // apply to its own asset route, not a fixed `--site`-only
            // value — clamped the same way `LockedOptions::parse`
            // (`duckext/src/serve.rs`) clamps it, its own 64 MiB ceiling.
            "site_ask" => o.site_ask = Some(SiteAsk::parse(val)?),
            "folders" => {
                o.folders = val
                    .as_bool()
                    .ok_or("options.folders must be true or false")?;
            }
            "max_asset_bytes" => {
                let n = val
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or("options.max_asset_bytes must be a positive integer (bytes)")?;
                o.max_asset_bytes = Some(n.min(64 << 20));
            }
            "auth" | "policy" => {
                let msg = format!(
                    "options: unknown key '{k}' for --site (path_vars, nav_picker, app, home, theme — \
                     auth/policy make no sense for a site with no server behind it)"
                );
                return Err(msg);
            }
            "nav_pickers" => {
                return Err(
                    "options.nav_pickers: --site only supports the singular nav_picker \
                     (one dropdown) for now; several pickers and the daterange type need \
                     the locked server (anofox_serve_dashboards)"
                        .into(),
                );
            }
            "state" => {
                return Err(
                    "options.state: a static site cannot store submissions (needs the \
                     dashboard server)"
                        .into(),
                );
            }
            other => match serve_options::lookup(other) {
                // A real `anofox_serve_dashboards` option with no effect on
                // a static site (row caps, timeouts, `data`, …): skip it,
                // `cmd_site` names it on stderr once below.
                Some(SiteOptionKind::ServerOnly) => o.ignored.push(other.to_string()),
                // `Site`/`Refused` keys are all matched by name above; a
                // lookup hit here would mean this match and
                // `SERVER_OPTION_KEYS` disagree — treat it like a typo
                // rather than silently accepting or refusing it.
                Some(SiteOptionKind::Site) | Some(SiteOptionKind::Refused) | None => {
                    return Err(format!(
                        "options: unknown key '{other}' for --site (not one of \
                         anofox_serve_dashboards's own options either: {})",
                        serve_options::all_keys_joined()
                    ))
                }
            },
        }
    }
    o.ignored.sort();
    if let Some(np) = &o.nav_picker {
        if !o.path_vars.iter().any(|p| p.eq_ignore_ascii_case(&np.var)) {
            return Err(format!(
                "options.nav_picker.var '{}' must be one of options.path_vars",
                np.var
            ));
        }
    }
    Ok(o)
}

/// [`run_query`], but as positional `VARCHAR` rows ([`policy::Duck`]) instead
/// of JSON objects — the same adaptation `policy_diags`'s own closure does
/// above.
fn duck_rows(db: Option<&str>, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
    Ok(run_query(db, sql)?
        .into_iter()
        .map(|r| {
            r.into_values()
                .map(|v| match v {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(s) => Some(s),
                    other => Some(other.to_string()),
                })
                .collect()
        })
        .collect())
}

/// Every dashboard statement of `dashboards` must run with a data folder
/// open, exactly as the locked server's `check_read_only` requires — a
/// published site must never accept a folder the server would refuse.
/// `json_serialize_sql` only parses (it needs no `anofox_data`), so no
/// prelude is needed here.
fn site_check_read_only(dashboards: &[SiteDash]) -> Result<(), String> {
    let mut duck = |sql: &str| duck_rows(None, sql);
    for d in dashboards {
        for (i, (setup, sql)) in d.stmts.iter().enumerate() {
            sv::read_only_statement(sql, *setup, &mut duck)
                .map_err(|e| format!("dashboard '{}' statement {i}: {e}", d.id))?;
        }
    }
    Ok(())
}

/// Run `np.sql` with `anofox_data` set to `data` (a local path or URL —
/// whatever the generated site's pages will also set it to) and turn its
/// rows into the picker's options, exactly as the locked server's
/// `build_nav_picker` does against its live connection.
fn site_build_nav_picker(
    np: &SiteNavPicker,
    data: Option<&str>,
) -> Result<Vec<(String, String)>, String> {
    let mut duck = |sql: &str| duck_rows(None, sql);
    sv::read_only_statement(&np.sql, false, &mut duck)
        .map_err(|e| format!("options.nav_picker.sql: {e}"))?;
    let prelude = match data {
        Some(d) => format!("SET VARIABLE anofox_data = '{}';\n", d.replace('\'', "''")),
        None => String::new(),
    };
    let wrapped = format!("{prelude}{}", sv::wrap_nav_picker_sql(&np.sql));
    let rows = duck_rows(None, &wrapped).map_err(|e| format!("options.nav_picker.sql: {e}"))?;
    sv::nav_picker_rows_to_options(&rows)
}

/// Copy `src` into `dst` (already created), recursively. Used for `--site`'s
/// `out/data/` (a copy of a local `--data <dir>`) and for an unpacked `--app`
/// web directory.
/// Copy `src` into `dst` (already created), recursively, refusing a symlink
/// anywhere inside `src`: `entry.file_type()` is the symlink's own type (it
/// doesn't follow the link), never the target's, so a symlink would
/// otherwise silently copy whatever it points at — `--site --data` publishes
/// `out/data/` on a public host, so a symlink into `~/.ssh`, `/etc`, or
/// another project would publish that too. The locked server has the same
/// rule in spirit (`too_broad` refuses the obvious footguns on `options.data`
/// itself; this is the per-file backstop a symlink *inside* an otherwise
/// fine folder needs). Refusing (not skipping) matches `too_broad`: a
/// folder this command can't safely publish whole is worse to publish
/// partially and silently than to refuse outright.
/// The files under `dir` (recursively), as `/`-joined paths below it with
/// their sizes, sorted; dot-files left out.
fn list_files(dir: &Path, prefix: &str, out: &mut Vec<(String, u64)>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let ft = entry.file_type()?;
        if ft.is_dir() {
            list_files(&entry.path(), &rel, out)?;
        } else if ft.is_file() {
            out.push((rel, entry.metadata()?.len()));
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            return Err(std::io::Error::other(format!(
                "'{}' is a symlink — refusing to publish it (it may point outside this folder)",
                entry.path().display()
            )));
        }
        let to = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

/// `--site`'s own `assets/` pre-publish check (#514 PR B): recurse `dir`,
/// refusing (not skipping) a symlink anywhere inside it, a file whose
/// extension isn't one of [`crate::image::ASSET_EXTENSIONS`],
/// or one over `max` bytes. `copy_dir_recursive`'s own symlink refusal
/// (below) still applies to the actual copy — this is the belt to that
/// braces, and the only thing enforcing the extension/size rule at all
/// (`copy_dir_recursive` is also used for plain `--data`, which has no such
/// rule).
use crate::svg_safe::svg_active_reason;

/// `--site`'s own `assets/` pre-publish pass (#514 PR B; review of #554
/// items 1/2): recurse `root`'s `rel` subdirectory (`rel` starts `""`),
/// writing each validated file to `out/rel/name`. A dot-leading entry
/// (`.secret.png`, `.DS_Store`, a stray `.git/`, …) is skipped — not
/// copied, not a publish failure, the same as `read_asset`'s own
/// `outside-folder` refusal for a hidden segment, which [`read_asset`]
/// would otherwise report for it below. Every other file goes through
/// [`crate::image::read_asset`] — the exact extension
/// allow-list, containment and real magic-byte MIME check the locked
/// server applies per request — so "what the server would serve" and
/// "what the site publishes" can't drift apart; a non-image renamed to an
/// allowed extension fails the whole publish, same as a symlink. An SVG
/// that passes `read_asset` is additionally checked by
/// [`svg_active_reason`], since a published site has no server to send the
/// locked route's own sandboxing CSP header.
fn publish_assets(root: &Path, rel: &str, out: &Path, max: u64) -> Result<(), String> {
    let dir = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("read {}: {e}", dir.display()))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        let ft = entry
            .file_type()
            .map_err(|e| format!("stat {}: {e}", entry.path().display()))?;
        let child_rel = if rel.is_empty() {
            name_str.into_owned()
        } else {
            format!("{rel}/{name_str}")
        };
        if ft.is_symlink() {
            return Err(format!(
                "'{}' is a symlink — refusing to publish it (it may point outside assets/)",
                entry.path().display()
            ));
        }
        if ft.is_dir() {
            publish_assets(root, &child_rel, out, max)?;
            continue;
        }
        let (mime, bytes) =
            crate::image::read_asset(root, &child_rel, max).map_err(|reason| {
                format!(
                    "'{}': refused ({reason}) — assets/ only publishes files the locked server itself would serve",
                    entry.path().display()
                )
            })?;
        if mime == "image/svg+xml" {
            if let Some(why) = svg_active_reason(&bytes) {
                return Err(format!(
                    "'{}' {why} — refusing to publish an active SVG to a static site with no CSP/sandbox header to neutralise it (docs/secure-serving.md)",
                    entry.path().display()
                ));
            }
        }
        let dst = out.join(&child_rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        std::fs::write(&dst, &bytes).map_err(|e| format!("write {}: {e}", dst.display()))?;
    }
    Ok(())
}

/// Is `s` a `--data` URL (as opposed to a local directory)?
fn is_data_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// Removes an extracted `--app` tarball's temp directory when dropped. Only
/// covers `cmd_site`'s normal-completion path: every error here still exits
/// through `fail()` (`std::process::exit`), which — like every other
/// `std::process::exit` in this file — skips destructors, so an early
/// failure after extraction can still leave the temp directory behind. A
/// hygiene gap, not a security one (it holds a copy of the public `--app`
/// web build, nothing secret, and the OS reclaims `/tmp` eventually); a
/// full fix would mean reworking `cmd_site`'s whole `fail()`-exits-
/// immediately error style, out of scope here.
struct AppExtractGuard(Option<PathBuf>);
impl Drop for AppExtractGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

/// `--app <dir|tarball>`: a directory already (no guard — nothing of ours to
/// clean up), or a `.tar.gz`/`.tgz` release asset unpacked (via the `tar` on
/// PATH — no tar/gzip crate: the core stays dependency-light) into a fresh
/// temp directory, removed by the returned [`AppExtractGuard`] once the
/// caller is done with it.
fn resolve_app_dir(app: &Path) -> Result<(PathBuf, AppExtractGuard), String> {
    let is_archive = matches!(
        app.extension().and_then(|e| e.to_str()),
        Some("gz") | Some("tgz")
    );
    if !is_archive {
        if !app.is_dir() {
            return Err(format!("--app '{}' is not a directory", app.display()));
        }
        return Ok((app.to_path_buf(), AppExtractGuard(None)));
    }
    let tmp = std::env::temp_dir().join(format!(
        "anofox-site-app-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("mkdir {}: {e}", tmp.display()))?;
    let guard = AppExtractGuard(Some(tmp.clone()));
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(app)
        .arg("-C")
        .arg(&tmp)
        .status()
        .map_err(|e| format!("run tar: {e}"))?;
    if !status.success() {
        return Err(format!("tar -xzf {}: failed", app.display()));
    }
    // The app files may sit right at the tarball's root, under a `web/`
    // folder, or (the actual `anofox-visualization-web-<tag>.tar.gz` release
    // asset, scripts/release/build-web.sh) under its own
    // `anofox-visualization-web-<tag>/` folder, as every other release
    // tarball is wrapped (so unpacking it never scatters files into the
    // current directory) — so: already rooted at the app files (has its own
    // index.html), else `web/`, else the only directory the archive has.
    if tmp.join("index.html").is_file() {
        return Ok((tmp, guard));
    }
    let web = tmp.join("web");
    if web.is_dir() {
        return Ok((web, guard));
    }
    let mut dirs = std::fs::read_dir(&tmp)
        .map_err(|e| format!("read {}: {e}", tmp.display()))?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false));
    match (dirs.next(), dirs.next()) {
        (Some(only), None) => Ok((only.path(), guard)),
        _ => Err(format!(
            "--app '{}': unpacked but no index.html found (not an anofox-visualization-web-<tag>.tar.gz?)",
            app.display()
        )),
    }
}

/// `dashboard --site <folder> <out-dir> [--data <dir|url>] [--options locked.json] [--app <web dir|tarball>]`
fn cmd_site(args: &[String]) {
    let mut folder: Option<String> = None;
    let mut out: Option<String> = None;
    let mut data: Option<String> = None;
    let mut options: Option<String> = None;
    let mut app: Option<String> = None;
    let mut basemap: Option<String> = None;
    let mut positional = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data" => data = it.next().cloned(),
            "--basemap" => basemap = it.next().cloned(),
            "--options" => options = it.next().cloned(),
            "--app" => app = it.next().cloned(),
            _ if !a.starts_with("--") => positional.push(a.clone()),
            _ => {
                eprintln!("--site: unknown flag '{a}'");
                std::process::exit(2);
            }
        }
    }
    if positional.len() == 1 {
        folder = positional.first().cloned();
    } else if positional.len() >= 2 {
        folder = positional.first().cloned();
        out = positional.get(1).cloned();
    }
    let (Some(folder), Some(out)) = (folder, out) else {
        eprintln!(
            "usage: dashboard --site <folder> <out-dir> [--data <dir|url>] \
             [--options locked.json] [--app <web dir|tarball>] [--basemap <json|file>]"
        );
        std::process::exit(2);
    };
    let folder = Path::new(&folder);
    let out = Path::new(&out);
    let fail = |msg: String| -> ! {
        eprintln!("--site: {msg}");
        std::process::exit(1);
    };

    // 1. The folder, as the locked server would open it: the dashboards
    //    load and parse, every statement is read-only ([`site_check_read_only`]),
    //    and `--check`'s own lint (broken/empty panels, header issues) passes.
    let options_json = options.as_deref().map(|p| {
        std::fs::read_to_string(p).unwrap_or_else(|e| fail(format!("--options '{p}': {e}")))
    });
    let opts = parse_site_options(options_json.as_deref()).unwrap_or_else(|e| fail(e));
    let dashboards = load_site_dashboards(folder, opts.folders).unwrap_or_else(|e| fail(e));
    if !opts.ignored.is_empty() {
        // #501: a locked server's own `options` file handed to `--site`
        // unedited carries server-only limits that have no effect here —
        // named once so a typo'd key doesn't silently vanish unnoticed.
        eprintln!("--options: ignored for --site: {}", opts.ignored.join(", "));
    }

    let data_value: Option<String> = match &data {
        Some(d) if is_data_url(d) => Some(d.trim_end_matches('/').to_string()),
        Some(d) => {
            let abs =
                std::fs::canonicalize(d).unwrap_or_else(|e| fail(format!("--data '{d}': {e}")));
            if !abs.is_dir() {
                fail(format!("--data '{d}' is not a directory"));
            }
            // S1 (PR #429 review): a published site copies this folder onto
            // a public host — refusing a too-broad one here is the same
            // rule `options.data` enforces on a locked server
            // (`LockedOptions::parse`), shared via `sv::too_broad`.
            if let Some(why) = sv::too_broad(&abs) {
                fail(format!(
                    "--data '{d}': refusing '{}': {why} — point it at the folder that holds the data only",
                    abs.display()
                ));
            }
            // #655: --data lands in `<out>/data/`, next to the built-in
            // boundary layers (`<out>/data/boundaries/`).
            if abs.join("boundaries").exists() {
                fail(format!(
                    "--data '{d}': a top-level 'boundaries' entry would collide with the built-in \
                     boundary layers this command publishes at '<out>/data/boundaries/' — rename it \
                     or move it under a subfolder"
                ));
            }
            Some(abs.to_string_lossy().into_owned())
        }
        None => None,
    };
    if !opts.path_vars.is_empty() && data_value.is_none() {
        fail("options.path_vars needs --data".into());
    }

    if let Err(e) = site_check_read_only(&dashboards) {
        fail(format!(
            "{e}\n(the locked server would refuse this folder too — fix the dashboard or drop --data)"
        ));
    }

    let mut diags_failed = false;
    {
        let names: Vec<String> = dashboards.iter().map(|d| format!("{}.sql", d.id)).collect();
        let scripts: Vec<(String, String)> = dashboards
            .iter()
            .map(|d| (format!("{}.sql", d.id), d.sql.clone()))
            .collect();
        let data_set = data_value
            .as_ref()
            .map(|d| format!("SET VARIABLE anofox_data = '{}';\n", d.replace('\'', "''")))
            .unwrap_or_default();
        let extra = lint::folder_diags(&scripts);
        // #514 PR B: `--site`'s own pre-publish lint gets the folder, so
        // `image/missing-file` runs here too.
        let image_root = crate::image::canonical_assets_dir(folder);
        for (i, d) in dashboards.iter().enumerate() {
            // #435: one persistent session per dashboard, not a fresh
            // process per statement replaying everything run so far.
            let mut session =
                crate::host::duckdb_cli::SessionRunner::spawn(None).unwrap_or_else(|e| fail(e));
            if !data_set.is_empty() {
                let _ = session.run(&data_set);
            }
            let mut diags = lint::check_opts(
                &d.sql,
                |sql| session.run(sql),
                lint::LintOptions {
                    design: false,
                    stateful_session: true,
                    image_root: image_root.clone(),
                    digest: false,
                },
            );
            diags.extend(
                extra
                    .iter()
                    .filter(|(f, _)| f == &names[i])
                    .map(|(_, d)| d.clone()),
            );
            if !lint::passes(&diags, false) {
                diags_failed = true;
                for diag in &diags {
                    if diag.severity == Severity::Error {
                        eprintln!(
                            "--site: {}.sql [stmt {}] {} — {}",
                            d.id, diag.stmt, diag.code, diag.message
                        );
                    }
                }
            }
        }
    }
    if diags_failed {
        fail("one or more dashboards fail --check — fix them first (dashboard --check <folder> for details)".into());
    }

    // 2. The nav_picker's options, computed now (never from a viewer, never
    //    per-request — the exact rule `build_nav_picker` runs against a live
    //    connection, here against the `duckdb` CLI).
    let nav_picker_options = opts
        .nav_picker
        .as_ref()
        .map(|np| site_build_nav_picker(np, data_value.as_deref()).unwrap_or_else(|e| fail(e)));

    // 3. The app bundle (`--app`, else next to this binary). `_app_guard`
    // removes a tarball's extracted temp directory once it drops at the end
    // of this function (A3, PR #429 review) — see its own doc comment for
    // what it doesn't cover.
    let (app_src, _app_guard) = match app {
        Some(a) => resolve_app_dir(Path::new(&a)).unwrap_or_else(|e| fail(e)),
        None => {
            let exe = std::env::current_exe().unwrap_or_else(|e| fail(format!("current_exe: {e}")));
            let next_to = exe.parent().map(|p| p.join("web"));
            match next_to.filter(|p| p.is_dir()) {
                Some(p) => (p, AppExtractGuard(None)),
                None => fail(
                    "no --app given and no 'web' folder next to this binary — pass --app <web dir|tarball> \
                     (the anofox-visualization-web-<tag>.tar.gz release asset, unpacked or not)"
                        .into(),
                ),
            }
        }
    };
    let index_html = std::fs::read_to_string(app_src.join("index.html"))
        .unwrap_or_else(|e| fail(format!("--app: read index.html: {e}")));
    // The exact markers `page()` (below) rewrites: refuse rather than quietly
    // publish a page with no CSP meta, no published-mode body class, or
    // (`import.meta.url`-relative app.js/theme-base.css aside) broken asset
    // paths on an `--app` from a web build this generator doesn't recognize.
    for marker in [
        "<meta http-equiv=\"Content-Security-Policy\" content=\"object-src 'none'; base-uri 'none'\">",
        "<head>",
        "<body class=\"mode-view\">",
        "href=\"theme-base.css\"",
        "src=\"./app.js\"",
    ] {
        if !index_html.contains(marker) {
            fail(format!(
                "--app: index.html doesn't look like an anofox-visualization web build (missing {marker:?}) — \
                 pass a matching anofox-visualization-web-<tag> release asset"
            ));
        }
    }

    // 4. Write the output tree. The app's own bundled builder content
    // (`data/`, `examples/`, `m5_monthly.parquet` — the in-browser "Examples"
    // library's sample dashboards/data, never read in published mode) is
    // skipped: a published site never needs it, and `data/` would otherwise
    // collide with this command's own `out/data/` (the site's `--data`).
    // The one exception, `data/boundaries/`, is copied below (#655).
    const APP_SKIP: [&str; 3] = ["data", "examples", "m5_monthly.parquet"];
    std::fs::create_dir_all(out).unwrap_or_else(|e| fail(format!("mkdir {}: {e}", out.display())));
    for entry in std::fs::read_dir(&app_src)
        .unwrap_or_else(|e| fail(format!("read {}: {e}", app_src.display())))
    {
        let entry = entry.unwrap_or_else(|e| fail(format!("read {}: {e}", app_src.display())));
        let name = entry.file_name();
        if APP_SKIP
            .iter()
            .any(|s| std::ffi::OsStr::new(s) == name.as_os_str())
        {
            continue;
        }
        let to = out.join(&name);
        let ft = entry
            .file_type()
            .unwrap_or_else(|e| fail(format!("stat {}: {e}", entry.path().display())));
        // S1: the same symlink refusal as copy_dir_recursive's own, for a
        // symlink sitting right at --app's top level (copy_dir_recursive
        // only ever sees one *inside* a subdirectory).
        if ft.is_symlink() {
            fail(format!(
                "'{}' is a symlink — refusing to publish it (it may point outside --app)",
                entry.path().display()
            ));
        } else if ft.is_dir() {
            copy_dir_recursive(&entry.path(), &to)
                .unwrap_or_else(|e| fail(format!("copy app files: {e}")));
        } else {
            std::fs::copy(entry.path(), &to)
                .unwrap_or_else(|e| fail(format!("copy app files: {e}")));
        }
    }
    let dash_dir = out.join("dashboards");
    std::fs::create_dir_all(&dash_dir)
        .unwrap_or_else(|e| fail(format!("mkdir {}: {e}", dash_dir.display())));
    for d in &dashboards {
        std::fs::write(dash_dir.join(format!("{}.sql", d.id)), &d.sql)
            .unwrap_or_else(|e| fail(format!("write dashboards/{}.sql: {e}", d.id)));
    }

    // #514 PR B: `<folder>/assets/` → `<out>/assets/`, if it's there — the
    // locked server's own `/d/<id>/assets/<rest>` route, and the CLI's own
    // relative-image inlining, both resolve against this same subfolder
    // (decision 5). A published site serves whatever lands here to the
    // world with no login and no server to set any headers at request
    // time, so `publish_assets` is stricter than `copy_dir_recursive`'s
    // own symlink-only refusal: a non-image extension, an oversized file,
    // a renamed non-image (checked by its real magic bytes, not just its
    // extension — review of #554 item 2), or an "active" SVG (item 1)
    // fails the whole publish too, not just that one file. A dot-leading
    // entry is silently skipped, not published and not a failure (`.git`,
    // `.DS_Store`, …).
    let assets_src = folder.join("assets");
    if crate::image::assets_dir_is_symlink(folder) {
        fail(format!(
            "'{}' is a symlink — refusing to publish it (it may point outside the dashboards folder)",
            assets_src.display()
        ));
    }
    if let Some(assets_root) = crate::image::canonical_assets_dir(folder) {
        // Review of #554 N3: `opts.max_asset_bytes` (from `--options`,
        // when set) rather than always the default — a site built from
        // the same options file a locked server runs with must not
        // refuse a file that server was configured to serve.
        publish_assets(
            &assets_root,
            "",
            &out.join("assets"),
            opts.max_asset_bytes
                .unwrap_or(crate::image::DEFAULT_MAX_ASSET_BYTES),
        )
        .unwrap_or_else(|e| fail(format!("assets/: {e}")));
    }

    // #830: the copied files are listed in site.json (`dataFiles`), so the
    // page can fetch each one once and keep it in memory instead of
    // re-reading it over HTTP for every panel (a view over read_parquet).
    let mut data_files: Vec<(String, u64)> = Vec::new();
    let site_data = match (&data, &data_value) {
        (Some(d), Some(v)) if is_data_url(d) => Some(v.clone()),
        (Some(_), Some(_)) => {
            let data_out = out.join("data");
            let src = Path::new(data.as_deref().unwrap());
            copy_dir_recursive(src, &data_out)
                .unwrap_or_else(|e| fail(format!("copy --data: {e}")));
            list_files(&data_out, "", &mut data_files)
                .unwrap_or_else(|e| fail(format!("list --data: {e}")));
            Some("data".to_string())
        }
        _ => None,
    };

    // #655: the built-in boundary layers (all of them: which ones a map
    // needs depends on its data). `ensureBoundaries` (web/app.js) fetches
    // `data/boundaries/<layer>.csv` relative to app.js, i.e. the out root.
    let boundaries_src = app_src.join("data").join("boundaries");
    if boundaries_src.is_dir() {
        copy_dir_recursive(&boundaries_src, &out.join("data").join("boundaries"))
            .unwrap_or_else(|e| fail(format!("copy boundaries: {e}")));
    } else {
        eprintln!(
            "--site: warning: '{}' has no data/boundaries — ::REGION / named ::BASEMAP maps won't draw on this site",
            app_src.display()
        );
    }

    // #946: `--basemap`: the tiles the pages' ::MAPTILES maps draw, fetched
    // now and written into the site — the page reads them from there, never
    // from the tile source (T6, docs/security/basemap-760-review.md).
    let site_basemap = basemap.as_deref().map(|b| {
        site_write_tiles(b, &dashboards, data_value.as_deref(), out).unwrap_or_else(|e| fail(e))
    });

    let nav: Vec<serde_json::Value> = dashboards.iter().map(|d| d.meta.nav_json(&d.id)).collect();
    let mut site_json = serde_json::json!({
        "dashboards": nav,
    });
    if let Some(b) = site_basemap {
        site_json["basemap"] = b;
    }
    // #941: Ask through the operator's endpoint, on the dashboards whose
    // header says `-- @ask on` (as the locked server: both must agree)
    if let Some(a) = &opts.site_ask {
        let on: Vec<&str> = dashboards
            .iter()
            .filter(|d| crate::sql::ask::header_on(&d.sql))
            .map(|d| d.id.as_str())
            .collect();
        if on.is_empty() {
            eprintln!(
                "--site: options.site_ask is set but no dashboard has `-- @ask on` in its header — Ask stays off"
            );
        }
        site_json["ask"] = serde_json::json!({
            "endpoint": a.endpoint,
            "model": a.model,
            "dashboards": on,
        });
    }
    if !opts.path_vars.is_empty() {
        site_json["pathVars"] = serde_json::json!(opts.path_vars);
    }
    if let (Some(np), Some(options)) = (&opts.nav_picker, &nav_picker_options) {
        site_json["navPicker"] = serde_json::json!({
            "var": np.var,
            "label": np.label,
            "options": options.iter().map(|(v, l)| serde_json::json!({"value": v, "label": l})).collect::<Vec<_>>(),
        });
    }
    if let Some(app) = &opts.app {
        site_json["app"] = app.clone();
    }
    if let Some(theme) = &opts.theme {
        site_json["theme"] = serde_json::json!(theme);
    }
    if let Some(home) = &opts.home {
        site_json["home"] = serde_json::json!(home);
    }
    if let Some(d) = &site_data {
        site_json["data"] = serde_json::json!(d);
    }
    if !data_files.is_empty() {
        site_json["dataFiles"] = serde_json::json!(data_files
            .iter()
            .map(|(p, b)| serde_json::json!({"path": p, "bytes": b}))
            .collect::<Vec<_>>());
    }
    std::fs::write(
        out.join("site.json"),
        serde_json::to_string(&site_json).unwrap_or_else(|e| fail(format!("site.json: {e}"))),
    )
    .unwrap_or_else(|e| fail(format!("write site.json: {e}")));

    // 5. index.html (the home page, below) + one launcher per dashboard
    //    (`d/<id>/index.html`): a GitHub-Pages-friendly real file per
    //    dashboard id, so a refresh, a shared link and back/forward all
    //    land on a page that can bootstrap itself (there are no server
    //    rewrites on static hosting).
    let data_origin = data_value
        .as_deref()
        .filter(|d| is_data_url(d))
        .and_then(|d| {
            let rest = d
                .strip_prefix("https://")
                .or_else(|| d.strip_prefix("http://"))?;
            let host = rest.split('/').next()?;
            Some(format!("{}://{}", d.split("://").next()?, host))
        });
    let page = |dash_id: &str, rel: &str| -> String {
        let csp = site_csp(data_origin.as_deref());
        let html = index_html
            .replacen(
                "<meta http-equiv=\"Content-Security-Policy\" content=\"object-src 'none'; base-uri 'none'\">",
                &format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">"),
                1,
            )
            .replacen(
                "<head>",
                // "site.json" always — `sitePrepare()` (web/app.js) resolves it
                // against `import.meta.url` (app.js's own, fixed location: every
                // page loads the same app.js, co-located with site.json), never
                // against this page's own URL, so it must NOT carry `rel`'s
                // document-relative "../../" (a launcher is two directories
                // deeper than the page that serves app.js — only the asset
                // hrefs below need that prefix).
                &format!(
                    "<head>\n<meta name=\"anofox-site\" content=\"site.json\">\n<meta name=\"anofox-dash\" content=\"{}\">",
                    sv::html_escape_attr_roundtrip(dash_id)
                ),
                1,
            )
            .replacen(
                "<body class=\"mode-view\">",
                "<body class=\"mode-view embed published\">",
                1,
            );
        if rel.is_empty() {
            html
        } else {
            html.replace(
                "href=\"theme-base.css\"",
                &format!("href=\"{rel}theme-base.css\""),
            )
            .replace("src=\"./app.js\"", &format!("src=\"{rel}app.js\""))
        }
    };
    for d in &dashboards {
        let launcher_dir = out.join("d").join(&d.id);
        std::fs::create_dir_all(&launcher_dir)
            .unwrap_or_else(|e| fail(format!("mkdir {}: {e}", launcher_dir.display())));
        std::fs::write(launcher_dir.join("index.html"), page(&d.id, "../../"))
            .unwrap_or_else(|e| fail(format!("write d/{}/index.html: {e}", d.id)));
    }
    // A2 (PR #429 review): `/` matches the locked server exactly — straight
    // to `options.home` (a launcher page here; the server's own 302) when
    // it's set, else the same card-grid landing page every dashboard count
    // gets there too (`page::landing`, reused verbatim: the same markup,
    // the same CSS, so there is nothing of its own for this command to keep
    // in sync).
    let valid_home = opts
        .home
        .as_deref()
        .filter(|h| dashboards.iter().any(|d| &d.id == h));
    let index_body = match valid_home {
        Some(h) => page(h, ""),
        None => {
            let theme_set =
                theme::resolve(opts.theme.as_deref().unwrap_or("")).unwrap_or_else(|e| {
                    fail(format!("options.theme: {e}")) // already validated in parse_site_options; defensive
                });
            let items = dashboards
                .iter()
                .map(|d| page::LandingItem {
                    href: format!("d/{}/", d.id),
                    meta: &d.meta,
                    updated: sv::file_date(&folder.join(format!("{}.sql", d.id))),
                })
                .collect();
            let app = opts.app.as_ref().map(|v| {
                AppBrand::from_json(&v.to_string())
                    .unwrap_or_else(|e| fail(format!("options.app: {e}")))
            });
            let html = page::landing(&page::Landing {
                theme: &theme_set,
                app: app.as_ref(),
                items,
            });
            site_landing_csp(&html)
        }
    };
    std::fs::write(out.join("index.html"), index_body)
        .unwrap_or_else(|e| fail(format!("write index.html: {e}")));

    eprintln!(
        "wrote {} ({} dashboard{}) — serve it under any web root, the files are all relative",
        out.display(),
        dashboards.len(),
        if dashboards.len() == 1 { "" } else { "s" }
    );
}

/// The published site's `<meta http-equiv="Content-Security-Policy">`: the
/// locked server's own header ([`sv::page_csp`]) minus `frame-ancestors` (a
/// `<meta>` can't carry it — GitHub Pages sets no response headers at all),
/// minus the per-response nonce (a static site's pages carry no inline
/// `<script>`: `script-src 'self'` covers `app.js`, the one script every
/// page loads), plus [`CDN_APACHE_ARROW`]/[`CDN_TSLIB`]/[`CDN_FLATBUFFERS`]
/// (needed only because a published site, unlike a locked server, runs
/// every query locally — see their own doc comment). `data_origin`: a
/// remote `--data` URL's own origin, added to `connect-src` — the plan's
/// own rule, "no request to hosts other than its own origin and the data
/// URL".
fn site_csp(data_origin: Option<&str>) -> String {
    format!(
        "default-src 'none'; script-src 'self' 'wasm-unsafe-eval' {} {} {} {} {}; \
         worker-src blob:; connect-src 'self' {} {} {} {} {} {} {}; img-src 'self' data: blob: https:; \
         style-src 'self' 'unsafe-inline' https://fonts.googleapis.com {}; \
         font-src 'self' data: https://fonts.gstatic.com {}; manifest-src 'self'; media-src 'none'; \
         object-src 'none'; frame-src 'none'; base-uri 'self'; form-action 'self'",
        sv::CDN_DUCKDB_WASM,
        sv::CDN_KATEX,
        CDN_APACHE_ARROW,
        CDN_TSLIB,
        CDN_FLATBUFFERS,
        sv::CDN_DUCKDB_WASM,
        CDN_APACHE_ARROW,
        CDN_TSLIB,
        CDN_FLATBUFFERS,
        sv::DUCKDB_EXT,
        sv::USGS,
        data_origin.unwrap_or(""),
        sv::CDN_KATEX,
        sv::CDN_KATEX,
    )
}

/// `page::landing`'s own output (`html`) with a `<meta
/// http-equiv="Content-Security-Policy">` injected (A2, PR #429 review) —
/// much tighter than [`site_csp`]: this page runs no DuckDB-Wasm and makes
/// no `fetch` at all (every dashboard link is a real navigation to its own
/// launcher), so none of `site_csp`'s jsdelivr/`connect-src`/`wasm-unsafe-
/// eval` entries apply. The one loosening: `script-src 'unsafe-inline'`,
/// for `page::landing`'s own fixed `LANDING_SCRIPT` (9+ dashboards only —
/// the search/filter box), which is first-party, author-independent
/// content, never user data (every `::nav`/`::title`/description/tag/owner
/// `page::landing` prints is HTML-escaped, not inlined into script). A hash
/// source (`'sha256-…'`) would be tighter still and needs no
/// `'unsafe-inline'` at all, but the core crate has no sha2/base64-general-
/// purpose dependency to compute one with — the core crate stays
/// dependency-light by design (see Cargo.toml's own comments).
fn site_landing_csp(html: &str) -> String {
    let csp = "default-src 'none'; script-src 'self' 'unsafe-inline'; \
         style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: https:; font-src 'self' data: https://fonts.gstatic.com; \
         manifest-src 'self'; media-src 'none'; object-src 'none'; frame-src 'none'; \
         base-uri 'self'; form-action 'self'";
    html.replacen(
        "<head>",
        &format!("<head><meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">"),
        1,
    )
}

/// `dashboard state export|erase` (#517 S5, plan §1 "Operator access", §10
/// D7): batch, offline tooling against an `options.state` store file. The
/// live server only ever appends — retention/erasure for a data-subject
/// request is deliberately left to the operator, with this CLI as the
/// supported way to do it. Both subcommands open the store's `flock`, the
/// exact same one a server takes at start-up, so either one refuses outright
/// — never silently races a running server's own appends — while the file
/// is still open elsewhere. `export` and a dry-run `erase` take it
/// [`crate::host::state::Store::open_read_only`] (review of
/// #555's should-fix: a read must never mutate the file it's reading — no
/// torn-tail truncation, no permission tightening, no header write into an
/// empty file); only an applied `erase --yes` opens for write.
fn cmd_state(args: &[String]) {
    const USAGE: &str = "usage:\n  \
        dashboard state export <state.jsonl> [--user U] [--format jsonl|csv] [--out FILE] [--force]\n  \
        dashboard state erase --user U <state.jsonl> [--yes] [--audit stderr|FILE]";
    match args.first().map(String::as_str) {
        Some("export") => cmd_state_export(&args[1..]),
        Some("erase") => cmd_state_erase(&args[1..]),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

/// Open an existing store file for CLI use. Never the auto-create
/// [`crate::host::state::Store::open`] itself does for a
/// server at start-up — right there (a fresh server's first run), wrong
/// here (an operator who mistyped a path would get a silently-created,
/// empty store instead of a clear error). Never the server's own
/// `max_mb` either — this tool doesn't have it and isn't re-enforcing a
/// live cap, only reading or rewriting a file already on disk — so the
/// cap passed here is generous enough that an operator's own existing
/// file is never spuriously refused by it. `read_only` picks
/// [`crate::host::state::Store::open_read_only`] (a shared
/// `flock`, no mutation of the file at all) over the writable
/// [`crate::host::state::Store::open`] (an exclusive
/// `flock`) — see [`cmd_state`].
///
/// Returns the refusal as an `Err` instead of printing and exiting itself
/// (review of #559, nit: `erase --yes`'s own open — the lock held by a
/// running server, a bad path — used to exit here with no audit line at
/// all, even though a refused *applied* erase is exactly the kind of
/// attempt its audit trail exists to record). `export` and a dry-run
/// `erase` aren't audited either way, so they still just print `{e}` and
/// exit; only `cmd_state_erase`'s applied path needs to tell this `Err`
/// apart from one further down the same `--yes` run.
fn cmd_state_open(path: &str, read_only: bool) -> Result<crate::host::state::Store, String> {
    let p = std::path::Path::new(path);
    match std::fs::metadata(p) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(format!("{path}: not a regular file")),
        Err(e) => return Err(format!("{path}: {e}")),
    }
    let abs = std::fs::canonicalize(p).map_err(|e| format!("{path}: {e}"))?;
    const CLI_MAX_MB: u64 = 1 << 20; // 1 TiB — effectively unlimited for this tool.
                                     // Any kind the header names: a state file, a change log, a views file (#913).
    crate::host::state::Store::open_existing(&abs, CLI_MAX_MB, read_only)
        .map_err(|e| format!("{path}: {e}"))
}

/// `dashboard state export <state.jsonl> [--user U] [--format jsonl|csv] [--out FILE] [--force]`.
/// Opened read-only (review of #555's should-fix): an export must never
/// mutate the store it's reading, and a live server's exclusive `flock`
/// still refuses this while it's running (a shared lock still conflicts
/// with an exclusive one).
fn cmd_state_export(args: &[String]) {
    let mut user: Option<String> = None;
    let mut format = "jsonl".to_string();
    let mut out: Option<String> = None;
    let mut force = false;
    let mut path: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--user" => user = it.next().cloned(),
            "--format" => format = it.next().cloned().unwrap_or(format),
            "--out" => out = it.next().cloned(),
            "--force" => force = true,
            _ if !a.starts_with("--") && path.is_none() => path = Some(a.clone()),
            _ => {
                eprintln!("state export: unknown argument '{a}'");
                std::process::exit(2);
            }
        }
    }
    let Some(path) = path else {
        eprintln!(
            "usage: dashboard state export <state.jsonl> [--user U] [--format jsonl|csv] [--out FILE] [--force]"
        );
        std::process::exit(2);
    };
    if format != "jsonl" && format != "csv" {
        eprintln!("state export: --format must be 'jsonl' or 'csv', got '{format}'");
        std::process::exit(2);
    }
    // Review of #555, nit: an empty `--user` is never a meaningful filter
    // (the store never records an empty `claims.user` — `append` refuses
    // it) and silently exporting/matching nothing is more likely a typo
    // (a dropped argument, an empty shell variable) than an intentional
    // request — refuse it rather than guess.
    if user.as_deref() == Some("") {
        eprintln!("state export: --user must not be empty");
        std::process::exit(2);
    }
    let store = cmd_state_open(&path, true).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let rows = match &user {
        Some(u) => store.rows_for_user(u),
        None => store.all_rows(usize::MAX),
    };
    let n = rows.len();
    let body = if format == "csv" {
        state_export_csv(&rows)
    } else {
        state_export_jsonl(&rows)
    };
    match &out {
        Some(f) => {
            if let Err(e) = write_export_output(f, body.as_bytes(), force) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        None => {
            use std::io::Write;
            std::io::stdout().write_all(body.as_bytes()).ok();
        }
    }
    eprintln!(
        "exported {n} record(s){}",
        match &user {
            Some(u) => format!(" for user '{u}'"),
            None => String::new(),
        }
    );
}

/// The store's own on-disk encoding, one record per line — [`Record::to_json`]
/// is the single source of truth for the field list, never duplicated here.
fn state_export_jsonl(rows: &[crate::host::state::Record]) -> String {
    let mut out = String::new();
    for r in rows {
        out.push_str(&r.to_json().to_string());
        out.push('\n');
    }
    out
}

/// A scalar `serde_json::Value` as the text a spreadsheet cell holds — the
/// same rule `duckext::serve::state_scalar_text` applies to a recorded
/// value server-side (kept independent: this binary doesn't depend on the
/// `duckext` crate, and the rule is three lines).
fn state_scalar_cell(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// #619 (review of #615, N1): a raw NUL byte — or another C0 control
/// character no CSV reader expects in a text cell — only reaches here via
/// a store file written or edited some other way (`::SUBMIT` already
/// refuses a NUL byte in any value before it's ever recorded, #614/#625),
/// but `state_export_csv` wrote it through unchanged regardless: some
/// readers choke on it outright, others silently truncate the cell (and
/// everything after it) right there. Same treatment [`escape_xml`] gives
/// a character XML disallows: replaced with U+FFFD, not dropped —
/// `csv_safe`'s own leading-character check and `csv_field`'s own quoting
/// below both still see a real character at that position, not a cell one
/// byte shorter than the store file's own. `\t`/`\n`/`\r` are left alone:
/// legitimate CSV content `csv_field` already quotes/escapes the normal
/// way, not something to replace.
fn csv_control_safe(s: &str) -> std::borrow::Cow<'_, str> {
    fn is_bad(c: char) -> bool {
        c.is_control() && !matches!(c, '\t' | '\n' | '\r')
    }
    if s.chars().any(is_bad) {
        std::borrow::Cow::Owned(
            s.chars()
                .map(|c| if is_bad(c) { '\u{FFFD}' } else { c })
                .collect(),
        )
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// OWASP "CSV injection" (review of #555, B1 — the exact rule #520/#526
/// already gave `web/app.js`'s `csvSafe`/`FORMULA_LEAD`/`NUM_RE`, mirrored
/// here rather than shared across languages): a CSV cell carries no type
/// of its own, so Excel/LibreOffice decide from the text alone whether to
/// run it as a formula when the file is opened — a value starting with
/// `=`, `+`, `-`, `@` or a tab/CR is executed. A leading single quote
/// marks it as text instead (Excel/LibreOffice show the value without
/// it). A value that's a plain number — including a real negative one,
/// `"-1"` — is left as-is: it's a number, not a formula, even though
/// every field here arrives as text; `"-1+A1"` is NOT a plain number and
/// still gets neutralised. Applied to every string cell this module
/// writes to CSV, never only the ones that look dangerous at a glance —
/// a free-text `::TEXT` answer (`name`/`value`/`value_list` below) is the
/// field most likely to carry one, but `ts`/`user`/`dashboard`/`submit`/
/// `id` get the same treatment on principle (cheap, and never wrong).
fn csv_safe(s: &str) -> std::borrow::Cow<'_, str> {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) && !is_plain_number(s) {
        std::borrow::Cow::Owned(format!("'{s}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// `^-?\d+(\.\d+)?([eE][+-]?\d+)?$`, by hand rather than pulling in the
/// `regex` crate for one check (the core crate stays dependency-light by
/// design, see Cargo.toml) — exactly `NUM_RE` in `web/app.js`.
fn is_plain_number(s: &str) -> bool {
    fn digits(s: &str) -> (&str, &str) {
        match s.find(|c: char| !c.is_ascii_digit()) {
            Some(i) => (&s[..i], &s[i..]),
            None => (s, ""),
        }
    }
    let s = s.strip_prefix('-').unwrap_or(s);
    let (int_part, rest) = digits(s);
    if int_part.is_empty() {
        return false;
    }
    let rest = match rest.strip_prefix('.') {
        Some(frac_and_more) => {
            let (frac, more) = digits(frac_and_more);
            if frac.is_empty() {
                return false;
            }
            more
        }
        None => rest,
    };
    if rest.is_empty() {
        return true;
    }
    let Some(exp) = rest.strip_prefix(['e', 'E']) else {
        return false;
    };
    let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
    !exp.is_empty() && exp.bytes().all(|b| b.is_ascii_digit())
}

/// `,`, `"` or a newline forces quoting, doubling any embedded `"` — the
/// one escaping rule every CSV reader agrees on (RFC 4180). Callers apply
/// [`csv_safe`] first — this function only quotes, it never neutralises.
fn csv_field(s: &str) -> String {
    if s.contains(['"', ',', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// One row per *recorded variable* (plan §5's `viewer_state` schema, not
/// the store's own one-row-per-submission shape) — a spreadsheet a data
/// subject or a reviewer can open directly, matching what a trainer's
/// read-back panel would show for the same rows. `value` is the scalar as
/// text, or a list's own exact JSON array text (numbers/booleans keep
/// their JSON type, never coerced to strings); `value_list` is the same
/// list with every item rendered as spreadsheet-cell text, also as JSON
/// array text (review of #555, nit: a `;`-joined string couldn't tell an
/// item containing `;` apart from a separator — JSON array text always
/// can, and a null item is JSON `null`, not an empty string lost in the
/// join).
fn state_export_csv(rows: &[crate::host::state::Record]) -> String {
    let mut out = String::from("seq,ts,user,auth,dashboard,submit,id,name,value,value_list\n");
    for r in rows {
        for (name, val) in &r.vars {
            let (value, value_list) = match val {
                serde_json::Value::Null => (String::new(), String::new()),
                serde_json::Value::Array(items) => {
                    let as_cells: Vec<serde_json::Value> = items
                        .iter()
                        .map(|it| {
                            if it.is_null() {
                                serde_json::Value::Null
                            } else {
                                serde_json::Value::String(state_scalar_cell(it))
                            }
                        })
                        .collect();
                    (
                        val.to_string(),
                        serde_json::Value::Array(as_cells).to_string(),
                    )
                }
                other => (state_scalar_cell(other), String::new()),
            };
            out.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{}\n",
                r.seq,
                csv_field(&csv_safe(&csv_control_safe(&r.ts))),
                csv_field(&csv_safe(&csv_control_safe(&r.user))),
                csv_field(&csv_safe(&csv_control_safe(&r.auth))),
                csv_field(&csv_safe(&csv_control_safe(&r.dashboard))),
                csv_field(&csv_safe(&csv_control_safe(&r.submit))),
                csv_field(&csv_safe(&csv_control_safe(&r.id))),
                csv_field(&csv_safe(&csv_control_safe(name))),
                csv_field(&csv_safe(&csv_control_safe(&value))),
                csv_field(&csv_safe(&csv_control_safe(&value_list))),
            ));
        }
    }
    out
}

/// Writes `body` to `path` as the operator's new export file (review of
/// #555, should-fix #3): `std::fs::write` created the file at the
/// process's umask — `-rw-r--r--` for a file of someone's personal data —
/// and happily wrote through a symlink pointed at any other file the
/// operator could write (`--out link.csv` where `link.csv → victim`
/// overwrote `victim`). Here the file is always opened `0600` and
/// `O_NOFOLLOW` (a symlink at `path` is refused, `--force` or not, rather
/// than followed), and an existing `path` is refused outright unless
/// `--force` is given.
#[cfg(unix)]
fn write_export_output(path: &str, body: &[u8], force: bool) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW);
    if force {
        // No `.truncate(true)` here (review of #559, nit): that sets
        // `O_TRUNC` at `open` itself, before this process gets a chance to
        // look at what it just opened — an existing `path` that's a hard
        // link to some other name (`ln victim.csv out.csv`) would already
        // be zeroed by the time the hard-link check below could refuse it.
        // `create(true)` opens (or creates) the file without truncating;
        // the explicit `set_len(0)` after the check below does the
        // truncating this used to do at `open` time.
        opts.create(true);
    } else {
        opts.create_new(true);
    }
    let mut f = opts.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{path}: already exists (pass --force to overwrite)")
        } else if e.raw_os_error() == Some(libc::ELOOP) {
            format!("{path}: refusing to write through a symlink")
        } else {
            format!("{path}: {e}")
        }
    })?;
    if force {
        // `fstat` the fd we just opened, never the path again — the path
        // could have changed since `open` returned, the fd can't have.
        // Refuse a hard link (`nlink() > 1`, so truncating this name would
        // also truncate whatever other name(s) point at the same inode)
        // and a non-regular file (a FIFO, device, … — nothing `--force`
        // has any business truncating) BEFORE the `set_len(0)` below, so a
        // refusal here never loses a byte of whatever was already at
        // `path`.
        let meta = f.metadata().map_err(|e| format!("{path}: {e}"))?;
        if meta.nlink() > 1 {
            return Err(format!(
                "{path}: refusing to overwrite — it has {} hard links, so --force would \
                 truncate another name too (remove it or pick a different --out path)",
                meta.nlink()
            ));
        }
        if !meta.is_file() {
            return Err(format!(
                "{path}: refusing to overwrite — not a regular file"
            ));
        }
        f.set_len(0).map_err(|e| format!("{path}: {e}"))?;
    }
    // `.mode(0o600)` on `OpenOptions` only takes effect when `open` itself
    // creates the file — the only case `create_new` allows, but `--force`
    // may instead reuse an existing file whose permissions predate this
    // call. Tighten explicitly so `--force` never leaves an export
    // world/group-readable just because the file it's overwriting already
    // was.
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{path}: {e}"))?;
    f.write_all(body).map_err(|e| format!("{path}: {e}"))?;
    f.sync_all().map_err(|e| format!("{path}: {e}"))?;
    Ok(())
}

#[cfg(not(unix))]
fn write_export_output(path: &str, body: &[u8], force: bool) -> Result<(), String> {
    if !force && std::path::Path::new(path).exists() {
        return Err(format!(
            "{path}: already exists (pass --force to overwrite)"
        ));
    }
    std::fs::write(path, body).map_err(|e| format!("{path}: {e}"))
}

/// `dashboard state erase --user U <state.jsonl> [--yes] [--audit stderr|FILE]`.
/// Dry run by default (prints what *would* be removed, touches nothing) —
/// `--yes` is the confirm flag plan §10 D7 asks for. A successful or failed
/// *applied* erase always gets one line in the audit log (default
/// `stderr`; `--audit FILE` for a file, same target syntax `options.audit`
/// takes) — never a dry run, which changes nothing to audit.
fn cmd_state_erase(args: &[String]) {
    let mut user: Option<String> = None;
    let mut yes = false;
    let mut audit_target = "stderr".to_string();
    let mut path: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--user" => user = it.next().cloned(),
            "--yes" => yes = true,
            "--audit" => audit_target = it.next().cloned().unwrap_or(audit_target),
            _ if !a.starts_with("--") && path.is_none() => path = Some(a.clone()),
            _ => {
                eprintln!("state erase: unknown argument '{a}'");
                std::process::exit(2);
            }
        }
    }
    let (Some(path), Some(user)) = (path, user) else {
        eprintln!(
            "usage: dashboard state erase --user U <state.jsonl> [--yes] [--audit stderr|FILE]"
        );
        std::process::exit(2);
    };
    // Review of #555, nit: as with `export`, an empty `--user` can never
    // match a real record and is far more likely a dropped argument than
    // an intentional "erase nothing" — refuse it.
    if user.is_empty() {
        eprintln!("state erase: --user must not be empty");
        std::process::exit(2);
    }
    // Dry run opens read-only (review of #555's should-fix: it must not
    // mutate the file it's only reporting on); an applied erase needs the
    // writable, exclusively-locked open `Store::erase_user` rewrites
    // through.
    let store = match cmd_state_open(&path, !yes) {
        Ok(s) => s,
        Err(e) => {
            // Review of #559, nit: a refused open (a server's `flock` still
            // held, a bad path) is exactly the kind of failed *applied*
            // erase attempt this audit trail exists for — only when
            // applying (`--yes`); a dry run that can't even open the file
            // isn't audited at all, matching the dry run it would have
            // been otherwise.
            if yes {
                state_audit_line(&audit_target, "error", &user, &e, None);
            }
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let n = store.rows_for_user(&user).len();
    if !yes {
        println!(
            "dry run: would remove {n} record(s) for user '{user}' from {path} — pass --yes to actually erase"
        );
        return; // nothing written; the store's `flock` is released when it drops here.
    }
    match store.erase_user(&user) {
        Ok(outcome) => {
            let removed = outcome.removed;
            state_audit_line(
                &audit_target,
                "ok",
                &user,
                &format!("{removed} record(s) removed from {path}"),
                outcome.warning.as_deref(),
            );
            println!("erased {removed} record(s) for user '{user}' from {path}");
            if let Some(w) = &outcome.warning {
                eprintln!("state erase: warning: {w}");
            }
        }
        Err(e) => {
            state_audit_line(&audit_target, "error", &user, &e, None);
            eprintln!("state erase: {e}");
            std::process::exit(1);
        }
    }
}

/// One JSON audit line for an applied `state erase` — the same shape
/// `options.audit`'s own events use (`src/host/auth/audit.rs`: `ts`,
/// `audit`, `outcome`, …), but written directly through
/// [`crate::host::access::open_log`]/`rfc3339` rather than
/// through `host::auth::audit::AuditLog`: that module sits behind the
/// `auth` Cargo feature (needed by the locked server, not by this plain
/// `dashboard` binary), and this is the one place the CLI needs an audit
/// line, not a reason to pull `auth` (jsonwebtoken, rustls, …) into every
/// build of `dashboard`. `target` is `"stderr"` or a file path, exactly
/// like `options.audit`'s own `AuditLog::new`. `operator_uid` (review of
/// #555, nit: "adding *who* ran it would make the line useful for a
/// data-subject request trail") is this process's real uid — the
/// operator's own login, not the erased viewer's `user` field above —
/// since this CLI runs offline with no claims of its own to log instead.
fn state_audit_line(target: &str, outcome: &str, user: &str, detail: &str, warning: Option<&str>) {
    use crate::host::access::{open_log, rfc3339};
    use serde_json::json;
    let line = json!({
        "ts": rfc3339(std::time::SystemTime::now()),
        "audit": "state_erase",
        "outcome": outcome,
        "user": user,
        "operator_uid": operator_uid(),
        "detail": detail,
        // Review of #559, nit 1: `outcome` stays `"ok"` even when the
        // erase hit a non-fatal problem after it already landed on disk
        // (a dir-fsync failure, a re-open/re-lock failure for this same
        // `Store` handle) — `warning` is how that still shows up in the
        // trail, rather than silently becoming indistinguishable from a
        // clean erase. `null` when there isn't one, same as any other
        // JSON field here that doesn't always apply.
        "warning": warning,
    })
    .to_string();
    match target.trim() {
        "" | "stderr" | "-" => eprintln!("{line}"),
        p => {
            use std::io::Write;
            let path = std::path::Path::new(p);
            match open_log(path).and_then(|mut f| writeln!(f, "{line}")) {
                Ok(()) => {}
                Err(e) => eprintln!("--audit {p}: {e} (audit line: {line})"),
            }
        }
    }
}

/// This process's real uid (review of #555's audit-line nit) — the
/// operator who invoked the CLI, not whatever uid the store file happens
/// to be owned by.
#[cfg(unix)]
fn operator_uid() -> u32 {
    unsafe { libc::getuid() }
}
#[cfg(not(unix))]
fn operator_uid() -> u32 {
    0
}

/// Print `SUMMARIZE` (types, min/max, approx-distinct, null %) for a source —
/// schema grounding so an author never invents columns.
fn cmd_describe(args: &[String]) {
    let mut src = None;
    let mut dbfile = ":memory:".to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--db" => dbfile = it.next().cloned().unwrap_or(dbfile),
            _ if !a.starts_with("--") => src = Some(a.clone()),
            _ => {}
        }
    }
    let Some(src) = src else {
        eprintln!("usage: dashboard --describe <table|'file.parquet'|read_csv(...)> [--db file]");
        std::process::exit(2);
    };
    let mut cmd = Command::new("duckdb");
    cmd.arg(&dbfile)
        .arg("-c")
        .arg(format!("SUMMARIZE SELECT * FROM {src}"));
    crate::host::duckdb_cli::prepare("duckdb", &mut cmd);
    let out = cmd.output().unwrap_or_else(|e| panic!("run duckdb: {e}"));
    if out.status.success() {
        print!("{}", String::from_utf8_lossy(&out.stdout));
    } else {
        eprintln!("{}", String::from_utf8_lossy(&out.stderr));
        std::process::exit(1);
    }
}

/// Run `sql` (one or more statements) in a single fresh duckdb process —
/// `:memory:`, or read-only against `db`; return the last statement's rows
/// (empty for a non-SELECT) or the DuckDB error text. #435: this one-shot,
/// no-session-kept call is no longer how the renderers or `--check` run a
/// dashboard's own statements (see `host::duckdb_cli::SessionRunner`,
/// which backs one persistent process for a whole script instead) — it is
/// now used only for the occasional one-off query that needs no session at
/// all (`policy_diags`'s `duck`, `duck_rows`).
fn run_query(
    db: Option<&str>,
    sql: &str,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let mut cmd = Command::new("duckdb");
    match db {
        Some(f) => {
            cmd.arg("-readonly").arg(f);
        }
        None => {
            cmd.arg(":memory:");
        }
    }
    cmd.arg("-json").arg("-c").arg(sql);
    crate::host::duckdb_cli::prepare("duckdb", &mut cmd);
    let out = cmd.output().map_err(|e| format!("run duckdb: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).to_string());
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let s = s.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    sql::parse_rows_json(s).map_err(|e| format!("parse duckdb json: {e}"))
}

/// One `duckdb <file> -json -c <sql>` run, read-write, killed after
/// `timeout_s` (#980: a check of a customer's mapping is bounded in time).
fn run_query_rw(
    file: &Path,
    sql: &str,
    timeout_s: u64,
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    use std::io::Read;
    let mut cmd = Command::new("duckdb");
    cmd.arg(file).arg("-json").arg("-c").arg(sql);
    crate::host::duckdb_cli::prepare("duckdb", &mut cmd);
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("run duckdb: {e}"))?;
    let mut so = child.stdout.take().expect("piped");
    let mut se = child.stderr.take().expect("piped");
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_s);
    let status = loop {
        match child.try_wait().map_err(|e| format!("duckdb: {e}"))? {
            Some(s) => break s,
            None if INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("interrupted".into());
            }
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "the check took longer than {timeout_s} s (--timeout-s) and was stopped"
                ));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let stdout = out_t.join().unwrap_or_default();
    let stderr = err_t.join().unwrap_or_default();
    if !status.success() {
        return Err(String::from_utf8_lossy(&stderr).to_string());
    }
    // #1244: a WARNING block (a deprecated `->` lambda) can precede the JSON
    let (s, warnings) =
        crate::host::duckdb_cli::split_cli_warnings(&String::from_utf8_lossy(&stdout));
    crate::host::duckdb_cli::warn_once(&warnings);
    let s = s.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    sql::parse_rows_json(s).map_err(|e| format!("parse duckdb json: {e}"))
}

/// `SET VARIABLE anofox_data = '<dir>'`, resolved to an absolute path — as a
/// locked server's `options.data` sets it, before any dashboard statement
/// runs. Shared by `--check --data`, `dashboard --data` and `dashboard --svg
/// --data`: each runs this as the session's first statement (#435; before
/// #435, each prepended it to its own replayed prelude instead).
fn data_set_stmt(dir: &str) -> String {
    let abs = std::fs::canonicalize(dir).unwrap_or_else(|e| {
        eprintln!("--data {dir}: {e}");
        std::process::exit(2);
    });
    format!(
        "SET VARIABLE anofox_data = '{}';\n",
        abs.to_string_lossy().replace('\'', "''")
    )
}

#[cfg(test)]
mod telemetry_default_tests {
    // #333: `main()` (above) calls `telemetry::ensure_default_once()` before
    // any `duckdb` child process can be spawned, so every anofox extension
    // such a child LOADs inherits this process's environment. That call's
    // pure decision — the part worth unit testing — is
    // `crate::host::telemetry::default_value`: see its own
    // tests in `src/host/telemetry.rs`. This test just pins down the two
    // cases this binary cares about, against the same function `main` uses.
    use crate::host::telemetry::default_value;

    #[test]
    fn unset_is_set_to_disabled() {
        assert_eq!(default_value(None), Some("1"));
    }

    #[test]
    fn an_explicit_value_including_an_opt_in_is_kept() {
        assert_eq!(default_value(Some("1")), None);
        assert_eq!(default_value(Some("0")), None); // opt back into telemetry
        assert_eq!(default_value(Some("false")), None);
    }
}

#[cfg(test)]
mod site_tests {
    // Unit tests for the pure parts of `--site` (#417): option parsing and
    // the CSP builder. The rest (`load_site_dashboards`, the read-only check,
    // `site_build_nav_picker`, writing the output tree) needs the `duckdb`
    // CLI and a real folder — covered by the manual end-to-end check this PR
    // describes (a real site built, served under a sub-path, and compared
    // side by side with the same folder on the locked server) rather than by
    // a unit test here.
    use super::*;

    #[test]
    fn list_files_walks_sorted_without_dot_files() {
        let d = std::env::temp_dir().join(format!("dp-list-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("b.parquet"), b"12345").unwrap();
        std::fs::write(d.join("a.csv"), b"1").unwrap();
        std::fs::write(d.join(".hidden"), b"x").unwrap();
        std::fs::write(d.join("sub/c.parquet"), b"123").unwrap();
        let mut out = Vec::new();
        list_files(&d, "", &mut out).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(
            out,
            vec![
                ("a.csv".to_string(), 1),
                ("b.parquet".to_string(), 5),
                ("sub/c.parquet".to_string(), 3)
            ]
        );
    }

    #[test]
    fn empty_options_are_the_default() {
        let o = parse_site_options(None).unwrap();
        assert!(o.path_vars.is_empty());
        assert!(o.nav_picker.is_none());
        assert!(o.app.is_none());
        assert!(o.home.is_none());
        assert!(o.theme.is_none());
        let o2 = parse_site_options(Some("  ")).unwrap();
        assert!(o2.path_vars.is_empty());
    }

    #[test]
    fn site_ask_takes_a_same_origin_path_and_a_model_never_a_key() {
        let o = parse_site_options(Some(
            r#"{"site_ask": {"endpoint": "/api/llm/", "model": "gemini-2.5-flash"}}"#,
        ))
        .unwrap();
        assert_eq!(
            o.site_ask,
            Some(SiteAsk {
                endpoint: "/api/llm".into(),
                model: "gemini-2.5-flash".into(),
            })
        );
        for (bad, says) in [
            (
                r#"{"endpoint": "https://api.example.com/v1", "model": "m"}"#,
                "own origin",
            ),
            (
                r#"{"endpoint": "//evil.example/v1", "model": "m"}"#,
                "own origin",
            ),
            (r#"{"endpoint": "/api/../x", "model": "m"}"#, "own origin"),
            (r#"{"endpoint": "/api?x=1", "model": "m"}"#, "own origin"),
            (r#"{"endpoint": "/", "model": "m"}"#, "own origin"),
            (
                r#"{"endpoint": "/api/llm", "model": "m", "key": "sk-1"}"#,
                "never in a published site",
            ),
            (
                r#"{"endpoint": "/api/llm", "model": "m", "token": "t"}"#,
                "never in a published site",
            ),
            (r#"{"endpoint": "/api/llm", "model": "a b"}"#, "model id"),
            (r#"{"endpoint": "/api/llm"}"#, "model id"),
        ] {
            let e = parse_site_options(Some(&format!(r#"{{"site_ask": {bad}}}"#))).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn bad_json_is_refused() {
        assert!(parse_site_options(Some("not json")).is_err());
    }

    #[test]
    fn auth_and_policy_are_refused_for_a_site_with_no_server() {
        let e = parse_site_options(Some(r#"{"auth": {}}"#)).unwrap_err();
        assert!(e.contains("unknown key 'auth'"), "{e}");
        let e = parse_site_options(Some(r#"{"policy": "none"}"#)).unwrap_err();
        assert!(e.contains("unknown key 'policy'"), "{e}");
    }

    #[test]
    fn state_is_refused_for_a_site_with_no_server() {
        // #517 S2, plan §2: a static site cannot store submissions.
        let e = parse_site_options(Some(r#"{"state": {"path": "s.jsonl"}}"#)).unwrap_err();
        assert!(e.contains("cannot store submissions"), "{e}");
    }

    #[test]
    fn path_vars_takes_plain_variable_names_only() {
        let o = parse_site_options(Some(r#"{"path_vars": ["region", "model"]}"#)).unwrap();
        assert_eq!(o.path_vars, vec!["region".to_string(), "model".to_string()]);
        assert!(parse_site_options(Some(r#"{"path_vars": ["not a name"]}"#)).is_err());
        // anofox_data / __claim_* are server-reserved — never a `path_vars` name.
        assert!(parse_site_options(Some(r#"{"path_vars": ["anofox_data"]}"#)).is_err());
        assert!(parse_site_options(Some(r#"{"path_vars": ["__claim_role"]}"#)).is_err());
    }

    #[test]
    fn nav_picker_var_must_be_a_path_vars_entry() {
        let json =
            r#"{"path_vars": ["region"], "nav_picker": {"var": "model", "sql": "SELECT 1, 2"}}"#;
        let e = parse_site_options(Some(json)).unwrap_err();
        assert!(e.contains("must be one of options.path_vars"), "{e}");

        let json = r#"{"path_vars": ["region"], "nav_picker": {"var": "region", "sql": "SELECT 1, 2", "label": "Region"}}"#;
        let o = parse_site_options(Some(json)).unwrap();
        let np = o.nav_picker.unwrap();
        assert_eq!(np.var, "region");
        assert_eq!(np.sql, "SELECT 1, 2");
        assert_eq!(np.label.as_deref(), Some("Region"));
    }

    /// Review of #556 (review-582 SF1): the locked server's singular
    /// `nav_picker` accepts an explicit `"type": "dropdown"` (it's just
    /// the default), so a single options file should parse the same way
    /// for `--site` and for `anofox_serve_dashboards`. `"type":
    /// "daterange"` isn't supported by a static site at all (there's no
    /// server to run the daterange Apply/clamp round trip), so it must
    /// fail with a clear message rather than the generic "unknown key
    /// 'type'" a naive parser would give.
    #[test]
    fn nav_picker_type_dropdown_is_accepted_daterange_is_refused_clearly() {
        let json = r#"{"path_vars": ["region"], "nav_picker": {"type": "dropdown", "var": "region", "sql": "SELECT 1, 2"}}"#;
        let o = parse_site_options(Some(json)).unwrap();
        assert_eq!(o.nav_picker.unwrap().var, "region");

        let json = r#"{"path_vars": ["from", "to"], "nav_picker": {"type": "daterange", "vars": ["from", "to"]}}"#;
        let e = parse_site_options(Some(json)).unwrap_err();
        assert!(e.contains("needs the locked server"), "{e}");
        assert!(e.contains("daterange"), "{e}");

        let json = r#"{"nav_picker": {"type": "bogus", "var": "region", "sql": "SELECT 1, 2"}}"#;
        let e = parse_site_options(Some(json)).unwrap_err();
        assert!(e.contains("unknown 'bogus'"), "{e}");
    }

    #[test]
    fn home_must_be_a_plain_dashboard_id() {
        assert!(parse_site_options(Some(r#"{"home": "overview"}"#)).is_ok());
        assert!(parse_site_options(Some(r#"{"home": "../etc/passwd"}"#)).is_err());
    }

    #[test]
    fn theme_is_validated_like_the_locked_server() {
        assert!(parse_site_options(Some(r#"{"theme": "not-a-registered-theme"}"#)).is_err());
        assert!(parse_site_options(Some(r#"{"theme": "light"}"#)).is_ok());
        assert!(parse_site_options(Some(r#"{"theme": 5}"#)).is_err());
    }

    #[test]
    fn app_must_be_a_valid_app_brand_object() {
        assert!(parse_site_options(Some(r#"{"app": {"name": "Demo"}}"#)).is_ok());
        assert!(parse_site_options(Some(r#"{"app": "Demo"}"#)).is_err());
        assert!(parse_site_options(Some(r#"{"app": {"logo": "javascript:alert(1)"}}"#)).is_err());
    }

    #[test]
    fn unknown_keys_are_refused() {
        // Not a real `anofox_serve_dashboards` option under any name — a
        // typo, refused like the locked server would refuse it too (#501).
        let e = parse_site_options(Some(r#"{"max_rowz": 10}"#)).unwrap_err();
        assert!(e.contains("unknown key 'max_rowz'"), "{e}");
        assert!(e.contains("max_rows"), "{e}"); // the real option is suggested
    }

    #[test]
    fn server_only_limits_are_ignored_not_refused() {
        // #501: a locked server's own `options` file, used unedited for
        // `--site`, carries limits that have no effect on a static site.
        // They're skipped, not refused — only truly unknown keys and
        // auth/policy still fail the whole file.
        let o = parse_site_options(Some(r#"{"max_rows": 10, "threads": 2}"#)).unwrap();
        assert_eq!(
            o.ignored,
            vec!["max_rows".to_string(), "threads".to_string()]
        );
    }

    #[test]
    fn a_full_locked_json_builds_and_names_every_ignored_key() {
        // A shape like docs/deployment.md's `anofox_serve_dashboards`
        // options: site keys the publisher cares about, plus every
        // server-only limit the locked server also accepts.
        let json = r#"{
            "max_rows": 10000, "timeout_ms": 5000, "threads": 4, "max_queries": 8,
            "cache_mb": 32, "memory_limit": "1GB", "hosts": ["dash.example.com"],
            "path_vars": ["model"], "home": "overview", "theme": "dark"
        }"#;
        let o = parse_site_options(Some(json)).unwrap();
        assert_eq!(o.path_vars, vec!["model".to_string()]);
        assert_eq!(o.home.as_deref(), Some("overview"));
        assert_eq!(o.theme.as_deref(), Some("dark"));
        assert_eq!(
            o.ignored,
            vec![
                "cache_mb".to_string(),
                "hosts".to_string(),
                "max_queries".to_string(),
                "max_rows".to_string(),
                "memory_limit".to_string(),
                "threads".to_string(),
                "timeout_ms".to_string(),
            ]
        );
    }

    #[test]
    fn site_csp_has_no_frame_ancestors_and_no_nonce() {
        let csp = site_csp(None);
        assert!(!csp.contains("frame-ancestors"), "{csp}");
        assert!(!csp.contains("nonce-"), "{csp}");
        let script_src = csp
            .split(';')
            .find(|p| p.trim().starts_with("script-src"))
            .unwrap();
        for exact in [
            "cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@",
            "cdn.jsdelivr.net/npm/katex@",
            "cdn.jsdelivr.net/npm/apache-arrow@17.0.0/",
            "cdn.jsdelivr.net/npm/tslib@2.6.3/",
            "cdn.jsdelivr.net/npm/flatbuffers@24.3.25/",
        ] {
            assert!(script_src.contains(exact), "{script_src}");
        }
        // every jsdelivr source is pinned to an exact version — never a bare
        // `cdn.jsdelivr.net/npm/` prefix that would allow any package (A1,
        // PR #429 review)
        assert!(
            !script_src.contains("npm/;") && !script_src.contains("npm/ "),
            "{script_src}"
        );
        assert!(csp.contains("object-src 'none'"), "{csp}");
    }

    #[test]
    fn site_csp_adds_a_remote_data_origin_to_connect_src_only() {
        let csp = site_csp(Some("https://data.example.com"));
        assert!(
            csp.contains("connect-src 'self' https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@"),
            "{csp}"
        );
        assert!(csp.contains("https://data.example.com"), "{csp}");
        // the data origin is a connect-src addition, not a script-src one
        let script_src = csp
            .split(';')
            .find(|p| p.trim().starts_with("script-src"))
            .unwrap();
        assert!(!script_src.contains("data.example.com"), "{script_src}");
    }

    #[test]
    fn data_url_is_detected_and_trimmed() {
        assert!(is_data_url("https://example.com/data"));
        assert!(is_data_url("http://example.com/data"));
        assert!(!is_data_url("/local/path"));
        assert!(!is_data_url("data"));
    }

    /// A fresh scratch directory under the system temp dir, removed on drop
    /// — `copy_dir_recursive`'s own tests need real files (it does real
    /// I/O), not a pure-function stand-in.
    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "anofox-site-test-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn copy_dir_recursive_refuses_a_symlink() {
        // S1 (PR #429 review): a symlink inside --data must never be
        // followed and copied into a public out/data/ — refused outright.
        let src = TempDir::new("symlink-src");
        let dst = TempDir::new("symlink-dst");
        std::fs::write(src.0.join("plain.txt"), b"ok").unwrap();
        let secret = TempDir::new("symlink-secret");
        std::fs::write(secret.0.join("id_rsa"), b"not for publishing").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret.0, src.0.join("sneaky")).unwrap();
        #[cfg(unix)]
        {
            let err = copy_dir_recursive(&src.0, &dst.0).unwrap_err();
            assert!(err.to_string().contains("symlink"), "{err}");
            // Nothing from the symlinked target ever lands in the output.
            assert!(!dst.0.join("sneaky").join("id_rsa").exists());
        }
    }

    #[test]
    fn copy_dir_recursive_copies_a_plain_tree() {
        let src = TempDir::new("plain-src");
        let dst = TempDir::new("plain-dst");
        std::fs::create_dir_all(src.0.join("sub")).unwrap();
        std::fs::write(src.0.join("a.txt"), b"a").unwrap();
        std::fs::write(src.0.join("sub/b.txt"), b"b").unwrap();
        copy_dir_recursive(&src.0, &dst.0).unwrap();
        assert_eq!(std::fs::read(dst.0.join("a.txt")).unwrap(), b"a");
        assert_eq!(std::fs::read(dst.0.join("sub/b.txt")).unwrap(), b"b");
    }

    /// Review of #554 item 1: `--site` refuses to publish an SVG that could
    /// run script or fetch something external if opened directly (no
    /// server there to send the locked route's own sandboxing CSP).
    #[test]
    fn svg_active_reason_catches_script_foreignobject_handlers_js_urls_and_external_hrefs() {
        let plain = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#;
        assert_eq!(svg_active_reason(plain), None);

        let script = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        assert!(svg_active_reason(script)
            .unwrap()
            .contains("disallowed element ('script')"));

        let fo = br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><body xmlns="http://www.w3.org/1999/xhtml">hi</body></foreignObject></svg>"#;
        assert!(svg_active_reason(fo)
            .unwrap()
            .contains("disallowed element ('foreignObject')"));

        let onload = br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect width="1" height="1"/></svg>"#;
        assert!(svg_active_reason(onload).unwrap().contains("event-handler"));

        // <a> isn't in the allow-list at all (review of #554 B1: no real
        // need for it in a static asset, and one less href to re-check).
        let anchor = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><a xlink:href="javascript:alert(1)"><rect width="1" height="1"/></a></svg>"#;
        assert!(svg_active_reason(anchor)
            .unwrap()
            .contains("disallowed element ('a')"));

        // An href on an allowed element, pointed off-document — caught by
        // the generic `external_ref_reason` (its own `javascript:` check)
        // before the href-specific check even runs.
        let jsurl =
            br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><use xlink:href="javascript:alert(1)"/></svg>"#;
        assert!(svg_active_reason(jsurl).unwrap().contains("javascript:"));

        let external = br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://evil.example/track.png"/></svg>"#;
        assert!(svg_active_reason(external).unwrap().contains("external"));

        let style = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1" style="fill:url(https://evil.example/x)"/></svg>"#;
        assert!(svg_active_reason(style).unwrap().contains("url()"));

        let import = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1" style="background:@import url(evil.css)"/></svg>"#;
        assert!(svg_active_reason(import).unwrap().contains("@import"));

        let doctype = br#"<!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert!(svg_active_reason(doctype).unwrap().contains("DOCTYPE"));

        let pi = br#"<?xml-stylesheet href="x.css"?><svg xmlns="http://www.w3.org/2000/svg"/>"#;
        assert!(svg_active_reason(pi)
            .unwrap()
            .contains("processing instruction"));

        // Allowed: a same-document fragment reference, an embedded raster
        // data: image on <image>, a style url() referencing a local
        // fragment, and a filter primitive.
        let frag = br##"<svg xmlns="http://www.w3.org/2000/svg"><use href="#icon"/></svg>"##;
        assert_eq!(svg_active_reason(frag), None);
        let data_img = br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/png;base64,iVBORw0KGgo="/></svg>"#;
        assert_eq!(svg_active_reason(data_img), None);
        let style_frag = br##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1" style="filter:url(#blur)"/><filter id="blur"><feGaussianBlur stdDeviation="2"/></filter></svg>"##;
        assert_eq!(svg_active_reason(style_frag), None);

        // The repo's own example SVG (web/examples/diagram-pipeline.sql's
        // ::IMAGE data: URI, decoded) must still pass — a deny-to-allow
        // rewrite that broke a real, already-shipped asset would be its
        // own kind of regression. In its own fixture file, not inline
        // here, so its hex colour literals don't trip `tests/theme.rs`'s
        // `rust_page_writers_have_no_colour_literals` (no page writer
        // outside `src/theme.rs` may hardcode a colour).
        let example: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/svg-xss-554/benign-example.svg"
        ));
        assert_eq!(svg_active_reason(example), None);
    }

    /// Review of #554 B1: the previous deny-list (a case-insensitive text
    /// scan) was bypassed by every file here, each exercised live in a
    /// real browser by the reviewer (`t.mjs`, Playwright/Chromium) before
    /// being handed to this PR — each one set `document.title` to a
    /// distinct marker when it ran, proving script execution, not just a
    /// pattern match. Copied verbatim into
    /// `tests/fixtures/svg-xss-554/` as the regression fixtures; this test
    /// is the non-browser half (`svg_active_reason` itself refuses all
    /// six) — the live-browser side stays the reviewer's own `t.mjs`,
    /// outside CI like the rest of `scripts/*-e2e.mjs`.
    #[test]
    fn svg_active_reason_refuses_every_554_b1_bypass() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/svg-xss-554");
        let cases: &[(&str, &str)] = &[
            // xmlns:x bound to the SVG namespace itself, under a prefix
            // other than none — still a real SVG <script>, just not
            // spelled "<script" in the raw text.
            ("ns.svg", "disallowed element ('script')"),
            // xmlns:h bound to the XHTML namespace — an XHTML <script>,
            // needing no <foreignObject> wrapper at all.
            ("h.svg", "outside the SVG namespace"),
            // An internal DTD entity expanding to literal <script> text.
            ("ent.svg", "DOCTYPE"),
            // <animate> targeting href with an entity-encoded javascript:
            // URL, wrapped in an <a> — document order means the <a> (also
            // not in the allow-list) is refused first; either element on
            // its own would already be enough.
            ("anim.svg", "disallowed element ('a')"),
            // <a href=…> with an entity-encoded javascript: URL (<a> is
            // not in the allow-list either).
            ("sp.svg", "disallowed element ('a')"),
            // xmlns:h bound to the XHTML namespace again, this time an
            // <iframe> with a javascript: src.
            ("ifr.svg", "outside the SVG namespace"),
        ];
        for (file, expect) in cases {
            let bytes = std::fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let reason = svg_active_reason(&bytes);
            assert!(
                reason.as_deref().is_some_and(|r| r.contains(expect)),
                "{file}: expected a reason containing {expect:?}, got {reason:?}"
            );
        }
    }

    /// Review of #554's second re-review (S1): the first `external_ref_reason`
    /// only checked `style`, leaving every presentation attribute, a CSS
    /// escape and `image-set()` as unguarded fetches — all four verified
    /// live in Chromium (opened directly, served as `image/svg+xml`, no
    /// CSP) by the reviewer. Fixtures copied into `tests/fixtures/svg-xss-554/`.
    #[test]
    fn svg_active_reason_refuses_css_external_refs_in_any_attribute() {
        // Copied verbatim from the reviewer's own scratch probes — the
        // ones they confirmed, live in Chromium, actually request
        // `example.invalid` when the shipped (pre-fix) function returned
        // `None` for each.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/svg-xss-554");
        let cases: &[(&str, &str)] = &[
            // `fill="url(…)"` — a presentation attribute reaches `url(…)`
            // exactly like `style` does.
            ("presattr.svg", "url()"),
            // `cursor="url(…),auto"` (a fallback list) and `filter="url(…)"`
            // on the same element — either is enough on its own.
            ("cursor.svg", "url()"),
            // `u\72l(` is `url(` to a CSS parser, invisible to a literal
            // "url(" scan — caught by refusing any backslash at all.
            ("cssesc.svg", "backslash"),
            // a URL with no `url(` token at all.
            ("imgset.svg", "image-set("),
        ];
        for (file, expect) in cases {
            let bytes = std::fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let reason = svg_active_reason(&bytes);
            assert!(
                reason.as_deref().is_some_and(|r| r.contains(expect)),
                "{file}: expected a reason containing {expect:?}, got {reason:?}"
            );
        }
    }

    /// Review of #554 item 2: `publish_assets` skips dot-entries (not a
    /// failure), refuses a renamed non-image by its real magic bytes (not
    /// just its extension — `fake.png` here), and refuses an active SVG.
    #[test]
    fn publish_assets_skips_dotfiles_and_checks_real_content() {
        let src = TempDir::new("publish-src");
        let dst = TempDir::new("publish-dst");
        std::fs::create_dir_all(src.0.join("sub")).unwrap();
        // A real, inert SVG.
        std::fs::write(
            src.0.join("ok.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"/>"#,
        )
        .unwrap();
        std::fs::write(src.0.join("sub").join(".hidden.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(src.0.join(".DS_Store"), b"whatever, no extension at all").unwrap();
        let root = src.0.canonicalize().unwrap();
        publish_assets(&root, "", &dst.0, crate::image::DEFAULT_MAX_ASSET_BYTES).unwrap();
        assert!(dst.0.join("ok.svg").exists());
        assert!(!dst.0.join("sub").join(".hidden.png").exists());
        assert!(!dst.0.join(".DS_Store").exists());

        // A non-image renamed to an allowed extension fails the whole
        // publish (not silently skipped like a dotfile).
        let src2 = TempDir::new("publish-src2");
        let dst2 = TempDir::new("publish-dst2");
        std::fs::write(src2.0.join("fake.png"), b"not a png").unwrap();
        let root2 = src2.0.canonicalize().unwrap();
        let err =
            publish_assets(&root2, "", &dst2.0, crate::image::DEFAULT_MAX_ASSET_BYTES).unwrap_err();
        assert!(
            err.contains("not-an-image") || err.contains("refused"),
            "{err}"
        );

        // An active SVG fails the whole publish too.
        let src3 = TempDir::new("publish-src3");
        let dst3 = TempDir::new("publish-dst3");
        std::fs::write(
            src3.0.join("evil.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#,
        )
        .unwrap();
        let root3 = src3.0.canonicalize().unwrap();
        let err =
            publish_assets(&root3, "", &dst3.0, crate::image::DEFAULT_MAX_ASSET_BYTES).unwrap_err();
        assert!(err.contains("active SVG"), "{err}");
    }

    /// Review of #554 N3: `--site` honours `options.max_asset_bytes`
    /// rather than always using [`crate::image::DEFAULT_MAX_ASSET_BYTES`]
    /// — parsed, clamped the same way `LockedOptions::parse` clamps it,
    /// and no longer in `ignored` (it's a `Site` key now, not
    /// `ServerOnly`).
    #[test]
    fn max_asset_bytes_is_parsed_clamped_and_honoured_by_site() {
        let o = parse_site_options(Some(r#"{"max_asset_bytes": 1024}"#)).unwrap();
        assert_eq!(o.max_asset_bytes, Some(1024));
        assert!(o.ignored.is_empty(), "{:?}", o.ignored);

        let o = parse_site_options(Some(r#"{"max_asset_bytes": 999999999}"#)).unwrap();
        assert_eq!(o.max_asset_bytes, Some(64 << 20));

        assert!(parse_site_options(Some(r#"{"max_asset_bytes": 0}"#)).is_err());
        assert!(parse_site_options(Some(r#"{"max_asset_bytes": -1}"#)).is_err());
        assert!(parse_site_options(Some(r#"{"max_asset_bytes": "5"}"#)).is_err());
    }

    /// `publish_assets` itself (not just `parse_site_options`) actually
    /// uses whatever cap it's given — the same file passes under the
    /// default and is refused under a smaller one, confirming `cmd_site`'s
    /// plumbing (`opts.max_asset_bytes.unwrap_or(DEFAULT_MAX_ASSET_BYTES)`)
    /// has something real to change.
    #[test]
    fn publish_assets_honours_whatever_cap_it_is_given() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>"#;
        let src = TempDir::new("site-cap-src");
        std::fs::write(src.0.join("ok.svg"), svg).unwrap();
        let root = src.0.canonicalize().unwrap();

        let dst = TempDir::new("site-cap-dst-ok");
        publish_assets(&root, "", &dst.0, crate::image::DEFAULT_MAX_ASSET_BYTES).unwrap();
        assert!(dst.0.join("ok.svg").exists());

        let dst2 = TempDir::new("site-cap-dst-too-small");
        let err = publish_assets(&root, "", &dst2.0, 10).unwrap_err();
        assert!(
            err.contains("too-large") || err.contains("refused"),
            "{err}"
        );
    }

    #[test]
    fn site_data_cannot_be_home_or_the_filesystem_root() {
        // S1: --site --data shares `too_broad` with the locked server's
        // own `options.data` (full behaviour re-tested in
        // src/host/serving.rs; this just confirms --site actually wired it
        // in, since a `--data` check that exists but is never called is as
        // good as none).
        assert!(sv::too_broad(std::path::Path::new("/")).is_some());
        if let Some(home) =
            std::env::var_os("HOME").and_then(|h| std::path::PathBuf::from(h).canonicalize().ok())
        {
            assert!(sv::too_broad(&home).is_some());
        }
    }
}

#[cfg(test)]
mod state_csv_safety_tests {
    // Review of #555, B1: `dashboard state export --format csv` must
    // apply the exact #520/#526 rule `web/app.js`'s `csvSafe` already
    // applies to every browser CSV export, to every string cell.
    use super::{csv_control_safe, csv_field, csv_safe, is_plain_number, state_export_csv};

    #[test]
    fn a_formula_cell_is_prefixed_with_a_single_quote() {
        assert_eq!(
            csv_safe("=HYPERLINK(\"https://evil\")"),
            "'=HYPERLINK(\"https://evil\")"
        );
        assert_eq!(csv_safe("@SUM(A1:A9)"), "'@SUM(A1:A9)");
        assert_eq!(csv_safe("-1+A1"), "'-1+A1");
        assert_eq!(csv_safe("+1"), "'+1"); // a leading '+' is still a formula lead, not a number
        assert_eq!(csv_safe("\tA1"), "'\tA1");
        assert_eq!(csv_safe("\rA1"), "'\rA1");
    }

    #[test]
    fn a_plain_number_is_left_alone_even_with_a_leading_minus() {
        for n in ["-1", "-1.5", "-1e10", "-1E-3", "1", "0", "3.14"] {
            assert_eq!(csv_safe(n), n, "{n} must not be prefixed");
        }
    }

    #[test]
    fn ordinary_text_is_untouched() {
        for s in ["Monday", "alice@example.com", "", "a = b"] {
            assert_eq!(csv_safe(s), s);
        }
    }

    #[test]
    fn is_plain_number_matches_the_js_num_re() {
        for n in ["-1", "0", "42", "3.14", "-3.14", "1e10", "-1E-3", "1e+3"] {
            assert!(is_plain_number(n), "{n} should be a number");
        }
        for s in [
            "-1+A1", "1a", "", "-", ".", "1.", "1e", "1e+", "1-1", "--1", "+1",
        ] {
            assert!(!is_plain_number(s), "{s} should not be a number");
        }
    }

    #[test]
    fn csv_field_still_quotes_after_csv_safe_prefixes_it() {
        // The two helpers compose: csv_safe's "'" prefix never needs its
        // own quoting, but a value with a comma still needs csv_field's.
        let cell = csv_field(&csv_safe("=A1,B1"));
        assert_eq!(cell, "\"'=A1,B1\"");
    }

    #[test]
    fn csv_control_safe_replaces_a_raw_nul_byte_with_u_fffd() {
        assert_eq!(csv_control_safe("x\0y"), "x\u{FFFD}y");
        // More than one, and not only at the start/end.
        assert_eq!(csv_control_safe("\0ab\0"), "\u{FFFD}ab\u{FFFD}");
    }

    #[test]
    fn csv_control_safe_replaces_other_c0_controls_but_leaves_tab_newline_cr() {
        assert_eq!(csv_control_safe("a\x01b"), "a\u{FFFD}b");
        assert_eq!(csv_control_safe("a\x1fb"), "a\u{FFFD}b");
        // \t/\n/\r are legitimate CSV content csv_field already quotes —
        // left exactly as they are, not replaced.
        for s in ["a\tb", "a\nb", "a\rb"] {
            assert_eq!(csv_control_safe(s), s, "{s:?} must be left alone");
        }
    }

    #[test]
    fn csv_control_safe_leaves_ordinary_text_untouched() {
        for s in ["Monday", "alice@example.com", "", "héllo", "日本語"] {
            assert_eq!(csv_control_safe(s), s);
        }
    }

    // #619: a record with an embedded NUL byte in a value — only
    // reachable via a store file written or edited some other way
    // (#614/#625) — exported to CSV must not carry a raw NUL byte
    // through, the same way #614 fixed seeding one into `viewer_state`
    // rather than refusing the whole row.
    #[test]
    fn state_export_csv_replaces_an_embedded_nul_byte_in_a_recorded_value() {
        use crate::host::state::Record;
        let mut vars = serde_json::Map::new();
        vars.insert("q1".to_string(), serde_json::Value::String("x\0y".into()));
        let rec = Record {
            v: 1,
            seq: 1,
            ts: "2026-01-01T00:00:00.000Z".to_string(),
            ts_micros: None,
            user: "alice".to_string(),
            auth: "oidc".to_string(),
            dashboard: "quiz".to_string(),
            submit: "quiz_1".to_string(),
            id: "d".repeat(32),
            vars,
        };
        let csv = state_export_csv(&[rec]);
        assert!(
            !csv.as_bytes().contains(&0u8),
            "no raw NUL byte in the CSV output: {csv:?}"
        );
        assert!(
            csv.contains("x\u{FFFD}y"),
            "the value's own NUL is replaced with U+FFFD, not dropped: {csv:?}"
        );
    }
}

#[cfg(test)]
mod header_setup_tests {
    use super::header_setup;

    const SCRIPT: &str = "-- @title T\n-- @param region [All, North, O'Neil] = All\n-- @load spatial\nSELECT 1::METRIC;";

    #[test]
    fn binds_the_defaults_and_a_chosen_value() {
        assert_eq!(
            header_setup(SCRIPT, &[]).unwrap(),
            ["LOAD spatial;", "SET VARIABLE \"region\" = 'All';"]
        );
        let chosen = [("region".to_string(), "O'Neil".to_string())];
        assert_eq!(
            header_setup(SCRIPT, &chosen).unwrap()[1],
            "SET VARIABLE \"region\" = 'O''Neil';"
        );
    }

    #[test]
    fn refuses_an_unknown_parameter_or_value() {
        let e = header_setup(SCRIPT, &[("year".into(), "1".into())]).unwrap_err();
        assert!(e.contains("no parameter year"), "{e}");
        let e = header_setup(SCRIPT, &[("region".into(), "'; DROP".into())]).unwrap_err();
        assert!(e.contains("not one of its values"), "{e}");
    }
}
