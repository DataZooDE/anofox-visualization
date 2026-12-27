//! Headless, whole-dashboard rendering. Parses an annotated SQL script, runs
//! each panel's query through a caller-supplied [`DataProvider`] (e.g. escurel
//! over DuckDB/Arrow), renders every panel, and composes them into one gridded
//! SVG — no browser required.
//!
//! ```
//! use anofox_visualization::dashboard::{render_dashboard_svg, DashboardOptions, DataProvider};
//! # struct MyDb;
//! # impl DataProvider for MyDb {
//! #   fn execute(&mut self, _sql: &str) -> Result<(), String> { Ok(()) }
//! #   fn query(&mut self, _sql: &str) -> Result<Vec<(String, Vec<anofox_visualization::Value>)>, String> { Ok(vec![]) }
//! # }
//! let mut db = MyDb;
//! let svg = render_dashboard_svg(
//!     "SELECT week::XAXIS, sum(n)::BARCHART FROM t GROUP BY ALL",
//!     &mut db,
//!     &DashboardOptions::default(),
//! ).unwrap();
//! assert!(svg.starts_with("<svg"));
//! ```

use crate::format::escape_xml as esc;
use crate::format::Locale;
use crate::sql::contract_call;
use crate::theme::{hex, luminance, mix, DashboardChrome, ResolvedTheme, Rgb, ThemeSet, Variant};
use crate::{
    error_svg_at, render_with_at, roles, sql, svg_open, value_str, Column, Kind, Place,
    RenderOptions, Role, TableOpt,
};
use ggplot_rs::prelude::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// A data source for headless rendering. Implement this over your engine
/// (DuckDB, Arrow, …); the column order returned by [`query`](DataProvider::query)
/// must match the SELECT list order.
pub trait DataProvider {
    /// Run a setup statement (`CREATE`/`SET`/…) for effect.
    fn execute(&mut self, sql: &str) -> Result<(), String>;
    /// Run a query; return its columns as `(name, values)` in SELECT order.
    fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<Value>)>, String>;
}

/// Layout + theming options for [`render_dashboard_svg`].
pub struct DashboardOptions {
    /// Total dashboard width in px.
    pub width: u32,
    /// Default panels per row (each unspecified panel spans `12/columns`).
    pub columns: u32,
    /// Default panel height in px (override per panel with `::HEIGHT`).
    pub panel_height: u32,
    /// Gap between panels in px.
    pub gap: u32,
    /// Brand/primary colour for single-series marks (`None` = the theme's
    /// first palette colour).
    pub brand: Option<(u8, u8, u8)>,
    /// Theme spec used when the script sets no `::THEME` (a built-in name,
    /// `a+b`, or JSON — e.g. from `dashboard --theme`). `None` = `light`.
    pub theme: Option<String>,
    /// #1268: a theme the host resolved once (e.g. per tenant, with
    /// [`crate::theme::resolve_json`]) — used when the script sets no
    /// `::THEME`, instead of parsing `theme` on every render.
    pub theme_set: Option<Arc<ThemeSet>>,
    /// Which variant to draw when the theme follows the viewer (`auto`).
    pub variant: Variant,
    /// The dashboard's own `assets/` folder, canonicalized (#514 PR B) — a
    /// relative `::IMAGE`/`::IMAGE_DARK` source inlines from it as a `data:`
    /// URI ([`crate::image::resolve_relative`]); `None` draws the alt-text
    /// placeholder for every relative source, as PR A did for all of them.
    pub asset_root: Option<PathBuf>,
    /// Draw only these statements (plan indices, #764: one tab of a
    /// dashboard). Setup statements, chrome directives and inputs always
    /// run; `None` draws everything.
    pub only: Option<Vec<usize>>,
    /// One panel alone (#815: a chat card): no dashboard header, and every
    /// drawn statement spans the full width (`::COL`, `::COLUMNS` and a
    /// `::VIEW` group's width are ignored). Use with `only`.
    pub single: bool,
    /// #760: the host's tile basemap for `::MAPTILES` maps (`None`: none).
    pub basemap: Option<crate::Basemap>,
    /// What a viewer chose (#1578): a variable's lower-case name and its value
    /// as a SQL literal, bound where its input would bind its default.
    pub vars: std::collections::HashMap<String, String>,
}

impl Default for DashboardOptions {
    fn default() -> Self {
        DashboardOptions {
            width: 1200,
            columns: 2,
            panel_height: 320,
            gap: 16,
            brand: None,
            theme: None,
            theme_set: None,
            variant: Variant::Light,
            asset_root: None,
            only: None,
            single: false,
            basemap: None,
            vars: Default::default(),
        }
    }
}

/// The output column for planned index `i`: the column aliased `c{i}` (robust
/// when a `*` item expands to several columns), else the i-th column.
fn column_at(result: &[(String, Vec<Value>)], i: usize) -> Option<&(String, Vec<Value>)> {
    let key = format!("c{i}");
    result
        .iter()
        .find(|(n, _)| *n == key)
        .or_else(|| result.get(i))
}

/// Map a query result (columns in SELECT order) to typed [`Column`]s by the
/// role's output index.
fn columns_from_result(result: &[(String, Vec<Value>)], roles: &[(usize, Role)]) -> Vec<Column> {
    columns_named(result, roles, &[])
}

/// [`columns_from_result`], each measure named as the query names it
/// (`sum(x) AS "Revenue"` → "Revenue"; the plan's `names`), as in the browser.
fn columns_named(
    result: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    names: &[(usize, String)],
) -> Vec<Column> {
    roles
        .iter()
        .filter_map(|(i, role)| {
            column_at(result, *i).map(|(name, vals)| {
                // An ISO-date x axis becomes a datetime scale and a date
                // ::XLINE an x position, as in the browser
                // (`sql::columns_from_rows`).
                let vals = sql::coerce_for_role(*role, vals.clone());
                let name = names
                    .iter()
                    .find(|(j, _)| j == i)
                    .map_or_else(|| name.clone(), |(_, n)| n.clone());
                Column::new(name, *role, vals)
            })
        })
        .collect()
}

/// A panel's `::TITLE`: its first non-NULL value, trimmed; none when blank
/// ([`crate::title_value`], as `anofox_render` and the static pages, #246).
fn title_of(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)]) -> Option<String> {
    let (i, _) = roles.iter().find(|(_, r)| matches!(r, Role::Title))?;
    crate::title_value(&column_at(rows, *i)?.1)
}

/// #774: a panel's `::SUBTITLE`, like [`title_of`].
fn subtitle_of(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)]) -> Option<String> {
    let (i, _) = roles.iter().find(|(_, r)| matches!(r, Role::Subtitle))?;
    crate::title_value(&column_at(rows, *i)?.1)
}

/// The height a `::SUBTITLE` line adds under the title bar.
const SUBTITLE_H: f64 = 16.0;

/// A table panel's height for all its rows (#878): what [`table_svg`] draws
/// — title bar, header, a row per data row (taller with an in-cell
/// sparkline / sparkbar), and room for a totals row — so the layout gives it
/// no empty space below. Above the default panel height the table keeps its
/// "… n more rows" line instead.
fn table_natural_height(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)]) -> f64 {
    let nrow = rows.iter().map(|(_, v)| v.len()).max().unwrap_or(0) as f64;
    let spark = roles
        .iter()
        .any(|(_, r)| matches!(r, Role::Value(Kind::Sparkline | Kind::Sparkbar)));
    let row_h = if spark {
        crate::SPARKLINE_MIN_H + 6.0
    } else {
        22.0
    };
    let top = if title_of(rows, roles).is_some() {
        30.0
    } else {
        10.0
    } + if subtitle_of(rows, roles).is_some() {
        SUBTITLE_H
    } else {
        0.0
    };
    // a header past its 14 counted characters may wrap onto a second line
    let head = if rows.iter().any(|(n, _)| n.chars().count() > 14) {
        HEAD_LINE
    } else {
        0.0
    };
    (top + head + 30.0 + nrow * row_h + row_h + 6.0).max(80.0)
}

/// A table panel's height on a static page (#1345): all its rows, up to
/// [`STATIC_TABLE_MAX_PX`] (then its "… n more rows" line).
pub(crate) fn static_table_height(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    w: f64,
) -> u32 {
    // a title that wraps at this width adds its lines
    let extra = title_of(rows, roles)
        .map_or(0, |t| title_lines(&t, w - 24.0).len().saturating_sub(1)) as f64
        * 18.0;
    (table_natural_height(rows, roles) + extra)
        .min(STATIC_TABLE_MAX_PX)
        .ceil() as u32
}

/// About 60 plain rows: a static page is read, not scrolled through.
const STATIC_TABLE_MAX_PX: f64 = 1400.0;

/// #774: the `::SUBTITLE` line under a title bar (baseline 36), muted and
/// shortened with an ellipsis to the panel's width.
fn subtitle_svg(sub: &str, x: f64, w: f64, ropts: &RenderOptions) -> String {
    let t = &ropts.theme;
    let avail = (w - 2.0 * x).max(20.0);
    let mut text = sub.to_string();
    if ggplot_rs::render::text::text_width(&text, 11.5) > avail {
        while !text.is_empty()
            && ggplot_rs::render::text::text_width(&format!("{text}…"), 11.5) > avail
        {
            text.pop();
        }
        text = format!("{}…", text.trim_end());
    }
    let full = if text == sub {
        String::new()
    } else {
        format!("<title>{}</title>", esc(sub))
    };
    format!(
        "<text class=\"dp-subtitle\" x=\"{x}\" y=\"36\" font-family=\"{}\" font-size=\"11.5\" fill=\"{}\">{}{full}</text>",
        esc(&t.font.family),
        hex(t.colors.muted),
        esc(&text),
    )
}

/// Render a whole annotated SQL script to one composed SVG dashboard.
/// A statement that should draw a panel but draws nothing is left out
/// quietly; [`render_dashboard`] also says which ones (#1267).
pub fn render_dashboard_svg(
    script: &str,
    provider: &mut dyn DataProvider,
    opts: &DashboardOptions,
) -> Result<String, String> {
    render_dashboard(script, provider, opts).map(|r| r.svg)
}

/// A statement that should have drawn a panel and drew nothing (#1267).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedPanel {
    /// The statement's 0-based plan index (as [`DashboardOptions::only`]
    /// counts; `dashboard --lint` numbers it one higher).
    pub stmt: usize,
    /// Why it was left out: its query failed (the provider's error), or a
    /// layout role inside its SELECT made it a layout directive (#685).
    pub reason: String,
    /// Only its optional input (`-- @requires`) is missing: not a failure.
    pub optional: bool,
}

/// What [`render_dashboard`] drew, and what it left out.
#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub svg: String,
    /// Panels that are missing from `svg`, in script order — empty when every
    /// drawn statement got its panel. Statements hidden on purpose (another
    /// tab under [`DashboardOptions::only`], a false `::SHOW_IF`, a missing
    /// `-- @requires` input, a `::VIEW` alternative) are not listed.
    pub dropped: Vec<DroppedPanel>,
}

/// [`render_dashboard_svg`], plus the panels it couldn't draw — so a host
/// can log them or fail the render instead of shipping fewer panels than the
/// script has (#1267).
pub fn render_dashboard(
    script: &str,
    provider: &mut dyn DataProvider,
    opts: &DashboardOptions,
) -> Result<RenderOutput, String> {
    render_inner(script, provider, opts)
}

/// The document of `script` (a dashboard or a report already compiled to
/// its story) from results a page already ran: `results` is
/// `{"<statement SQL>": [rows…]}`, each row an object as DuckDB-Wasm returns
/// it (a statement without one counts as failed); `today` stands for
/// `-- @date today`. The typesetter module (#1479) and `dashboard edit`
/// (#1504) both build their pages from it.
pub fn doc_from_results(
    script: &str,
    results: &str,
    today: &str,
) -> Result<crate::report_pdf::Doc, String> {
    doc_from_results_in(script, results, today, None)
}

/// [`doc_from_results`] with the report's `assets/` folder (#1522: a host
/// that has the report's folder, `dashboard edit`, inlines its pictures).
pub fn doc_from_results_in(
    script: &str,
    results: &str,
    today: &str,
    asset_root: Option<std::path::PathBuf>,
) -> Result<crate::report_pdf::Doc, String> {
    struct Replay(serde_json::Map<String, serde_json::Value>);
    impl DataProvider for Replay {
        fn execute(&mut self, _sql: &str) -> Result<(), String> {
            Ok(())
        }
        fn query(&mut self, sql: &str) -> Result<Vec<(String, Vec<Value>)>, String> {
            let rows: Vec<serde_json::Map<String, serde_json::Value>> = self
                .0
                .get(sql.trim())
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .ok_or_else(|| "not run in this page".to_string())?;
            Ok(crate::sql::result_columns(&rows))
        }
    }
    let results = serde_json::from_str(results).unwrap_or_default();
    let o = DashboardOptions {
        asset_root,
        ..Default::default()
    };
    let mut doc = render_dashboard_doc(script, &mut Replay(results), &o)?;
    if doc
        .date
        .as_deref()
        .is_some_and(|d| d.eq_ignore_ascii_case("today"))
    {
        doc.date = Some(today.to_string());
    }
    Ok(doc)
}

/// A script as a document to typeset (#1468 R3): run as
/// [`render_dashboard`] runs it (`opts.only`, the theme), then read in
/// order — `::TAB` / `::SUBTAB` / `::SECTION` as parts and sections,
/// `::MARKDOWN` as prose, a `'caption'` text under the chart before it,
/// KPI tiles, `::TABLE`s as text, every other panel drawn at
/// [`crate::report_pdf::PDF_PX`]. The header gives the title block; what
/// the inputs were set to is a note at the top. The CLI's `out.pdf`, the
/// server's `/api/export/<d>.pdf` and scheduled reports use it.
/// A chart's size on a slide, in px (#1550): the content area's shape
/// (about 12 × 5.2 in), drawn so its 11 px text is about 12 pt when the chart
/// fills the slide's width.
pub(crate) const SLIDE_FIG_PX: (u32, u32) = (780, 335);

pub fn render_dashboard_doc(
    script: &str,
    provider: &mut dyn DataProvider,
    opts: &DashboardOptions,
) -> Result<crate::report_pdf::Doc, String> {
    use crate::report_pdf::{html_nodes, Block, Doc, KPI_PX, PDF_PX};
    let (steps, chrome, filters) = execute(script, provider, opts.only.as_deref(), &opts.vars);
    let compact = compact_flags(&steps);
    let set = chrome.resolve_over(opts.theme_set.as_deref(), opts.theme.as_deref())?;
    let theme = set.pick(opts.variant).clone();
    let tag = theme.locale.clone().unwrap_or_else(|| "en".into());
    let ropts = RenderOptions {
        brand: opts.brand,
        locale: Locale::from_tag(&tag).unwrap_or_default(),
        theme: Arc::new(theme),
        asset_root: opts.asset_root.clone(),
        basemap: opts.basemap.clone(),
        ..RenderOptions::default()
    };
    let meta = crate::host::serving::parse_dashboard_meta("", script);
    let head = crate::page::StoryHead::of(&meta);
    let c = &ropts.theme.colors;
    let hx = |r| {
        crate::theme::hex(r)
            .trim_start_matches('#')
            .to_ascii_uppercase()
    };
    let look = crate::report_pdf::Look {
        bg: hx(c.bg),
        ink: hx(c.ink),
        muted: hx(c.muted),
        line: hx(c.line),
        heading: hx(c.heading),
        accent: hx(c.accent),
        card: hx(c.card),
        font: ropts
            .theme
            .font
            .family
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(['\'', '"'])
            .to_string(),
    };
    let mut doc = Doc {
        look,
        title: meta.title.trim().to_string(),
        description: meta.description.clone(),
        author: head.author,
        date: head.date,
        r#abstract: head.r#abstract,
        slides: meta.format.as_deref() == Some("slides"),
        dropped: dropped_panels(&steps),
        paper: meta.paper.clone().unwrap_or_default(),
        reference_doc: meta.reference_doc.clone().unwrap_or_default(),
        lang: tag
            .split(['-', '_'])
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase(),
        ..Default::default()
    };
    if !filters.is_empty() {
        let text: Vec<String> = filters.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        doc.blocks
            .push(Block::Note(format!("Filtered: {}", text.join(" · "))));
    }
    // #1506 P3: speaker notes — the title slide's first, a statement's
    // after its own blocks (before the next statement's)
    if let Some(t) = meta.title_notes.clone() {
        doc.blocks.push(Block::SpeakerNotes(t));
    }
    let mut notes: Option<String> = None;
    let mut si = 0;
    while si < steps.len() {
        let step = &steps[si];
        si += 1;
        if let Some(t) = notes.take() {
            doc.blocks.push(Block::SpeakerNotes(t));
        }
        notes = step.panel.notes.clone();
        let (panel, roles) = (&step.panel, &step.panel.roles);
        let has = |f: &dyn Fn(&Role) -> bool| roles.iter().any(|(_, r)| f(r));
        let Ok(rows) = &step.rows else { continue };
        // a ::FIGURE (#661): its cells up to its ::ENDFIGURE, one picture
        if has(&|r| matches!(r, Role::FigureStart)) {
            let mut cells = Vec::new();
            while let Some(st) = steps.get(si) {
                let r = &st.panel.roles;
                if r.iter().any(|(_, r)| *r == Role::FigureStart) {
                    break;
                }
                si += 1;
                if r.iter().any(|(_, r)| *r == Role::FigureEnd) {
                    break;
                }
                if roles::is_directive_panel(r) {
                    continue;
                }
                cells.push(crate::figure::Cell {
                    name: st.panel.name.clone(),
                    zoom: None,
                    cols: st
                        .rows
                        .as_ref()
                        .map(|rows| columns_from_result(rows, r))
                        .unwrap_or_default(),
                    raw: st.rows.as_ref().ok().map(|rows| crate::figure::CellRows {
                        rows: rows.clone(),
                        roles: r.clone(),
                        names: st.panel.names.clone(),
                    }),
                });
            }
            let (fw, fh) = if doc.slides {
                SLIDE_FIG_PX
            } else {
                (PDF_PX, PDF_PX * 3 / 4)
            };
            let svg = crate::figure::render_with_title(
                &columns_from_result(rows, roles),
                &cells,
                fw,
                fh,
                &ropts,
            )
            .unwrap_or_else(|e| error_svg_at(Place::Doc, &e.to_string(), PDF_PX));
            #[cfg(feature = "pdf")]
            if panel.editable && doc.slides {
                let why = "it is a figure of several panels".into();
                let at = doc.blocks.len();
                doc.native
                    .push((at, crate::native_chart::Native::Picture(why)));
            }
            doc.blocks.push(Block::Figure {
                svg,
                caption: Vec::new(),
                name: panel.name.clone(),
                kpi: false,
            });
            continue;
        }
        if roles::is_directive_panel(roles)
            && !has(&|r| matches!(r, Role::Tab | Role::SubTab | Role::Section | Role::Label))
        {
            continue;
        }
        // a contract plot call: one figure per result row
        if let Some(cp) = &panel.contract {
            let (cw, ch) = if doc.slides {
                SLIDE_FIG_PX
            } else {
                (PDF_PX, 300)
            };
            // #1520: its `-- @name` (a chunk's `label: fig-…`) on the first
            // figure, the cross-references' target
            let mut name = panel.name.clone();
            for (_, r) in contract_call::render_rows_opts(cp, &json_rows(rows), cw, ch, &ropts) {
                if let Ok(svg) = r {
                    #[cfg(feature = "pdf")]
                    if panel.editable && doc.slides {
                        let why = "it is a statistics plot".into();
                        let at = doc.blocks.len();
                        doc.native
                            .push((at, crate::native_chart::Native::Picture(why)));
                    }
                    doc.blocks.push(Block::Figure {
                        svg,
                        caption: Vec::new(),
                        name: name.take(),
                        kpi: false,
                    });
                }
            }
            continue;
        }
        let tab = roles
            .iter()
            .find(|(_, r)| matches!(r, Role::Tab | Role::SubTab))
            .and_then(|(i, r)| Some((*r, value_str(column_at(rows, *i)?.1.first()?))));
        // #1521: the slide the heading starts — its layout and subtitle
        if let (Some(a), Some(_)) = (&panel.slide, &tab) {
            let a = crate::shapes::attrs(a);
            let get = |k: &str| a.get(k).map(str::to_string).filter(|v| !v.is_empty());
            // #1522: pictures from the report's assets/, as data: URIs
            let root = opts.asset_root.as_deref();
            let pic = |k: &str| get(k).and_then(|src| image_href(&src, root));
            doc.blocks.push(Block::Slide {
                layout: get("layout"),
                subtitle: get("subtitle"),
                picture: pic("picture"),
                background: pic("background-image"),
                position: get("picture-position"),
            });
        }
        match tab {
            Some((Role::Tab, t)) => {
                // #1468 R5: `-- @appendix` — a part the document doesn't number
                doc.blocks.push(if panel.appendix {
                    Block::Appendix(t)
                } else {
                    Block::Part(t)
                });
                continue;
            }
            Some((_, t)) => {
                doc.blocks.push(Block::Section(t));
                continue;
            }
            None => {}
        }
        if has(&|r| matches!(r, Role::Section)) || (roles.len() == 1 && roles[0].1 == Role::Label) {
            doc.blocks
                .push(Block::Section(first_text(rows).unwrap_or_default()));
            continue;
        }
        if crate::track::is_track(roles) {
            continue;
        }
        if let Some(md) = markdown_text(rows, roles) {
            // #1516: the document draws its own columns (raw block kept)
            let html = markdown_html_doc(&md, rows, &ropts);
            // a caption goes under the chart right before it
            // (#1520: also a contract plot call's)
            let prev_chart = si >= 2 && {
                let prev = &steps[si - 2];
                prev.rows.as_ref().is_ok_and(|r| {
                    prev.panel.contract.is_some() || is_chart(r, &prev.panel.roles, &ropts)
                })
            };
            if caption_text(rows, roles).is_some() && prev_chart {
                if let Some(Block::Figure { caption, .. }) = doc.blocks.last_mut() {
                    caption.extend(html_nodes(&html));
                    continue;
                }
            }
            // #1468 R5: a ::CALLOUT box stays a box (note, success, warning)
            if let Some((i, _)) = roles.iter().find(|(_, r)| matches!(r, Role::Callout)) {
                let v = column_at(rows, *i)
                    .and_then(|c| c.1.first().map(value_str))
                    .unwrap_or_default();
                doc.blocks.push(Block::Callout {
                    kind: crate::roles::callout_kind(&v).to_string(),
                    title: title_of(rows, roles),
                    nodes: html_nodes(&html),
                });
                continue;
            }
            doc.blocks.push(Block::Prose(
                title_of(rows, roles),
                column_html(
                    shape_pictures(html_nodes(&html), opts.asset_root.as_deref()),
                    rows,
                    &ropts,
                ),
            ));
            continue;
        }
        if has(&|r| matches!(r, Role::Table | Role::PagedTable)) {
            doc.blocks.push(Block::Table {
                text: table_text(rows, roles, &ropts),
                name: panel.name.clone(),
            });
            continue;
        }
        // the ::TRACKs right after a chart, under it
        let mut tracks = Vec::new();
        while let Some(st) = steps
            .get(si)
            .filter(|st| crate::track::is_track(&st.panel.roles))
        {
            if let Ok(r) = &st.rows {
                tracks.push((columns_from_result(r, &st.panel.roles), 0));
            }
            si += 1;
        }
        let cols = columns_from_result(rows, roles);
        let at = si - 1 - tracks.len();
        let tile =
            crate::kpi::Kpi::from_columns(&cols, &ropts.for_panel(&cols).locale, compact[at])
                .filter(|k| !k.text_card);
        // a tile as tall as its wrapped label needs, as the poster sizes it
        let (w, h) = match &tile {
            Some(k) => (KPI_PX.0, (k.height_in(KPI_PX.0 as f64).max(96.0)) as u32),
            // #1550: on slides a chart is drawn at the content area's shape
            // and at a size where its text reads at about 12 pt when it
            // fills the slide's width
            None if doc.slides => SLIDE_FIG_PX,
            None => (PDF_PX, 300),
        };
        let kpi = tile.is_some();
        let svg = render_panel_doc_svg(
            rows,
            roles,
            &panel.names,
            w as f64,
            h as f64,
            &ropts,
            false,
            &tracks,
            TableDirectives::default(),
            compact[at],
        );
        #[cfg(feature = "pdf")]
        if panel.editable && doc.slides && !kpi {
            use crate::native_chart::{of, Native};
            let native = if tracks.is_empty() {
                of(&columns_named(rows, roles, &panel.names), &ropts)
            } else {
                Native::Picture("::TRACK rows under it can't be shown in one".into())
            };
            doc.native.push((doc.blocks.len(), native));
        }
        doc.blocks.push(Block::Figure {
            svg,
            caption: Vec::new(),
            name: panel.name.clone(),
            kpi,
        });
    }
    if let Some(t) = notes {
        doc.blocks.push(Block::SpeakerNotes(t));
    }
    Ok(doc)
}

/// #1063: `(name, value)` of an input default's `SET VARIABLE "name" = …`,
/// for the "Filtered:" line of a static render (quotes stripped).
fn filter_of(set: &str) -> Option<(String, String)> {
    let rest = set.strip_prefix("SET VARIABLE ")?;
    let (name, value) = rest.split_once(" = ")?;
    let unquote = |s: &str, q: char| {
        let s = s.trim();
        s.strip_prefix(q)
            .and_then(|t| t.strip_suffix(q))
            .map(|t| t.replace(&format!("{q}{q}"), &q.to_string()))
            .unwrap_or_else(|| s.to_string())
    };
    let value = unquote(value, '\'');
    Some((
        unquote(name, '"'),
        if value.is_empty() {
            "(all)".into()
        } else {
            value
        },
    ))
}

/// One executed statement of the script (phase 1).
struct Step {
    /// The statement's plan index.
    idx: usize,
    panel: sql::Panel,
    rows: Result<Vec<(String, Vec<Value>)>, String>,
}

/// #946: the tiles a published site's page draws under this dashboard's
/// `::MAPTILES` maps, so `dashboard --site --basemap` can write them into the
/// site (nothing loads from the tile source at view time). The script runs
/// as the static render runs it (inputs at their defaults); each tiled map is
/// sized as the page sizes it — a render width of 100 px per ::COL unit
/// (300–1200), its ::HEIGHT (a window share at 700 and 900 px high), else
/// the map's own aspect — and every size's tiles are kept. A view the reader
/// zooms or pans to past these stays without tiles.
pub fn site_map_tiles(
    script: &str,
    provider: &mut dyn DataProvider,
    attribution: &str,
    max_zoom: u32,
) -> Vec<(u32, u32, u32)> {
    let (steps, _, _) = execute(script, provider, None, &Default::default());
    let opts = RenderOptions {
        basemap: Some(crate::Basemap {
            attribution: attribution.to_string(),
            tiles: Arc::new(|_, _, _| None),
            max_zoom,
        }),
        ..RenderOptions::default()
    };
    let mut out = std::collections::BTreeSet::new();
    let mut height: Option<crate::height::PanelHeight> = None;
    for step in &steps {
        let roles = &step.panel.roles;
        if roles.iter().any(|(_, r)| *r == Role::Height) {
            height = height_of(&step.rows, roles);
            continue;
        }
        let pending = height.take();
        if !roles.iter().any(|(_, r)| *r == Role::MapTiles) {
            continue;
        }
        let Ok(rows) = &step.rows else { continue };
        let cols = columns_from_result(rows, roles);
        for w in (300..=1200).step_by(100) {
            let hs: Vec<u32> = match pending {
                Some(h @ crate::height::PanelHeight::Window(_)) => {
                    vec![h.px(w as f64, 700.0), h.px(w as f64, 900.0)]
                }
                Some(h) => vec![h.px(w as f64, crate::height::REFERENCE_WINDOW_H)],
                // the page's mapHeight(): the drawn box's aspect, a little
                // room for the legend, within 220…640 px (300 when unknown)
                None => {
                    let ar = crate::map::view_bounds(&cols, &RenderOptions::default(), 0, 0)
                        .map(|[x0, x1, y0, y1]| (y1 - y0) / (x1 - x0))
                        .filter(|a| a.is_finite() && *a > 0.0)
                        .unwrap_or(0.0);
                    let wf = w as f64;
                    let h = if ar > 0.0 {
                        (wf * ar * 1.1)
                            .max(220.0)
                            .min((wf * 1.1).max(320.0))
                            .min(640.0)
                    } else {
                        300.0
                    };
                    vec![h.round() as u32]
                }
            };
            for h in hs {
                out.extend(crate::map_tiles_needed(&cols, w, h, &opts));
            }
        }
    }
    out.into_iter().collect()
}

/// The first cell of a result as text.
fn first_text(rows: &[(String, Vec<Value>)]) -> Option<String> {
    rows.first().and_then(|(_, v)| v.first()).map(value_str)
}

/// The first row's cell of the column carrying `role`: a layout statement
/// may set both `::SPAN` and `::HEIGHT` (#1286), each from its own column.
fn role_text(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)], role: Role) -> Option<String> {
    let (i, _) = roles.iter().find(|(_, r)| *r == role)?;
    rows.get(*i).and_then(|(_, v)| v.first()).map(value_str)
}

/// The `::HEIGHT` a layout statement sets, from its own column (#1286).
fn height_of(
    step_rows: &Result<Vec<(String, Vec<Value>)>, String>,
    roles: &[(usize, Role)],
) -> Option<crate::height::PanelHeight> {
    step_rows
        .as_ref()
        .ok()
        .and_then(|r| role_text(r, roles, Role::Height))
        .and_then(|t| crate::height::PanelHeight::parse(&t))
}

/// Run a `::SHOW_IF` condition statement at plan index `idx` (#515): the
/// first row's cell of its `Role::ShowIf` column, through
/// [`sql::condition::holds`]. `false` for a query error, no row, no such
/// column or a non-`TRUE` value (fail closed) — the same rule everywhere.
fn show_if_holds(
    provider: &mut dyn DataProvider,
    cond_src: &[(String, Vec<(usize, Role)>)],
    idx: usize,
) -> bool {
    let Some((sql, roles)) = cond_src.get(idx) else {
        return false;
    };
    let Some((i, _)) = roles.iter().find(|(_, r)| *r == Role::ShowIf) else {
        return false;
    };
    provider
        .query(sql)
        .ok()
        .and_then(|rows| column_at(&rows, *i).and_then(|(_, vals)| vals.first().cloned()))
        .is_some_and(|v| sql::condition::holds(Some(&v)))
}

/// Run the script in order (setup for effect, panels queried) and collect
/// the dashboard chrome directives — so a `::THEME` anywhere applies to every
/// panel.
fn execute(
    script: &str,
    provider: &mut dyn DataProvider,
    only: Option<&[usize]>,
    chosen: &std::collections::HashMap<String, String>,
) -> (Vec<Step>, DashboardChrome, Vec<(String, String)>) {
    let mut filters: Vec<(String, String)> = Vec::new();
    // #517 S1: a dashboard reading `viewer_state` (read-back, S3) or
    // carrying `::SUBMIT` gets the server's own temps, empty — see
    // `lint::check_opts`'s matching injection and
    // `sql::script_needs_viewer_state`'s doc comment. Skipped when a real
    // (non-temp) `viewer_state`/`viewer_state_latest` already exists on
    // this connection, which seeding ours would otherwise shadow (review
    // of #530 #5).
    if sql::script_needs_viewer_state(script) {
        let shadows_a_real_table = provider
            .query(sql::viewer_state_exists_probe_sql())
            .ok()
            .and_then(|cols| cols.first().and_then(|(_, vals)| vals.first()?.as_f64()))
            .is_some_and(|n| n > 0.0);
        if !shadows_a_real_table {
            for stmt in sql::viewer_state_setup_statements() {
                let _ = provider.execute(stmt);
            }
        }
    }
    let mut chrome = DashboardChrome::default();
    let mut steps = Vec::new();
    let mut sections = sql::requires::Sections::default();
    // A static (non-interactive) render shows only a ::VIEW group's first
    // shown alternative (#214) — the other alternatives' non-setup
    // statements never even reach a query.
    let mut view_pick = sql::views::StaticPick::default();
    // `::GUIDE_STEP` (#516): each group's running count of shown markers
    // (keyed by `StepAt::group`), so a marker's own `SET VARIABLE` binds
    // the right 1-based step number as the script runs — "of N" (the
    // group's total) isn't known yet at this point; `render_inner` fixes
    // the heading text up afterwards, once every step has been collected.
    let mut step_n: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
    let plan = sql::plan(script);
    // `::SHOW_IF` (#515): each condition statement's own SQL + roles, kept
    // alongside the plan so a later statement's `show_if` indices can run
    // (and cache) that condition on demand — a condition is itself a
    // directive (`renders() == false`) and never reaches a query any other
    // way below.
    let cond_src: Vec<(String, Vec<(usize, Role)>)> = plan
        .iter()
        .map(|p| (p.sql.clone(), p.roles.clone()))
        .collect();
    let mut cond_cache: std::collections::HashMap<usize, bool> = std::collections::HashMap::new();
    for (idx, panel) in plan.into_iter().enumerate() {
        // #764: one tab only — every other drawn statement is left out
        // (setup, chrome directives and inputs still run: they shape the rest).
        if let Some(only) = only {
            let keep = panel.setup
                || only.contains(&idx)
                || panel
                    .roles
                    .iter()
                    .any(|(_, r)| roles::is_chrome_directive(*r))
                || crate::inputs::input_kind(&panel.roles).is_some();
            if !keep {
                continue;
            }
        }
        // Skip any non-setup statement whose `::SHOW_IF` conditions don't
        // all hold, before the `-- @requires` / `::VIEW` checks below (a
        // hidden statement never even reaches those).
        if !panel.setup
            && !panel.show_if.is_empty()
            && !panel.show_if.iter().all(|&c| {
                *cond_cache
                    .entry(c)
                    .or_insert_with(|| show_if_holds(provider, &cond_src, c))
            })
        {
            continue;
        }
        // A ::TAB / ::VIEW alternative whose `-- @requires` input is missing
        // is hidden: none of its panels are drawn (the tabs themselves are
        // flattened here).
        let hidden = sections.step(&panel, |reqs| {
            sql::requires::check(reqs, |q, _| {
                let cols = provider.query(q)?;
                Ok(cols
                    .into_iter()
                    .map(|(name, vals)| {
                        let v = vals
                            .first()
                            .filter(|v| !matches!(v, Value::Na))
                            .map(value_str);
                        (name, v)
                    })
                    .collect())
            })
            .missing
        });
        if hidden.is_some() || view_pick.drop_panel(&panel) {
            continue;
        }
        if panel.setup {
            provider.execute(&panel.sql).ok();
            continue;
        }
        let chrome_role = panel
            .roles
            .iter()
            .map(|(_, r)| *r)
            .find(|r| roles::is_chrome_directive(*r));
        if let Some(r) = chrome_role {
            // The first row's cells (an ::ASOF also reads its 'stale=…' cell).
            let cells = provider
                .query(&panel.sql)
                .map(|cols| cols.iter().map(|(_, v)| v.first().map(value_str)).collect())
                .unwrap_or_default();
            chrome.apply_row(r, cells);
            continue;
        }
        // An input renders nothing headless, but its default value is bound
        // (`SET VARIABLE`) so downstream getvariable() panels read it — the
        // same default the browser picks on first load.
        if crate::inputs::input_kind(&panel.roles).is_some() {
            if let Ok(rows) = provider.query(&panel.sql) {
                for set in crate::inputs::panel_defaults(&panel.roles, &rows) {
                    let set = sql::vars::set_variable_name(&set)
                        .and_then(|n| {
                            let value = chosen.get(&n.to_lowercase())?;
                            Some(crate::host::serving::set_variable(&n, value))
                        })
                        .unwrap_or(set);
                    if provider.execute(&set).is_ok() {
                        filters.extend(filter_of(&set));
                    }
                }
            }
            continue;
        }
        // `::GUIDE_STEP` (#516, decision 8): the static output flattens the
        // stepper — each step is drawn in order, gates ignored. Bind this
        // step's 1-based number (among the ones shown so far) before its
        // own panels run, exactly like an input's default.
        if let Some(s) = panel.step.as_ref().filter(|s| s.marker) {
            let n = step_n.entry(s.group).or_insert(0);
            *n += 1;
            provider
                .execute(&crate::host::serving::set_variable(&s.var, &n.to_string()))
                .ok();
        }
        let has = |f: &dyn Fn(&Role) -> bool| panel.roles.iter().any(|(_, r)| f(r));
        // ::TOTALS is kept for the next table (#226), like the other layout
        // directives below, so its value reaches render_inner as a Step. A
        // surviving (default-alternative) ::VIEW marker is kept too, so
        // render_inner can apply its group's pending ::COL width (#214) —
        // it never draws a box itself (see render_inner's own check).
        // ::GROUP / ::ENDGROUP are kept too (#405): a ::GROUP's own
        // ::KPI_SIZE cascades onto its tiles (render_inner's compact_flags),
        // though neither ever draws a box itself (same comment as above).
        // A `::GUIDE_STEP` marker is kept too, so `render_inner` can draw its
        // "Step n of N · Label" heading (decision 8) — it never draws a box
        // itself either. So is a ::TAB / ::SUBTAB marker: the static output
        // draws every tab, each under its name (#1100: without the names two
        // tabs read as one view).
        let layout = has(&|r| {
            matches!(
                r,
                Role::Columns
                    | Role::Span
                    | Role::Height
                    | Role::Section
                    | Role::TableOpt(TableOpt::Totals)
                    | Role::TableOpt(TableOpt::TrendNeutral)
                    | Role::TableOpt(TableOpt::HiddenColumns)
                    | Role::Empty
                    | Role::View
                    | Role::GroupStart
                    | Role::GroupEnd
                    | Role::FigureStart
                    | Role::FigureEnd
                    | Role::GuideStep
                    | Role::Tab
                    | Role::SubTab
            )
        });
        if roles::is_directive_panel(&panel.roles) && !layout {
            continue; // inputs, downloads, tabs, reload, …
        }
        // #818: no rows come back as no columns; give each role its (empty)
        // column, so a KPI draws its "–" tile instead of a blank card.
        let rows = provider.query(&panel.sql).map(|r| {
            if r.is_empty() {
                let mut ix: Vec<usize> = panel.roles.iter().map(|(i, _)| *i).collect();
                ix.sort_unstable();
                ix.dedup();
                ix.into_iter()
                    .map(|i| (format!("c{i}"), Vec::new()))
                    .collect()
            } else {
                r
            }
        });
        // #682: an editable ::DIAGRAM binds its graph variable (its rows'
        // own graph) for the panels after it.
        if let Ok(r) = &rows {
            let cols = columns_from_result(r, &panel.roles);
            if let Some(set) = crate::diagram_edit::default_set(&panel.roles, &panel.names, &cols) {
                provider.execute(&set).ok();
            }
        }
        steps.push(Step { idx, panel, rows });
    }
    // #1421: 'acme+dark'::THEME reads themes/acme.json
    chrome.load_custom_themes(|q| {
        let cols = provider.query(q).ok()?;
        cols.first().and_then(|(_, v)| v.first()).map(value_str)
    });
    (steps, chrome, filters)
}

/// Each step's effective `::KPI_SIZE` (#405): `true` once the tile itself,
/// or the `::GROUP` box it's in, is `'compact'` — a tile's own value wins.
/// `::GROUP` / `::ENDGROUP` advance the state; they are never tiles
/// themselves. An unparsable or missing value defaults to 'normal'
/// (`dashboard --lint` warns on the former separately).
fn compact_flags(steps: &[Step]) -> Vec<bool> {
    let mut group = false;
    steps
        .iter()
        .map(|st| {
            let roles = &st.panel.roles;
            let Ok(rows) = &st.rows else { return group };
            let cols = columns_from_result(rows, roles);
            if roles.iter().any(|(_, r)| *r == Role::GroupStart) {
                group = crate::kpi::kpi_size_of(&cols).unwrap_or(false);
                false
            } else if roles.iter().any(|(_, r)| *r == Role::GroupEnd) {
                group = false;
                false
            } else {
                crate::kpi::kpi_size_of(&cols).unwrap_or(group)
            }
        })
        .collect()
}

/// The steps that should draw a panel and won't (#1267): a panel whose query
/// failed, or one whose own SELECT carries a layout role (`render_inner`
/// takes it for that directive, #685). A failed directive is not a panel.
fn dropped_panels(steps: &[Step]) -> Vec<DroppedPanel> {
    steps
        .iter()
        .filter_map(|st| {
            let reason = match &st.rows {
                Err(e) if !roles::is_directive_panel(&st.panel.roles) => {
                    format!("query failed: {e}")
                }
                _ => roles::inline_layout_message(&st.panel.roles)?,
            };
            let optional = !(st.panel.requires.is_empty() && st.panel.tab_requires.is_empty())
                && st
                    .rows
                    .as_ref()
                    .is_err_and(|e| sql::is_missing_input_error(e));
            Some(DroppedPanel {
                stmt: st.idx,
                reason,
                optional,
            })
        })
        .collect()
}

fn render_inner(
    script: &str,
    provider: &mut dyn DataProvider,
    opts: &DashboardOptions,
) -> Result<RenderOutput, String> {
    let (steps, chrome, filters) = execute(script, provider, opts.only.as_deref(), &opts.vars);
    let dropped = dropped_panels(&steps);
    let compact = compact_flags(&steps);
    // `::GUIDE_STEP` (#516): `steps` only ever holds what `execute()` kept
    // shown, so its total marker count per group ("of N") is known now —
    // unlike `execute()`'s own pass, which can't see past the current
    // statement.
    let shown_panels: Vec<&sql::Panel> = steps.iter().map(|s| &s.panel).collect();
    let mut static_steps = sql::steps::StaticSteps::new(&shown_panels);
    let set = chrome.resolve_over(opts.theme_set.as_deref(), opts.theme.as_deref())?;
    let theme = set.pick(opts.variant).clone();
    let locale = theme
        .locale
        .as_deref()
        .and_then(Locale::from_tag)
        .unwrap_or_default();
    let t = &theme;
    // #536: this dashboard's own `-- @markdown_style` default, read once —
    // every ::MARKDOWN panel without its own ::MARKDOWN_STYLE (and without
    // ::CALLOUT, which always draws 'callout') falls back to it.
    let md_default = crate::host::serving::parse_dashboard_meta("", script).markdown_style;
    let ropts = RenderOptions {
        brand: opts.brand,
        theme: Arc::new(theme.clone()),
        locale,
        asset_root: opts.asset_root.clone(),
        basemap: opts.basemap.clone(),
        ..RenderOptions::default()
    };

    let pad = opts.gap as f64;
    let gap = opts.gap as f64;
    let content_w = opts.width as f64 - 2.0 * pad;
    // #816: narrower than a phone breakpoint (an export for a chat), one
    // column as the page's phone layout.
    let narrow = opts.width < NARROW;
    let one_col = opts.single || narrow;
    let mut columns = if one_col { 1 } else { opts.columns.max(1) };
    let mut default_span = (12 / columns).max(1);

    // A placed panel: (x, y, w, h, nested svg fragment positioned at x, y).
    let mut placed: Vec<(f64, f64, f64, f64, String, PanelChrome)> = Vec::new();
    // Full-width headings (no card): nested svg fragments.
    let mut headings: Vec<String> = Vec::new();
    let mut x = pad;
    let mut row_y = pad;
    let mut row_h = 0.0f64;
    let mut row_units = 0u32;
    let mut next_span = 0u32;
    // #940: pixels, a ratio of the panel's width, or a share of the window.
    let mut next_height: Option<crate::height::PanelHeight> = None;
    let height_at = |h: Option<crate::height::PanelHeight>, w: f64| {
        h.map(|h| h.px(w, crate::height::REFERENCE_WINDOW_H) as f64)
    };
    // A ::TOTALS value for the next panel — a table reads it (#226); like the
    // browser's nextTableOpts, any next panel consumes it.
    let mut next_totals: Option<String> = None;
    let mut next_trend_neutral: Option<String> = None; // ::TREND_NEUTRAL (#1432)
    let mut next_hidden_columns: Option<String> = None; // ::HIDDEN_COLUMNS (#1431)
                                                        // An ::EMPTY message for the next panel (#818), consumed the same way.
    let mut next_empty: Option<String> = None;
    // A ::VIEW group's width (#214): a ::COL pending when the group's
    // (surviving) marker is reached sets it; absent one, the group spans
    // the full row. `current_group_span` is `(group id, width)` for
    // whichever group the panel just placed belongs to, so it is cleared —
    // not leaked onto later, non-view panels — the moment a step's own
    // group no longer matches.
    let mut current_group_span: Option<(usize, u32)> = None;

    // The dashboard header (::DASHBOARD_TITLE / ::BRAND / ::LOGO).
    if let Some((svg, h)) = header_svg(t, pad, row_y, content_w, narrow).filter(|_| !opts.single) {
        headings.push(svg);
        row_y += h + gap;
    }
    // #1063: a static picture has no input to look at — say what it's
    // filtered by (each input's value as drawn), so a PDF, chat card or
    // report doesn't pass one region's numbers off as the whole
    if !filters.is_empty() && !opts.single {
        let text: Vec<String> = filters.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        headings.push(format!(
            "<text class=\"dp-filters\" x=\"{pad:.1}\" y=\"{:.1}\" font-family=\"{}\" font-size=\"11.5\" fill=\"{}\">Filtered: {}</text>",
            row_y + 12.0,
            esc(&t.font.family),
            hex(t.colors.muted),
            esc(&text.join(" · ")),
        ));
        row_y += 18.0 + gap / 2.0;
    }

    // A CSS grid: 12 spans fill content_w exactly (#1040).
    let unit_w = (content_w + gap) / 12.0;
    let new_row = |row_y: &mut f64, row_h: &mut f64, x: &mut f64, row_units: &mut u32| {
        *row_y += *row_h + gap;
        *row_h = 0.0;
        *x = pad;
        *row_units = 0;
    };

    // KPI tiles (not text cards), for the KPI strip.
    let tiles: Vec<Option<crate::kpi::Kpi>> = steps
        .iter()
        .enumerate()
        .map(|(si, st)| {
            let rows = st.rows.as_ref().ok()?;
            if st.panel.contract.is_some() {
                return None;
            }
            let cols = columns_from_result(rows, &st.panel.roles);
            crate::kpi::Kpi::from_columns(&cols, &ropts.for_panel(&cols).locale, compact[si])
                .filter(|k| !k.text_card)
        })
        .collect();
    // A run of >= 2 consecutive KPI tiles (a ::GROUP of KPIs, or the
    // browser's auto-strip) shares one row, split evenly (≤ 6 per row):
    // (tiles left, tiles per row, tile width, tile height).
    let mut strip: Option<(usize, usize, f64, f64)> = None;
    // Steps drawn as ::TRACKs under the chart before them.
    let mut consumed = std::collections::HashSet::new();

    for (si, step) in steps.iter().enumerate() {
        if consumed.contains(&si) {
            continue;
        }
        let panel = &step.panel;
        let roles = &panel.roles;
        let has = |r: &dyn Fn(&Role) -> bool| roles.iter().any(|(_, role)| r(role));
        let num = || {
            step.rows.as_ref().ok().and_then(|rows| {
                rows.first()
                    .and_then(|(_, v)| v.first())
                    .and_then(|v| v.as_f64())
            })
        };

        // Entering/leaving a ::VIEW group (#214): a group's width must not
        // leak onto a later panel once we're no longer in the group that
        // set it (whether that group's statements simply ran out, or this
        // step belongs to a different one).
        if current_group_span.is_some_and(|(g, _)| Some(g) != panel.view.as_ref().map(|v| v.group))
        {
            current_group_span = None;
        }
        // The (surviving, default-alternative) ::VIEW marker itself never
        // draws a box — it only sets its group's width: a ::COL pending
        // when the group opens, else the full row (12).
        if has(&|r| matches!(r, Role::View)) {
            if let Some(v) = &panel.view {
                current_group_span = Some((
                    v.group,
                    if next_span == 0 || one_col {
                        12
                    } else {
                        next_span.clamp(1, 12)
                    },
                ));
            }
            next_span = 0;
            continue;
        }
        // A panel inside a tracked ::VIEW group takes its group's width,
        // unless it sets its own (an inner ::COL is a deliberate escape
        // hatch, not the common case).
        if next_span == 0 {
            if let Some((g, w)) = current_group_span {
                if panel.view.as_ref().is_some_and(|v| v.group == g) {
                    next_span = w;
                }
            }
        }

        // ::GROUP / ::ENDGROUP (#405): kept only so compact_flags can read a
        // box's ::KPI_SIZE; neither draws anything here (no box: the static
        // renderer packs a run of tiles directly into a strip).
        if has(&|r| matches!(r, Role::GroupStart | Role::GroupEnd | Role::FigureEnd)) {
            continue;
        }
        // Directives that don't render a box.
        if has(&|r| matches!(r, Role::Columns)) {
            if let Some(n) = num().filter(|_| !one_col) {
                if n >= 1.0 {
                    columns = n as u32;
                    default_span = (12 / columns).max(1);
                }
            }
            continue;
        }
        // `SELECT 12 ::SPAN, 680 ::HEIGHT;` sets both (#1286).
        if has(&|r| matches!(r, Role::Span | Role::Height)) {
            if has(&|r| matches!(r, Role::Span)) && !one_col {
                next_span = step
                    .rows
                    .as_ref()
                    .ok()
                    .and_then(|r| role_text(r, roles, Role::Span))
                    .and_then(|t| t.trim().parse::<f64>().ok())
                    .unwrap_or(0.0) as u32;
            }
            if has(&|r| matches!(r, Role::Height)) {
                next_height = height_of(&step.rows, roles);
            }
            continue;
        }
        if has(&|r| matches!(r, Role::TableOpt(TableOpt::HiddenColumns))) {
            next_hidden_columns = step
                .rows
                .as_ref()
                .ok()
                .and_then(|r| first_text(r))
                .filter(|s| !s.trim().is_empty());
            continue;
        }
        if has(&|r| matches!(r, Role::TableOpt(TableOpt::TrendNeutral))) {
            next_trend_neutral = step
                .rows
                .as_ref()
                .ok()
                .and_then(|r| first_text(r))
                .filter(|s| !s.trim().is_empty());
            continue;
        }
        if has(&|r| matches!(r, Role::TableOpt(TableOpt::Totals))) {
            // the first cell, one surrounding '"' stripped (as the browser)
            next_totals = step
                .rows
                .as_ref()
                .ok()
                .and_then(|r| first_text(r))
                .map(|s| {
                    let s = s.as_str();
                    let s = s.strip_prefix('"').unwrap_or(s);
                    s.strip_suffix('"').unwrap_or(s).to_string()
                })
                .filter(|s| !s.is_empty());
            continue;
        }
        if has(&|r| matches!(r, Role::Empty)) {
            next_empty = step
                .rows
                .as_ref()
                .ok()
                .and_then(|r| first_text(r))
                .filter(|s| !s.trim().is_empty());
            continue;
        }
        // every later panel (also a failed one) consumes the value
        let totals_spec = next_totals.take();
        let trend_neutral_spec = next_trend_neutral.take();
        let hidden_columns_spec = next_hidden_columns.take();
        let empty_spec = next_empty.take();
        let rows = match &step.rows {
            Ok(r) => r,
            Err(_) => continue,
        };

        // A contract plot call → one panel per result row (GROUP BY key).
        if let Some(cp) = &panel.contract {
            let span = if next_span == 0 {
                default_span
            } else {
                next_span.clamp(1, 12)
            };
            let cw = (unit_w * span as f64) - gap;
            let ch = height_at(next_height, cw).unwrap_or(opts.panel_height as f64);
            next_span = 0;
            next_height = None;
            let title = title_of(rows, roles).unwrap_or_default();
            let maps = json_rows(rows);
            let title_h = 26.0;
            let body_h = (ch - title_h).max(30.0);
            // #1520: 'caption'::MARKDOWN_STYLE texts right after it go under
            // its last plot, as under a chart (#692)
            let mut captions: Vec<String> = Vec::new();
            for (j, st) in steps.iter().enumerate().skip(si + 1) {
                let Some((text, rows)) = st
                    .rows
                    .as_ref()
                    .ok()
                    .and_then(|rows| Some((caption_text(rows, &st.panel.roles)?, rows)))
                else {
                    break;
                };
                captions.push(markdown_fill(&text, rows, &ropts.locale));
                consumed.insert(j);
            }
            let cap_h = captions_height(&captions, cw);
            let plots =
                contract_call::render_rows_opts(cp, &maps, cw as u32, body_h as u32, &ropts);
            let last = plots.len().saturating_sub(1);
            for (k, (label, r)) in plots.into_iter().enumerate() {
                if row_units + span > 12 {
                    new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
                }
                let svg = r.unwrap_or_else(|e| error_svg_at(Place::Doc, &e.to_string(), cw as u32));
                let tt = match (title.is_empty(), label.is_empty()) {
                    (false, false) => format!("{title} — {label}"),
                    (false, true) => title.clone(),
                    (true, _) => label,
                };
                let inner = format!(
                    "{open}<text x=\"14\" y=\"20\" font-family=\"{font}\" \
                     font-size=\"14\" font-weight=\"700\" fill=\"{ink}\">{tt}</text>\
                     <g transform=\"translate(0,{title_h})\">{svg}</g></svg>",
                    open = svg_open(Place::At(x, row_y), format!("{cw:.0}"), format!("{ch:.0}")),
                    font = esc(&t.font.family),
                    ink = hex(t.colors.heading),
                    tt = esc(&tt),
                );
                let (inner, ch) = if k == last && !captions.is_empty() {
                    let cap = captions_svg(&captions, Place::At(x, row_y + ch), cw, cap_h, t);
                    (inner + &cap, ch + cap_h)
                } else {
                    (inner, ch)
                };
                placed.push((x, row_y, cw, ch, inner, PanelChrome::Card));
                x += unit_w * span as f64;
                row_units += span;
                row_h = row_h.max(ch);
            }
            continue;
        }

        // A ::FIGURE (#661): the charts up to its ::ENDFIGURE are composed
        // into one picture in one card (crate::figure), titled by the
        // ::FIGURE value.
        if has(&|r| matches!(r, Role::FigureStart)) {
            let mut cells = Vec::new();
            let mut j = si + 1;
            while let Some(st) = steps.get(j) {
                consumed.insert(j);
                j += 1;
                let r = &st.panel.roles;
                if r.iter().any(|(_, r)| *r == Role::FigureEnd) {
                    break;
                }
                if r.iter().any(|(_, r)| *r == Role::FigureStart) {
                    consumed.remove(&(j - 1));
                    break;
                }
                if roles::is_directive_panel(r) {
                    continue;
                }
                cells.push(crate::figure::Cell {
                    name: st.panel.name.clone(),
                    zoom: None,
                    cols: st
                        .rows
                        .as_ref()
                        .map(|rows| columns_from_result(rows, r))
                        .unwrap_or_default(),
                    raw: st.rows.as_ref().ok().map(|rows| crate::figure::CellRows {
                        rows: rows.clone(),
                        roles: r.clone(),
                        names: st.panel.names.clone(),
                    }),
                });
            }
            let (spec, _) =
                crate::figure::FigureSpec::from_columns(&columns_from_result(rows, roles));
            let span = if next_span == 0 {
                12
            } else {
                next_span.clamp(1, 12)
            };
            let ch = height_at(next_height, unit_w * span as f64 - gap)
                .unwrap_or(opts.panel_height as f64 * 1.5);
            next_span = 0;
            next_height = None;
            if row_units + span > 12 {
                new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
            }
            let cw = (unit_w * span as f64) - gap;
            let title_h = if spec.title.is_some() { 26.0 } else { 0.0 };
            let body_h = (ch - title_h).max(60.0);
            let body = crate::figure::render(
                &spec,
                &cells,
                cw as u32,
                body_h as u32,
                &ropts,
                Place::At(0.0, 0.0),
            )
            .unwrap_or_else(|e| error_svg_at(Place::Doc, &e.to_string(), cw as u32));
            let inner = format!(
                "{open}{title}<g transform=\"translate(0,{title_h})\">{body}</g></svg>",
                open = svg_open(Place::At(x, row_y), format!("{cw:.0}"), format!("{ch:.0}")),
                title = spec
                    .title
                    .as_deref()
                    .map(|tt| format!(
                        "<text x=\"14\" y=\"20\" font-family=\"{font}\" font-size=\"14\" \
                         font-weight=\"700\" fill=\"{ink}\">{tt}</text>",
                        font = esc(&t.font.family),
                        ink = hex(t.colors.heading),
                        tt = esc(tt),
                    ))
                    .unwrap_or_default(),
            );
            placed.push((x, row_y, cw, ch, inner, PanelChrome::Card));
            x += unit_w * span as f64;
            row_units += span;
            row_h = row_h.max(ch);
            continue;
        }

        // Heading (::LABEL alone, ::SECTION, a ::GUIDE_STEP or ::TAB marker)
        // → full-width section title, own row (#516 decision 8: the static
        // output flattens the stepper — and the tabs — into these headings).
        let step_n_of = panel.step.as_ref().filter(|s| s.marker).and_then(|_| {
            static_steps.step(panel).into_iter().find_map(|e| match e {
                sql::steps::StaticEvent::Heading { n, of, .. } => Some((n, of)),
                _ => None,
            })
        });
        let tab = roles
            .iter()
            .find(|(_, r)| matches!(r, Role::Tab | Role::SubTab))
            .and_then(|(i, _)| column_at(rows, *i))
            .and_then(|(_, vals)| vals.first())
            .map(value_str);
        if has(&|r| matches!(r, Role::Section))
            || tab.is_some()
            || (roles.len() == 1 && matches!(roles[0].1, Role::Label))
            || step_n_of.is_some()
        {
            let text = match step_n_of {
                Some((n, of)) => {
                    // Read the marker's own ::GUIDE_STEP column by its role
                    // index — unlike a lone ::SECTION/::LABEL, this
                    // statement can carry ::GATE / ::GATE_MESSAGE columns
                    // too, so the label isn't necessarily column 0.
                    let label = roles
                        .iter()
                        .find(|(_, r)| *r == Role::GuideStep)
                        .and_then(|(i, _)| column_at(rows, *i))
                        .and_then(|(_, vals)| vals.first())
                        .map(value_str)
                        .unwrap_or_default();
                    if label.is_empty() {
                        format!("Step {n} of {of}")
                    } else {
                        format!("Step {n} of {of} · {label}")
                    }
                }
                None => tab.or_else(|| first_text(rows)).unwrap_or_default(),
            };
            if row_units > 0 {
                new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
            }
            let h = 34.0;
            headings.push(heading_svg(t, Place::At(pad, row_y), &text, content_w, h));
            row_y += h + gap;
            continue;
        }

        // A KPI strip starts: the run's tiles side by side, as tall as the
        // tallest tile.
        if strip.is_none() && next_span == 0 && tiles[si].is_some() {
            let run: Vec<&crate::kpi::Kpi> = tiles[si..].iter().map_while(|t| t.as_ref()).collect();
            if run.len() >= 2 {
                if row_units > 0 {
                    new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
                }
                let per_row = run.len().min(if narrow { 2 } else { 6 });
                let tw = (content_w + gap) / per_row as f64 - gap;
                // Each tile's own floor (96 normal, 36 ::KPI_SIZE 'compact' —
                // #405; mirrored in lint.rs fit_ref and web/app.js MIN_KPI /
                // MIN_KPI_COMPACT), the tallest tile wins.
                let th = run.iter().fold(0.0f64, |a, k| {
                    a.max(k.height_in(tw))
                        .max(if k.compact { 36.0 } else { 96.0 })
                });
                strip = Some((run.len(), per_row, tw, th));
            }
        }
        // Compute geometry.
        let span = match strip {
            Some(_) => 0,
            None if next_span == 0 => default_span,
            None => next_span.clamp(1, 12),
        };
        next_span = 0;
        // #601 review S2: filled here (not the raw `{{col}}` template) so
        // the height estimate below sees exactly what render_panel_svg
        // will actually draw — the raw text undercounted a `{{col}}` image
        // source as Alt (one line), squashing the real image into a tiny
        // box and silently dropping whatever paragraph came after it.
        let md = markdown_text(rows, roles).map(|t| markdown_fill(&t, rows, &ropts.locale));
        let img = image_panel(rows, roles, ropts.theme.variant == Variant::Dark);
        let own_w = if span == 0 {
            content_w
        } else {
            unit_w * span as f64 - gap
        };
        let ch = match strip {
            _ if next_height.is_some() => height_at(next_height, own_w).unwrap_or_default(),
            Some((_, _, _, th)) => th,
            // a ::MARKDOWN box: as tall as its wrapped text (≤ the default)
            None => match (&md, &img) {
                (Some(t), _) => {
                    let mw = if span == 0 {
                        content_w
                    } else {
                        unit_w * span as f64 - gap
                    };
                    let title = roles.iter().any(|(_, r)| matches!(r, Role::Title));
                    // #524: a block ::Image line adds its own aspect-based
                    // height estimate (the same calc the ::IMAGE box just
                    // below uses) instead of a flat MD_LINE — a markdown
                    // figure can be much taller than one line of text.
                    // #601 review S1: a fresh per-panel budget — only
                    // resolves (reads/decodes) as many of this panel's own
                    // block images as fit in it, for aspect only, never
                    // building the (possibly large) href string the render
                    // pass needs (md_image_aspect).
                    let iw = (mw - 28.0).max(10.0);
                    let mut budget = MD_IMAGE_BUDGET_BYTES;
                    let content_h: f64 = markdown_lines(t, mw)
                        .iter()
                        .map(|line| match line {
                            MdLine::Text(_) => MD_LINE,
                            MdLine::Image { src, .. } => {
                                match md_image_aspect(src, opts.asset_root.as_deref(), &mut budget)
                                {
                                    Some(aspect) => {
                                        iw * (aspect.1 / aspect.0.max(1.0)).clamp(0.05, 20.0) + 8.0
                                    }
                                    // unresolvable (or the budget ran out) —
                                    // render_panel_svg falls back to [alt]
                                    // text for it too (one line).
                                    None => MD_LINE,
                                }
                            }
                        })
                        .sum();
                    (content_h + if title { 26.0 } else { 0.0 } + 26.0)
                        .min(opts.panel_height as f64)
                }
                // an ::IMAGE box: its own width × the image's own aspect
                // (fallback 9:16), plus the title bar and caption (#514).
                (None, Some(ip)) => {
                    let mw = if span == 0 {
                        content_w
                    } else {
                        unit_w * span as f64 - gap
                    };
                    let title = roles.iter().any(|(_, r)| matches!(r, Role::Title));
                    let (aw, ah) = image_aspect(&ip.src, ropts.asset_root.as_deref());
                    let cap_h = if ip.caption.is_some() { 20.0 } else { 0.0 };
                    let title_h = if title { 26.0 } else { 0.0 };
                    // The image itself draws at `mw - 28` wide (render_panel_svg's
                    // 14 px side padding), so the aspect is computed from that,
                    // not the full card width.
                    let iw = (mw - 28.0).max(10.0);
                    (iw * (ah / aw).clamp(0.05, 20.0) + title_h + cap_h + 10.0)
                        .clamp(80.0, opts.panel_height as f64)
                }
                // #878: a lone KPI and a table are as tall as their content
                // (≤ the default), not a fixed box with empty space under it.
                (None, None) => match &tiles[si] {
                    Some(k) => k.height_in(own_w).max(if k.compact { 36.0 } else { 96.0 }),
                    None if roles
                        .iter()
                        .any(|(_, r)| matches!(r, Role::Table | Role::PagedTable)) =>
                    {
                        table_natural_height(rows, roles).min(opts.panel_height as f64)
                    }
                    // a text card (::TEXT_*): a tile too, just not in a strip
                    None if roles.iter().any(|(_, r)| matches!(r, Role::Text(_))) => {
                        crate::kpi::Kpi::from_columns(
                            &columns_from_result(rows, roles),
                            &ropts.locale,
                            compact[si],
                        )
                        .map_or(opts.panel_height as f64, |k| {
                            k.height_in(own_w).max(if k.compact { 36.0 } else { 96.0 })
                        })
                    }
                    None => opts.panel_height as f64,
                },
            },
        };
        next_height = None;
        // ::TRACKs right after a chart (each optionally after a ::HEIGHT) go
        // under it in its card, which grows by their heights; so do
        // 'caption'::MARKDOWN_STYLE texts after them (#692).
        let mut tracks: Vec<(Vec<Column>, u32)> = Vec::new();
        let mut captions: Vec<String> = Vec::new();
        if is_chart(rows, roles, &ropts) {
            let mut j = si + 1;
            let mut h = 0;
            while let Some(st) = steps.get(j) {
                let r = &st.panel.roles;
                // the ::HEIGHT column, also beside a ::SPAN (#1286)
                let height = || {
                    let (i, _) = r.iter().find(|(_, r)| *r == Role::Height)?;
                    st.rows.as_ref().ok().and_then(|rows| {
                        rows.get(*i)
                            .and_then(|(_, v)| v.first())
                            .and_then(|v| v.as_f64())
                    })
                };
                if r.iter().any(|(_, r)| *r == Role::Height) {
                    h = height().unwrap_or(0.0).clamp(0.0, 2000.0) as u32;
                } else if crate::track::is_track(r) && captions.is_empty() {
                    // A track that failed (its optional input is missing) is
                    // left out.
                    let h = std::mem::take(&mut h);
                    if let Ok(rows) = &st.rows {
                        tracks.push((columns_from_result(rows, r), h));
                    }
                } else if let Some((text, rows)) = st
                    .rows
                    .as_ref()
                    .ok()
                    .and_then(|rows| Some((caption_text(rows, r)?, rows)))
                {
                    captions.push(markdown_fill(&text, rows, &ropts.locale));
                } else {
                    break;
                }
                consumed.insert(j);
                j += 1;
            }
            // A ::HEIGHT after the last track sizes the next panel.
            if h > 0 {
                consumed.remove(&(j - 1));
            }
        }
        let ch = ch + crate::track::heights(&tracks).iter().sum::<u32>() as f64;
        let cap_w = if span == 0 {
            content_w
        } else {
            unit_w * span as f64 - gap
        };
        let cap_h = captions_height(&captions, cap_w);
        // The strip's last tile closes its row.
        let strip_ends = match &mut strip {
            Some((left, _, _, _)) => {
                *left -= 1;
                *left == 0
            }
            None => false,
        };
        let (cw, advance, units) = match strip {
            Some((_, _, tw, _)) => (tw, tw + gap, 1),
            None => ((unit_w * span as f64) - gap, unit_w * span as f64, span),
        };

        let full = match strip {
            Some(_) => x + cw > pad + content_w + 0.5,
            None => row_units + span > 12,
        };
        if full {
            new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
        }

        // #818: a chart with no rows says so, as the page does (its
        // ::EMPTY message, else a generic note); a table only with ::EMPTY
        // (else its header alone). KPIs, text and images draw as usual.
        let no_rows = rows.iter().all(|(_, v)| v.is_empty());
        let table = has(&|r| matches!(r, Role::Table | Role::PagedTable | Role::Record));
        let note = (no_rows && tiles[si].is_none() && md.is_none() && img.is_none())
            .then_some(match (&empty_spec, table) {
                (Some(m), _) => Some(m.as_str()),
                (None, false) => Some("No data for this selection"),
                (None, true) => None,
            })
            .flatten();
        // Render the panel body to an inner SVG sized (cw, ch).
        let inner = match note {
            Some(m) => format!(
                "{}<text x=\"14\" y=\"28\" font-family=\"{}\" font-size=\"13\" fill=\"{}\">{}</text></svg>",
                svg_open(Place::At(x, row_y), format!("{cw:.0}"), format!("{ch:.0}")),
                esc(&t.font.family),
                hex(t.colors.muted),
                esc(m),
            ),
            None => render_panel_svg(
                rows,
                roles,
                &panel.names,
                Place::At(x, row_y),
                cw,
                ch,
                &ropts,
                strip.is_some(),
                &tracks,
                TableDirectives {
                    totals: totals_spec.as_deref(),
                    trend_neutral: trend_neutral_spec.as_deref(),
                    hidden_columns: hidden_columns_spec.as_deref(),
                },
                compact[si],
            ),
        };
        let inner = if captions.is_empty() {
            inner
        } else {
            inner + &captions_svg(&captions, Place::At(x, row_y + ch), cw, cap_h, t)
        };
        let ch = ch + cap_h;
        let chrome = panel_chrome(roles, rows, md_default.as_deref(), t);
        placed.push((x, row_y, cw, ch, inner, chrome));

        x += advance;
        row_units += units;
        row_h = row_h.max(ch);
        if strip_ends {
            strip = None;
            new_row(&mut row_y, &mut row_h, &mut x, &mut row_units);
        }
    }
    let total_h = row_y + row_h + pad;

    // Compose.
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h:.0}\" viewBox=\"0 0 {w} {h:.0}\" data-theme=\"{name}\" data-variant=\"{var}\">\
         <rect width=\"{w}\" height=\"{h:.0}\" fill=\"{bg}\"/>",
        w = opts.width,
        h = total_h,
        name = esc(&t.name),
        var = t.variant.as_str(),
        bg = hex(t.colors.bg),
    );
    let radius = (t.radius * 0.78).round();
    for (ci, (px, py, pw, ph, inner, chrome)) in placed.iter().enumerate() {
        match chrome {
            // #536 'plain'::MARKDOWN_STYLE: no rect at all — the page
            // background (painted above, full-size) shows through.
            PanelChrome::Plain => {}
            PanelChrome::Card => out.push_str(&format!(
                "<rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" height=\"{ph:.1}\" rx=\"{radius}\" \
                 fill=\"{card}\" stroke=\"{line}\" stroke-width=\"1\"/>",
                card = hex(t.colors.card),
                line = hex(t.colors.line),
            )),
            // #536 'callout'::MARKDOWN_STYLE (the default; ::CALLOUT implies
            // it): a tinted box with a left accent bar, like the browser's
            // `.md-box` — the bar is clipped to the rounded corners the same
            // way (an inner `<rect>` within a `<clipPath>` of the same
            // radius).
            PanelChrome::Tone { bar } => {
                let clip = format!("dp-md-clip-{ci}");
                out.push_str(&format!(
                    "<clipPath id=\"{clip}\"><rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" \
                     height=\"{ph:.1}\" rx=\"{radius}\"/></clipPath>\
                     <rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" height=\"{ph:.1}\" rx=\"{radius}\" \
                     fill=\"{card}\" stroke=\"{line}\" stroke-width=\"1\"/>\
                     <rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"3\" height=\"{ph:.1}\" \
                     fill=\"{bar}\" clip-path=\"url(#{clip})\"/>",
                    card = hex(t.colors.card),
                    line = hex(t.colors.line),
                    bar = hex(*bar),
                ));
            }
            PanelChrome::Callout { fill, border, bar } => {
                let clip = format!("dp-md-clip-{ci}");
                out.push_str(&format!(
                    "<clipPath id=\"{clip}\"><rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" \
                     height=\"{ph:.1}\" rx=\"{radius}\"/></clipPath>\
                     <rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"{pw:.1}\" height=\"{ph:.1}\" rx=\"{radius}\" \
                     fill=\"{fill}\" stroke=\"{border}\" stroke-width=\"1\"/>\
                     <rect x=\"{px:.1}\" y=\"{py:.1}\" width=\"5\" height=\"{ph:.1}\" \
                     fill=\"{bar}\" clip-path=\"url(#{clip})\"/>",
                    fill = hex(*fill),
                    border = hex(*border),
                    bar = hex(*bar),
                ));
            }
        }
        // the panel itself: a nested <svg> already positioned at (px, py)
        out.push_str(inner);
    }
    for h in &headings {
        out.push_str(h);
    }
    out.push_str("</svg>");
    Ok(RenderOutput { svg: out, dropped })
}

/// The header strip (logo, brand, title), or `None` when the dashboard sets
/// no branding. Returns the fragment and its height.
/// Below this width (px) the static render is one column (#816).
const NARROW: u32 = 640;

/// `narrow` (#816): a smaller title, the ::ASOF line under it instead of
/// right-aligned beside it.
fn header_svg(t: &ResolvedTheme, x: f64, y: f64, w: f64, narrow: bool) -> Option<(String, f64)> {
    let b = &t.brand;
    if b.title.is_none() && b.name.is_none() && b.logo.is_none() && b.asof.is_none() {
        return None;
    }
    let asof_below = narrow && b.asof.is_some();
    let h = if asof_below { 70.0 } else { 52.0 };
    let ts = if narrow { 20 } else { 24 };
    let mut s = svg_open(Place::At(x, y), format!("{w:.0}"), format!("{h:.0}"));
    let mut tx = 2.0;
    let logo = match (t.variant, &b.logo_dark, &b.logo) {
        (Variant::Dark, Some(d), _) => Some(d),
        (_, _, l) => l.as_ref(),
    };
    if let Some(l) = logo {
        s.push_str(&format!(
            "<image class=\"dp-logo\" href=\"{}\" x=\"0\" y=\"6\" width=\"40\" height=\"40\" preserveAspectRatio=\"xMinYMid meet\"/>",
            esc(l)
        ));
        tx = 52.0;
    }
    let font = esc(&t.font.display);
    // a long title steps down in size, then ends in an ellipsis, beside the
    // right-aligned ::ASOF chip when there is one (#1100: a question as the
    // title ran off the page)
    let avail = w
        - tx
        - if b.asof.is_some() && !asof_below {
            180.0
        } else {
            0.0
        };
    let (title, ts) = match &b.title {
        Some(ti) => {
            let (fit, ts) = fit_header_title(ti, ts, avail);
            (Some(fit), ts)
        }
        None => (None, ts),
    };
    let title = &title;
    match (&b.name, title) {
        (Some(n), Some(ti)) => s.push_str(&format!(
            "<text x=\"{tx}\" y=\"18\" font-family=\"{font}\" font-size=\"11\" font-weight=\"700\" letter-spacing=\".05em\" fill=\"{m}\">{n}</text>\
             <text x=\"{tx}\" y=\"42\" font-family=\"{font}\" font-size=\"{ts}\" font-weight=\"800\" fill=\"{hd}\">{ti}</text>",
            m = hex(t.colors.muted),
            hd = hex(t.colors.heading),
            n = esc(&crate::page::upper_keep_greek(n)),
            ti = esc(ti),
        )),
        (None, Some(ti)) | (Some(ti), None) => s.push_str(&format!(
            "<text x=\"{tx}\" y=\"34\" font-family=\"{font}\" font-size=\"{ts}\" font-weight=\"800\" fill=\"{hd}\">{}</text>",
            esc(ti),
            hd = hex(t.colors.heading),
        )),
        (None, None) => {}
    }
    // The ::ASOF freshness chip, right-aligned (amber text once stale);
    // narrow: on its own line under the title.
    if let (Some(at), Some(now)) = (b.asof, crate::freshness::now_epoch()) {
        let l = t
            .locale
            .as_deref()
            .and_then(Locale::from_tag)
            .unwrap_or_default();
        let (text, stale) = crate::freshness::chip_text(at, b.stale_secs, now, &l, b.asof_date);
        let (ax, ay, anchor) = if asof_below {
            (tx, h - 6.0, "start")
        } else {
            (w, 30.0, "end")
        };
        s.push_str(&format!(
            "<text class=\"dp-asof\" x=\"{ax:.0}\" y=\"{ay:.0}\" text-anchor=\"{anchor}\" font-family=\"{f}\" font-size=\"12\" font-weight=\"600\" fill=\"{c}\">{}</text>",
            esc(&text),
            f = esc(&t.font.family),
            c = hex(if stale { t.colors.warning } else { t.colors.muted }),
        ));
    }
    s.push_str("</svg>");
    Some((s, h))
}

/// `(text, font size)` of a header title in `avail` px: `ts` down to 16 px,
/// then shortened with an ellipsis (its weight, 800, is wider than
/// `text_width`'s regular face, hence the margin).
fn fit_header_title(ti: &str, ts: u32, avail: f64) -> (String, u32) {
    let fits = |size: u32| ggplot_rs::render::text::text_width(ti, size as f64) * 1.12 <= avail;
    let mut size = ts;
    while size > 16 && !fits(size) {
        size -= 1;
    }
    let text =
        truncate_header(ti, size as f64 * 1.12 / 1.08, avail).unwrap_or_else(|| ti.to_string());
    (text, size)
}

/// A column result as JSON row maps keyed by output column name (`c{i}`).
fn json_rows(result: &[(String, Vec<Value>)]) -> Vec<serde_json::Map<String, serde_json::Value>> {
    let n = result.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
    (0..n)
        .map(|r| {
            result
                .iter()
                .map(|(name, vals)| {
                    let v = match vals.get(r) {
                        Some(Value::Str(s)) => serde_json::Value::String(s.clone()),
                        Some(v) => v
                            .as_f64()
                            .and_then(serde_json::Number::from_f64)
                            .map_or(serde_json::Value::Null, serde_json::Value::Number),
                        None => serde_json::Value::Null,
                    };
                    (name.clone(), v)
                })
                .collect()
        })
        .collect()
}

/// [`render_panel_svg`] for a single standalone panel (`Place::Doc`) — the
/// static-HTML CLI's own renderer for a `::TABLE`/`::PAGED` panel (#427):
/// that rewrite keeps every column's own name (not `cN`, as a chart/KPI's
/// does), so the CLI's usual `columns_from_rows` + `render_with_title` path
/// can't find them by position and used to render an empty table. This
/// takes the same raw, name-keyed rows `--svg` and `serve` already read
/// (`sql::result_columns`), so a table (and its `::SPARKLINE` cells) reads
/// the same everywhere.
#[allow(clippy::too_many_arguments)]
pub fn render_panel_doc_svg(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    names: &[(usize, String)],
    w: f64,
    h: f64,
    ropts: &RenderOptions,
    kpi_top: bool,
    tracks: &[(Vec<Column>, u32)],
    totals: TableDirectives,
    compact: bool,
) -> String {
    render_panel_svg(
        rows,
        roles,
        names,
        Place::Doc,
        w,
        h,
        ropts,
        kpi_top,
        tracks,
        totals,
        compact,
    )
}

/// A figure's non-chart cell (#694): the panel as [`render_panel_svg`]
/// draws it, a nested `<svg>` at (0, 0) sized (w, h).
pub(crate) fn panel_svg_at_origin(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    names: &[(usize, String)],
    w: f64,
    h: f64,
    ropts: &RenderOptions,
) -> String {
    render_panel_svg(
        rows,
        roles,
        names,
        Place::At(0.0, 0.0),
        w,
        h,
        ropts,
        false,
        &[],
        TableDirectives::default(),
        false,
    )
}

/// The options a table takes from the statements before it (#226, #1432,
/// #1431): `::TOTALS`, `::TREND_NEUTRAL` and `::HIDDEN_COLUMNS` (left out
/// here: a static table has no Columns menu), as written.
#[derive(Clone, Copy, Debug, Default)]
pub struct TableDirectives<'a> {
    pub totals: Option<&'a str>,
    pub trend_neutral: Option<&'a str>,
    pub hidden_columns: Option<&'a str>,
}

/// One panel body → an inner `<svg>` sized (w, h). Charts go through the normal
/// renderer (with the `::TRACK`s under a chart); KPIs / text / tables get a
/// lightweight SVG.
///
/// `totals`: the table options before this panel (`::TOTALS`, `::TREND_NEUTRAL`).
#[allow(clippy::too_many_arguments)]
fn render_panel_svg(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    names: &[(usize, String)],
    place: Place,
    w: f64,
    h: f64,
    ropts: &RenderOptions,
    kpi_top: bool,
    tracks: &[(Vec<Column>, u32)],
    totals: TableDirectives,
    compact: bool,
) -> String {
    let cols = columns_named(rows, roles, names);
    let ropts = &*ropts.for_panel(&cols);
    // Title bar (::TITLE) eats a strip off the top.
    let title = title_of(rows, roles);
    // ::INFO: an ⓘ after the title whose SVG <title> is the definition (a
    // hover tooltip wherever the SVG is shown).
    let info = roles
        .iter()
        .find(|(_, r)| matches!(r, Role::Info))
        .and_then(|(i, _)| column_at(rows, *i))
        .and_then(|(_, v)| v.first())
        .map(value_str)
        .filter(|s| !s.trim().is_empty());
    let subtitle = subtitle_of(rows, roles);
    let title = match (title, &info, &subtitle) {
        (None, Some(_), _) | (None, _, Some(_)) => Some(String::new()),
        (t, _, _) => t,
    };
    let title_h = match (&title, &subtitle) {
        (Some(_), Some(_)) => 26.0 + SUBTITLE_H,
        (Some(_), None) => 26.0,
        _ => 0.0,
    };
    let pad = 14.0;
    let sub_svg = subtitle
        .as_deref()
        .map(|sb| subtitle_svg(sb, pad, w, ropts))
        .unwrap_or_default();

    // A table (before the KPI check: a table's ::MONEY / ::PERCENT columns are
    // column formats, not a KPI).
    if roles
        .iter()
        .any(|(_, r)| matches!(r, Role::Table | Role::PagedTable))
    {
        return table_svg(rows, roles, place, w, h, title.as_deref(), totals, ropts);
    }
    // #774: one record as key/value pairs.
    if roles.iter().any(|(_, r)| matches!(r, Role::Record)) {
        let t = &ropts.theme;
        let mut svg = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
        if let Some(tt) = &title {
            svg.push_str(&format!(
                "<text x=\"{pad}\" y=\"20\" font-family=\"{}\" font-size=\"14\" font-weight=\"700\" fill=\"{}\">{}</text>",
                esc(&t.font.display),
                hex(t.colors.heading),
                esc(&fit_title(tt, w - 2.0 * pad)),
            ));
        }
        svg.push_str(&sub_svg);
        svg.push_str(&record_svg(rows, roles, pad, title_h + 8.0, w, h, ropts));
        svg.push_str("</svg>");
        return svg;
    }

    // A KPI / text card — the shared tile (crate::kpi), also used by the
    // static HTML.
    if let Some(k) = crate::kpi::Kpi::from_columns(&cols, &ropts.locale, compact) {
        return format!(
            "{}{}</svg>",
            svg_open(place, format!("{w:.0}"), format!("{h:.0}")),
            if kpi_top {
                k.body_top(w, h, ropts)
            } else {
                k.body(w, h, ropts)
            }
        );
    }

    // A ::MARKDOWN box: its text, plain and wrapped (no rich formatting, no
    // TeX typesetting, headless) — but its `{{col}}` / `{{col:fmt}}`
    // placeholders are still filled from the statement's own row (#327:
    // they used to print literally, e.g. `{{z}}`), under the title.
    if let Some(md) = markdown_text(rows, roles) {
        let md = markdown_fill(&md, rows, &ropts.locale);
        let t = &ropts.theme;
        let mut svg = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
        if let Some(tt) = &title {
            svg.push_str(&format!(
                "<text x=\"{pad}\" y=\"20\" font-family=\"{}\" font-size=\"14\" font-weight=\"700\" fill=\"{}\">{}</text>",
                esc(&t.font.display),
                hex(t.colors.heading),
                esc(&fit_title(tt, w - 2.0 * pad)),
            ));
        }
        svg.push_str(&sub_svg);
        svg.push_str(&format!(
            "<g class=\"md-text\" font-family=\"{}\" font-size=\"13\" fill=\"{}\">",
            esc(&t.font.family),
            hex(t.colors.ink)
        ));
        let mut y = title_h + 22.0;
        // #601 review S1: a fresh per-panel budget — only resolves
        // (reads/decodes, builds the href) as many of this panel's own
        // block images as the byte cap and the panel's own height both
        // allow; an image past either falls back to [alt] text, same as
        // an unresolvable source always has.
        let mut img_budget = MD_IMAGE_BUDGET_BYTES;
        for line in markdown_lines(&md, w) {
            if y > h - 8.0 {
                break;
            }
            match line {
                MdLine::Text(text) => {
                    if !text.is_empty() {
                        svg.push_str(&format!(
                            "<text x=\"{pad}\" y=\"{y:.0}\">{}</text>",
                            markdown_line_svg(&text)
                        ));
                    }
                    y += MD_LINE;
                }
                // #524: a block markdown image — resolved lazily, right
                // here, only now that it's known to actually need drawing
                // (#601 review S1) — drawn as its own row, sized to the
                // panel's own width and whatever vertical room is left.
                MdLine::Image { src, alt } => {
                    match md_image(&src, ropts.asset_root.as_deref(), &mut img_budget) {
                        Some((href, aspect)) => {
                            match markdown_image_height(aspect, w - 2.0 * pad, h - y - 8.0) {
                                Some(ih) => {
                                    svg.push_str(&markdown_image_svg(
                                        &href,
                                        &alt,
                                        pad,
                                        y,
                                        w - 2.0 * pad,
                                        ih,
                                    ));
                                    // #601 review N5: roughly the same gap
                                    // as the blank line a text paragraph
                                    // gets before it (MD_LINE, via the
                                    // blank MdLine::Text("") markdown_lines
                                    // pushes ahead of every block), not a
                                    // much smaller one after it — cosmetic,
                                    // not pixel-exact (an SVG <text>'s own
                                    // baseline offset vs. this box's flush
                                    // top still differ).
                                    y += ih + MD_IMAGE_GAP;
                                }
                                None => break, // no room left at all
                            }
                        }
                        // unresolvable now (the budget ran out, or the
                        // file/data: payload failed to resolve at THIS
                        // exact moment) — the alt text still deserves a
                        // line, the same as a rejected source always gets.
                        None => {
                            svg.push_str(&format!(
                                "<text x=\"{pad}\" y=\"{y:.0}\">{}</text>",
                                markdown_line_svg(&format!("[{alt}]"))
                            ));
                            y += MD_LINE;
                        }
                    }
                }
            }
        }
        svg.push_str("</g></svg>");
        return svg;
    }

    // A static ::IMAGE / ::IMAGE_DARK panel (#514): an SVG <image> inside the
    // panel frame, with the title bar and an optional ::LABEL caption like
    // other panels — panel composition, not a new SVG writer for charts
    // (plotting stays through ggplot-rs). The source is always drawn through
    // `<image href=…>`, never inlined into the DOM, `<object>` or `<iframe>`:
    // a browser (and this static renderer) runs no script and loads no
    // external resource from inside an SVG used as an image this way.
    if let Some(img) = image_panel(rows, roles, ropts.theme.variant == Variant::Dark) {
        let t = &ropts.theme;
        let mut svg = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
        if let Some(tt) = &title {
            let mark = info
                .as_deref()
                .map(|i| {
                    format!(
                        "<tspan class=\"dp-info\" fill=\"{m}\" font-weight=\"400\">{sp}ⓘ<title>{}</title></tspan>",
                        esc(i),
                        m = hex(t.colors.muted),
                        sp = if tt.is_empty() { "" } else { " " },
                    )
                })
                .unwrap_or_default();
            svg.push_str(&format!(
                "<text x=\"{pad}\" y=\"20\" font-family=\"{f}\" font-size=\"14\" font-weight=\"700\" fill=\"{hd}\">{}{mark}</text>",
                esc(&fit_title(tt, w - 2.0 * pad - if mark.is_empty() { 0.0 } else { 18.0 })),
                f = esc(&t.font.display),
                hd = hex(t.colors.heading),
            ));
        }
        svg.push_str(&sub_svg);
        let cap_h = if img.caption.is_some() { 20.0 } else { 0.0 };
        let ix = pad;
        let iy = title_h + 4.0;
        let iw = (w - 2.0 * pad).max(1.0);
        let ih = (h - iy - cap_h - 6.0).max(1.0);
        match image_href(&img.src, ropts.asset_root.as_deref()) {
            Some(href) => {
                let alt_title = if img.alt.is_empty() {
                    String::new()
                } else {
                    format!("<title>{}</title>", esc(&img.alt))
                };
                svg.push_str(&format!(
                    "<image href=\"{}\" x=\"{ix:.1}\" y=\"{iy:.1}\" width=\"{iw:.1}\" height=\"{ih:.1}\" preserveAspectRatio=\"xMidYMid meet\">{alt_title}</image>",
                    esc(&href),
                ));
            }
            None => {
                let label = if img.alt.is_empty() {
                    "image"
                } else {
                    &img.alt
                };
                svg.push_str(&format!(
                    "<rect x=\"{ix:.1}\" y=\"{iy:.1}\" width=\"{iw:.1}\" height=\"{ih:.1}\" fill=\"none\" stroke=\"{muted}\" stroke-dasharray=\"4 3\" rx=\"4\"/><text x=\"{cx:.1}\" y=\"{cy:.1}\" font-family=\"{f}\" font-size=\"12\" fill=\"{muted}\" text-anchor=\"middle\" font-style=\"italic\">{}</text>",
                    esc(label),
                    muted = hex(t.colors.muted),
                    f = esc(&t.font.family),
                    cx = ix + iw / 2.0,
                    cy = iy + ih / 2.0,
                ));
            }
        }
        if let Some(cap) = &img.caption {
            svg.push_str(&format!(
                "<text x=\"{pad}\" y=\"{y:.1}\" font-family=\"{f}\" font-size=\"12\" fill=\"{muted}\">{}</text>",
                esc(cap),
                f = esc(&t.font.family),
                muted = hex(t.colors.muted),
                y = h - 6.0,
            ));
        }
        svg.push_str("</svg>");
        return svg;
    }

    // Otherwise a chart — render at the content area, then wrap with a title.
    // Its ::TRACKs sit right under it, sharing its plot area and x window.
    let tracks_h: u32 = crate::track::heights(tracks).iter().sum();
    let body_h = (h - title_h - pad - tracks_h as f64).max(30.0);
    // The chart (and its tracks) are nested below the title as one
    // positioned fragment.
    let chart = crate::track::stack(
        &cols,
        tracks,
        w as u32,
        body_h as u32,
        ropts,
        Place::At(0.0, title_h),
    )
    .map(|(svgs, _)| svgs.concat())
    .unwrap_or_else(|e| error_svg_at(Place::At(0.0, title_h), &e.to_string(), w as u32));
    let mut svg = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
    if let Some(tt) = &title {
        let mark = info
            .as_deref()
            .map(|i| {
                format!(
                    "<tspan class=\"dp-info\" fill=\"{m}\" font-weight=\"400\">{sp}ⓘ<title>{}</title></tspan>",
                    esc(i),
                    m = hex(ropts.theme.colors.muted),
                    sp = if tt.is_empty() { "" } else { " " },
                )
            })
            .unwrap_or_default();
        svg.push_str(&format!(
            "<text x=\"{pad}\" y=\"20\" font-family=\"{f}\" font-size=\"14\" font-weight=\"700\" fill=\"{hd}\">{}{mark}</text>",
            esc(&fit_title(tt, w - 2.0 * pad - if mark.is_empty() { 0.0 } else { 18.0 })),
            f = esc(&ropts.theme.font.display),
            hd = hex(ropts.theme.colors.heading),
        ));
    }
    svg.push_str(&sub_svg);
    svg.push_str(&chart);
    svg.push_str("</svg>");
    svg
}

/// #774: a `::RECORD`'s key/value pairs and how many rows the result had.
/// One data column whose first value is a JSON object (a STRUCT, MAP or
/// JSON value): its fields; otherwise the first row's columns. `::TITLE`,
/// `::SUBTITLE` and `::INFO` columns are not data. A nested value is shown
/// as compact JSON; NULL as an empty value. (`web/app.js` `recordPairs` is
/// the browser's copy of this rule.)
pub fn record_pairs(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
) -> (Vec<(String, String)>, usize) {
    let chrome: Vec<usize> = roles
        .iter()
        .filter(|(_, r)| roles::is_table_chrome(*r))
        .map(|(i, _)| *i)
        .collect();
    let data: Vec<&(String, Vec<Value>)> = rows
        .iter()
        .enumerate()
        .filter(|(i, _)| !chrome.contains(i))
        .map(|(_, c)| c)
        .collect();
    let n = rows.first().map_or(0, |(_, v)| v.len());
    let text = |v: &Value| match v {
        Value::Na => String::new(),
        v => crate::value_text(v),
    };
    if let [(_, vals)] = data.as_slice() {
        if let Some(serde_json::Value::Object(m)) = vals
            .first()
            .map(text)
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s.trim()).ok())
        {
            let pairs = m
                .into_iter()
                .map(|(k, v)| {
                    let v = match v {
                        serde_json::Value::Null => String::new(),
                        serde_json::Value::String(s) => s,
                        v => v.to_string(),
                    };
                    (k, v)
                })
                .collect();
            return (pairs, n);
        }
    }
    let pairs = data
        .iter()
        .map(|(name, vals)| (name.clone(), vals.first().map(text).unwrap_or_default()))
        .collect();
    (pairs, n)
}

/// #774: a `::RECORD` card's body, from `top`: one line per field, the name
/// muted on the left, the value after the widest name (up to 40 % of the
/// width), shortened with an ellipsis; "… n more" when they don't fit.
fn record_svg(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    pad: f64,
    top: f64,
    w: f64,
    h: f64,
    ropts: &RenderOptions,
) -> String {
    let t = &ropts.theme;
    let (pairs, n) = record_pairs(rows, roles);
    let tw = |s: &str| ggplot_rs::render::text::text_width(s, 12.5);
    let key_w = pairs
        .iter()
        .map(|(k, _)| tw(k))
        .fold(0.0_f64, f64::max)
        .min((w - 2.0 * pad) * 0.4);
    let vx = pad + key_w + 14.0;
    let fit = |s: &str, avail: f64| {
        if tw(s) <= avail {
            return s.to_string();
        }
        let mut c: String = s.to_string();
        while !c.is_empty() && tw(&format!("{c}…")) > avail {
            c.pop();
        }
        format!("{}…", c.trim_end())
    };
    let line_h = 21.0;
    let foot = if n > 1 { 20.0 } else { 0.0 };
    let max_lines = (((h - top - foot - 6.0) / line_h).floor().max(0.0) as usize).min(pairs.len());
    let shown = if max_lines < pairs.len() {
        max_lines.saturating_sub(1)
    } else {
        max_lines
    };
    let mut out = format!(
        "<g class=\"dp-record\" font-family=\"{}\" font-size=\"12.5\">",
        esc(&t.font.family)
    );
    for (k, (key, val)) in pairs.iter().take(shown).enumerate() {
        let y = top + 14.0 + k as f64 * line_h;
        out.push_str(&format!(
            "<text x=\"{pad}\" y=\"{y:.1}\" fill=\"{}\" font-weight=\"600\">{}</text><text x=\"{vx:.1}\" y=\"{y:.1}\" fill=\"{}\">{}</text>",
            hex(t.colors.muted),
            esc(&fit(key, key_w)),
            hex(t.colors.ink),
            esc(&fit(val, (w - vx - pad).max(20.0))),
        ));
    }
    let mut y = top + 14.0 + shown as f64 * line_h;
    if shown < pairs.len() {
        out.push_str(&format!(
            "<text x=\"{pad}\" y=\"{y:.1}\" fill=\"{}\" font-style=\"italic\">… {} more</text>",
            hex(t.colors.muted),
            pairs.len() - shown
        ));
        y += line_h;
    }
    if n > 1 {
        out.push_str(&format!(
            "<text x=\"{pad}\" y=\"{y:.1}\" fill=\"{}\" font-size=\"11\">The first of {n} rows.</text>",
            hex(t.colors.muted)
        ));
    }
    out.push_str("</g>");
    out
}

/// Does this panel draw a chart (that `::TRACK`s can go under)?
fn is_chart(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)], o: &RenderOptions) -> bool {
    let has = |f: &dyn Fn(&Role) -> bool| roles.iter().any(|(_, r)| f(r));
    has(&|r| matches!(r, Role::Value(_)))
        && !has(&|r| {
            matches!(
                r,
                Role::Table
                    | Role::Record
                    | Role::PagedTable
                    | Role::Markdown
                    | Role::Track
                    | Role::Image
                    | Role::ImageDark
            )
        })
        // `compact` doesn't change whether this is a KPI, only how it draws.
        && crate::kpi::Kpi::from_columns(&columns_from_result(rows, roles), &o.locale, false).is_none()
}

fn heading_svg(t: &ResolvedTheme, place: Place, text: &str, w: f64, h: f64) -> String {
    format!(
        "{}<text x=\"2\" y=\"24\" font-family=\"{}\" font-size=\"19\" font-weight=\"700\" fill=\"{}\">{}</text></svg>",
        svg_open(place, format!("{w:.0}"), format!("{h:.0}")),
        esc(&t.font.display),
        hex(t.colors.heading),
        esc(text)
    )
}

/// Shorten a table header that's wider than its own column to an ellipsis
/// (#351) — `None` when it already fits `avail_px`, so the caller can skip
/// the hover `<title>` too. Uses ggplot-rs's own (Hanken Grotesk) text-width
/// estimate (the same heuristic `axis_text_x_check_overlap` measures tick
/// labels with), nudged up a little for the header's semibold weight, which
/// is a touch wider than the regular weight the table estimates.
/// A panel title cut to `avail_px` with "…" (#878): a long title used to
/// run past its card and be clipped mid-word.
pub(crate) fn fit_title(title: &str, avail_px: f64) -> String {
    truncate_header(title, 14.0, avail_px).unwrap_or_else(|| title.to_string())
}

/// A table header's line height when it wraps (#1345).
const HEAD_LINE: f64 = 13.0;

/// A table header fitted to `avail_px` at its 11 px size (#1345): word-
/// wrapped onto at most two lines, the last shortened with an ellipsis
/// when the rest still doesn't fit — and whether anything was cut.
fn header_lines(head: &str, avail_px: f64) -> (Vec<String>, bool) {
    wrap_lines(head, 11.0, avail_px, 2)
}

/// A static page's chart title wrapped to `avail_px` (#1345): at most three
/// lines of its 14 px bold text, the last shortened with an ellipsis.
pub(crate) fn title_lines(title: &str, avail_px: f64) -> Vec<String> {
    wrap_lines(title, 14.0, avail_px, 3).0
}

/// `text` word-wrapped onto at most `max` lines `avail_px` wide at `size`,
/// the last shortened with an ellipsis when the rest doesn't fit (a word
/// wider than a line is shortened too) — and whether anything was cut.
fn wrap_lines(text: &str, size: f64, avail_px: f64, max: usize) -> (Vec<String>, bool) {
    let fits = |s: &str| truncate_header(s, size, avail_px).is_none();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut lines = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let rest = words[at..].join(" ");
        if lines.len() + 1 == max || fits(&rest) {
            let cut = truncate_header(&rest, size, avail_px);
            let was_cut = cut.is_some();
            lines.push(cut.unwrap_or(rest));
            return (lines, was_cut);
        }
        // the longest run of words that fits this line (at least one)
        let n = (1..=words.len() - at)
            .take_while(|&n| fits(&words[at..at + n].join(" ")))
            .last()
            .unwrap_or(0);
        if n == 0 {
            let one = truncate_header(words[at], size, avail_px).unwrap_or_default();
            lines.push(one);
            return (lines, true);
        }
        lines.push(words[at..at + n].join(" "));
        at += n;
    }
    if lines.is_empty() {
        lines.push(text.to_string());
    }
    (lines, false)
}

fn truncate_header(head: &str, size: f64, avail_px: f64) -> Option<String> {
    let fits = |s: &str| ggplot_rs::render::text::text_width(s, size) * 1.08 <= avail_px;
    if fits(head) {
        return None;
    }
    let chars: Vec<char> = head.chars().collect();
    for n in (0..chars.len()).rev() {
        let cand: String = chars[..n].iter().collect::<String>() + "\u{2026}";
        if fits(&cand) {
            return Some(cand);
        }
    }
    Some("\u{2026}".to_string())
}

/// Column widths from natural pixel widths `nat` (#1011): with room to
/// spare, every column grows in proportion; without, the narrow columns keep
/// their natural width and only the widest give way, down to one common cap
/// (their cells then end in an ellipsis), so a short id column is never cut.
fn column_widths(nat: &[f64], inner: f64, total: f64) -> Vec<f64> {
    if total <= inner {
        return nat.iter().map(|n| inner * n / total).collect();
    }
    let mut sorted: Vec<f64> = nat.iter().copied().filter(|n| *n > 0.0).collect();
    sorted.sort_by(f64::total_cmp);
    // the largest cap c with sum(min(n, c)) <= inner
    let (mut used, mut cap) = (0.0, 0.0);
    for (i, n) in sorted.iter().enumerate() {
        let rest = (sorted.len() - i) as f64;
        if used + n * rest > inner {
            cap = (inner - used) / rest;
            break;
        }
        used += n;
        cap = *n;
    }
    nat.iter().map(|n| n.min(cap)).collect()
}

/// A body cell's text fitted to its column (#1011): shortened to an ellipsis
/// like a header ([`truncate_header`], at the 12 px cell size, a little wider
/// for the bold first column), the full text kept as a `<title>` on hover.
/// Text that fits comes back as it was, with no `<title>`.
fn fit_cell(t: &str, bold: bool, avail_px: f64) -> (String, String) {
    let size = if bold { 12.6 } else { 12.0 };
    match truncate_header(t, size, avail_px) {
        Some(short) => (esc(&short), format!("<title>{}</title>", esc(t))),
        None => (esc(t), String::new()),
    }
}

/// One column of a headless table: its format role, cells, how it reads
/// ([`crate::table::profile_column`]) and its `::TREND_NEUTRAL` band.
struct TableCol {
    fmt: Option<&'static str>,
    cells: Vec<crate::table::Cell>,
    p: crate::table::ColumnProfile,
    band: Option<(f64, f64)>,
}

/// A headless table's text decisions, shared by [`table_svg`] and
/// [`table_text`] (#1468: a PDF's real tables): the shown columns, their
/// totals (the aggregation, the value) and whether the totals row shows.
struct TablePrep {
    cols: Vec<TableCol>,
    totals: Vec<Option<(String, String)>>,
    show_totals: bool,
    nrow: usize,
    value_idx: Option<usize>,
    neg: crate::table::Negatives,
}

impl TablePrep {
    /// What cell `r` of `c` shows ([`crate::table::display_text`]).
    fn text(&self, c: &TableCol, r: usize, l: &crate::format::Locale) -> String {
        c.cells
            .get(r)
            .map(|v| crate::table::display_text(v, &c.p, c.fmt, l, self.neg, c.band))
            .unwrap_or_default()
    }
}

fn table_prep(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    directives: TableDirectives,
    ropts: &RenderOptions,
) -> TablePrep {
    let totals_spec = directives.totals;
    // ::MONEY_SCALE per column ('Amount: K', #1430); a single scale rides
    // with the panel's locale (RenderOptions::for_panel)
    let money_scales = roles
        .iter()
        .find(|(_, r)| *r == Role::MoneyScale)
        .and_then(|(i, _)| rows.get(*i))
        .and_then(|(_, v)| v.first())
        .map(|v| crate::table::MoneyScales::parse(&value_str(v)))
        .unwrap_or_default();
    let bands = directives
        .trend_neutral
        .map(crate::table::parse_trend_neutral)
        .unwrap_or_default();
    use crate::table::{
        aggregate, count_text, default_total, names_column, number_text, parse_totals,
        profile_column, short_number, Cell, ColumnSpec, Negatives,
    };
    let l = &ropts.locale;
    let neg = Negatives::parse(&ropts.theme.chrome.negatives);
    let mut skip: std::collections::HashSet<usize> = roles
        .iter()
        .filter(|(_, r)| roles::is_table_chrome(*r))
        .map(|(i, _)| *i)
        .collect();
    // ::HIDDEN_COLUMNS (#1431): left out — nothing here could show them —
    // never the first (key) column
    if let Some(spec) = directives.hidden_columns {
        let first = (0..rows.len()).find(|i| !skip.contains(i));
        for want in spec.split([',', ';']).filter(|w| !w.trim().is_empty()) {
            for (i, (name, _)) in rows.iter().enumerate() {
                if Some(i) != first && crate::table::names_column(name, want) {
                    skip.insert(i);
                }
            }
        }
    }
    // Per-column format roles (::MONEY, ::PERCENT, ::TREND, ::COLORSCALE, …),
    // the tokens the browser table reads.
    let fmt_of: std::collections::HashMap<usize, &'static str> = roles
        .iter()
        .filter(|(_, r)| crate::roles::is_table_format(*r))
        .map(|(i, r)| (*i, r.token()))
        .collect();
    let cell = |v: &Value| match v {
        Value::Na => Cell::Null,
        Value::Str(s) => Cell::Text(s.clone()),
        Value::Bool(b) => Cell::Bool(*b),
        Value::DateTime(_) => Cell::Text(value_str(v)),
        v => v.as_f64().map_or(Cell::Null, Cell::Num),
    };
    let nrow = rows.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
    let vis: Vec<(usize, &(String, Vec<Value>))> = rows
        .iter()
        .enumerate()
        .filter(|(i, _)| !skip.contains(i))
        .collect();
    let cols: Vec<TableCol> = vis
        .iter()
        .enumerate()
        .map(|(k, (i, (name, vals)))| {
            let cells: Vec<Cell> = vals.iter().map(cell).collect();
            let fmt = fmt_of.get(i).copied();
            let spec = ColumnSpec {
                name,
                fmt,
                first: k == 0,
                range: None,
                many: nrow > 1,
                scale: money_scales.of(name),
            };
            let p = profile_column(&spec, &cells, l);
            let band = bands.of(name);
            TableCol {
                fmt,
                cells,
                p,
                band,
            }
        })
        .collect();
    // `{value}`: the row's first column, as the browser's table reads it
    // (`k0` in `web/app.js` `renderTable`) — the first not already dropped
    // as a `::TITLE` / `::INFO` column.
    let value_idx = (0..rows.len()).find(|i| !skip.contains(i));
    // ::TOTALS (#226), read as the browser does (web/app.js renderTable):
    // per column the named aggregation (raw name or header, case-insensitive;
    // a later entry wins), else the bare one, else the column's default
    let tspec = totals_spec.map(parse_totals).unwrap_or_default();
    let mut named: std::collections::HashMap<usize, &str> = std::collections::HashMap::new();
    for (n, a) in &tspec.col {
        if let Some(k) = vis.iter().position(|(_, (name, _))| names_column(name, n)) {
            named.insert(k, a.as_str());
        }
    }
    let totals_off = tspec.all.as_deref() == Some("none") && named.values().all(|a| *a == "none");
    // totals: a numeric, non-label column after the first (badges: no
    // headless count); 'none' leaves the cell empty
    // (the aggregation, the value): #877 tags a total that isn't a sum
    let totals: Vec<Option<(String, String)>> = cols
        .iter()
        .enumerate()
        .map(|(k, c)| {
            if k == 0 || !c.p.numeric || c.p.label || c.fmt == Some("BADGE") {
                return None;
            }
            let agg = match named.get(&k).copied().or(tspec.all.as_deref()) {
                Some(a) => a,
                None => default_total(&c.p, c.fmt)?,
            };
            if agg == "none" {
                return None;
            }
            let nums: Vec<f64> = c.cells.iter().filter_map(Cell::num).collect();
            if agg == "count" {
                return Some((agg.to_string(), count_text(nums.len(), l)));
            }
            let v = aggregate(&nums, agg)?;
            // a mean / median of whole numbers keeps one decimal
            let mut p = c.p.clone();
            if matches!(agg, "mean" | "median")
                && p.unit.is_none()
                && p.dec == 0
                && v.fract() != 0.0
            {
                p.dec = 1;
            }
            // trends and colour scales: ≤ 2 decimals, like the browser's totals
            if c.fmt
                .is_some_and(|f| f == "TREND" || f.starts_with("COLORSCALE"))
            {
                return Some((agg.to_string(), short_number(v, l, neg)));
            }
            Some((agg.to_string(), number_text(v, &p, c.fmt, l, neg)))
        })
        .collect();
    let show_totals = !totals_off
        && if totals_spec.is_some() {
            nrow >= 2
        } else {
            nrow >= 3
                && cols
                    .iter()
                    .any(|c| matches!(c.fmt, Some("MONEY" | "COMPACT")))
        };

    TablePrep {
        cols,
        totals,
        show_totals,
        nrow,
        value_idx,
        neg,
    }
}

/// A table as text (#1468, a PDF's tables): the headers, which columns are
/// numbers (right-aligned), every row's cells and the totals row when the
/// table shows one — the same decisions as the drawn table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableText {
    pub heads: Vec<String>,
    pub numeric: Vec<bool>,
    pub rows: Vec<Vec<String>>,
    pub totals: Option<Vec<String>>,
}

/// The most rows a [`TableText`] keeps (#1468: a server's PDF export stays
/// bounded); the rest is a last row "… n more rows".
pub const TABLE_TEXT_MAX_ROWS: usize = 2000;

/// [`TableText`] of a `::TABLE` result (`rows` by name, as
/// [`render_panel_doc_svg`] takes them), at most [`TABLE_TEXT_MAX_ROWS`].
pub fn table_text(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    ropts: &RenderOptions,
) -> TableText {
    let p = table_prep(rows, roles, TableDirectives::default(), ropts);
    let l = &ropts.locale;
    TableText {
        heads: p.cols.iter().map(|c| c.p.head.clone()).collect(),
        numeric: p.cols.iter().map(|c| c.p.numeric && !c.p.label).collect(),
        rows: (0..p.nrow.min(TABLE_TEXT_MAX_ROWS))
            .map(|r| p.cols.iter().map(|c| p.text(c, r, l)).collect())
            .chain((p.nrow > TABLE_TEXT_MAX_ROWS).then(|| {
                let mut more = vec![String::new(); p.cols.len()];
                if let Some(first) = more.first_mut() {
                    *first = format!("… {} more rows", p.nrow - TABLE_TEXT_MAX_ROWS);
                }
                more
            }))
            .collect(),
        totals: p.show_totals.then(|| {
            p.totals
                .iter()
                .map(|t| t.as_ref().map(|(_, v)| v.clone()).unwrap_or_default())
                .collect()
        }),
    }
}

/// The headless table: the browser table's formatting decisions (shared
/// [`crate::table`] module — humanised headers, one unit per money / compact
/// column moved into the header, aligned decimals, a true minus sign, ids and
/// years ungrouped), numbers right-aligned, natural column widths, and the
/// totals row under a double rule — the browser's rule: a `::TOTALS` value
/// (`totals_spec`; a column it names, else its bare aggregation, else the
/// column's default) and ≥ 2 rows, or without one the defaults with ≥ 3 rows
/// and an amount column; `'none'` hides it. Badge counts are browser-only.
/// As many rows as fit, then "… n more rows". Skips a ::TITLE column.
#[allow(clippy::too_many_arguments)]
fn table_svg(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    place: Place,
    w: f64,
    h: f64,
    title: Option<&str>,
    directives: TableDirectives,
    ropts: &RenderOptions,
) -> String {
    let TablePrep {
        cols,
        totals,
        show_totals,
        nrow,
        value_idx,
        neg,
    } = table_prep(rows, roles, directives, ropts);
    use crate::table::{Cell, Negatives};
    let th = &ropts.theme;
    let l = &ropts.locale;
    let (ink, muted, line) = (
        hex(th.colors.ink),
        hex(th.colors.muted),
        hex(th.colors.line),
    );
    let text = |c: &TableCol, r: usize| {
        c.cells
            .get(r)
            .map(|v| crate::table::display_text(v, &c.p, c.fmt, l, neg, c.band))
            .unwrap_or_default()
    };
    // natural widths (in characters): the header (wrapping onto ≤ 2 lines) and
    // the formatted cells, shared out over the card. A ::SPARKLINE/::SPARKBAR
    // cell draws a small chart, not text — it gets a fixed pixel width
    // instead of one measured from its (JSON) cell text, reserved up front
    // so the other columns still split the rest by their own natural width
    // (same approach as #427's SPARKLINE fix).
    let sample = nrow.min(200);
    let is_spark = |k: usize| matches!(cols[k].fmt, Some("SPARKLINE" | "SPARKBAR"));
    const SPARK_COL_W: f64 = 92.0;
    // #1011: in pixels, measured the way [`fit_cell`] / [`truncate_header`]
    // fit the text (the bold first column a little wider), plus the gutter
    // they keep — so a column that gets its natural width shows its cells
    // whole. The header counts up to 14 characters (it is shortened past
    // that); 32 characters' worth caps a long-text column.
    let px = |t: &str, size: f64| ggplot_rs::render::text::text_width(t, size) * 1.08;
    let gutter_px = 11.0;
    let nat: Vec<f64> = cols
        .iter()
        .enumerate()
        .map(|(k, c)| {
            if is_spark(k) {
                return 0.0;
            }
            let bold = k == 0 && !c.p.numeric;
            let cell_size = if bold { 12.6 } else { 12.0 };
            let head: String = c.p.head.chars().take(14).collect();
            let head = px(&head, 11.0);
            let cells = (0..sample)
                .map(|r| px(&text(c, r), cell_size))
                .fold(0.0, f64::max);
            let tot = totals[k].as_ref().map_or(0.0, |(a, t)| {
                px(t, 12.0) + if a == "sum" { 0.0 } else { px(a, 12.0) + 4.0 }
            });
            head.max(cells)
                .max(tot)
                .clamp(20.0, px(&"m".repeat(32), 12.0))
                + gutter_px
                + 6.0
        })
        .collect();
    let total_px: f64 = nat.iter().sum::<f64>().max(1.0);
    let spark_w: f64 = (0..cols.len()).filter(|&k| is_spark(k)).count() as f64 * SPARK_COL_W;
    let inner = (w - 24.0 - spark_w).max(0.0);
    let fit = column_widths(&nat, inner, total_px);
    let widths: Vec<f64> = (0..cols.len())
        .map(|k| if is_spark(k) { SPARK_COL_W } else { fit[k] })
        .collect();
    let xs: Vec<f64> = widths
        .iter()
        .scan(12.0, |x, wd| {
            let x0 = *x;
            *x += wd;
            Some(x0)
        })
        .collect();
    let right = |k: usize| cols[k].p.numeric && !matches!(cols[k].fmt, Some("BADGE"));
    let anchor = |k: usize| {
        if right(k) {
            (xs[k] + widths[k] - 8.0, "end")
        } else {
            (xs[k], "start")
        }
    };

    // header — a header wider than its own column wraps onto a second
    // line (#1345), then is shortened to an ellipsis instead of overlapping
    // the next one (#351); the full text is still there on hover, via
    // `<title>` (only when actually shortened). The column's own natural
    // width (`nat`) already hugs its header/cell text with only a little
    // padding, so fitting right up to that same width would still leave
    // adjacent headers touching edge to edge — an explicit gutter (one
    // text-size's worth) keeps a visible gap, on either side, whichever
    // side a right-aligned (numeric) header grows into.
    let gutter = 11.0;
    let heads: Vec<(Vec<String>, bool)> = cols
        .iter()
        .enumerate()
        .map(|(k, c)| header_lines(&c.p.head, (widths[k] - gutter).max(10.0)))
        .collect();
    // a two-line header makes the header band one line taller
    let head_extra = if heads.iter().any(|(l, _)| l.len() > 1) {
        HEAD_LINE
    } else {
        0.0
    };
    let subtitle = subtitle_of(rows, roles);
    // #1345: a long title wraps (up to three lines) instead of being cut
    let title_lines = title.map_or_else(Vec::new, |t| title_lines(t, w - 24.0));
    let title_extra = 18.0 * title_lines.len().saturating_sub(1) as f64;
    let top = if title.is_some() { 30.0 } else { 10.0 }
        + title_extra
        + if subtitle.is_some() { SUBTITLE_H } else { 0.0 }
        + head_extra;
    // #457: a nested sparkline/sparkbar panel can't be asked for less than
    // `SPARKLINE_MIN_H` (50px, see its doc comment on ggplot-rs's own
    // layout floor) without clipping the line's low points (or, for
    // ::SPARKBAR, overflowing its own row — render_sparkbar has no #457-
    // style internal clamp of its own yet, #453 review), so a table with
    // one of these columns gets taller rows to fit it without spilling
    // into the next one.
    let row_h = if cols.iter().enumerate().any(|(k, _)| is_spark(k)) {
        crate::SPARKLINE_MIN_H + 6.0
    } else {
        22.0
    };
    let foot_h = if show_totals { row_h + 6.0 } else { 0.0 };
    let max_rows = (((h - top - 30.0 - foot_h) / row_h).floor().max(0.0) as usize).min(nrow);
    let max_rows = if max_rows < nrow {
        max_rows.saturating_sub(1) // room for "… n more rows"
    } else {
        max_rows
    };

    let mut s = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
    s.push_str(&format!(
        "<g font-family=\"{}\" font-size=\"12\">",
        esc(&th.font.family)
    ));
    for (i, t) in title_lines.iter().enumerate() {
        s.push_str(&format!(
            "<text x=\"12\" y=\"{y:.0}\" font-size=\"14\" font-weight=\"700\" fill=\"{}\">{}</text>",
            hex(th.colors.heading),
            esc(t),
            y = 20.0 + 18.0 * i as f64,
        ));
    }
    if let Some(sb) = &subtitle {
        s.push_str(&format!("<g transform=\"translate(0,{title_extra:.0})\">"));
        s.push_str(&subtitle_svg(sb, 12.0, w, ropts));
        s.push_str("</g>");
    }
    for (k, (lines, cut)) in heads.iter().enumerate() {
        let (x, a) = anchor(k);
        let title = if *cut {
            format!("<title>{}</title>", esc(&cols[k].p.head))
        } else {
            String::new()
        };
        // bottom-aligned: a one-line header sits on the last line
        for (i, line) in lines.iter().enumerate() {
            let y = top + 16.0 - (lines.len() - 1 - i) as f64 * HEAD_LINE;
            s.push_str(&format!(
                "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" font-size=\"11\" font-weight=\"600\" fill=\"{muted}\">{}{title}</text>",
                esc(line),
            ));
        }
    }
    s.push_str(&format!(
        "<line x1=\"12\" y1=\"{ly:.0}\" x2=\"{x2:.0}\" y2=\"{ly:.0}\" stroke=\"{muted}\" stroke-width=\"1.5\"/>",
        ly = top + 23.0,
        x2 = w - 12.0
    ));
    // rows
    for r in 0..max_rows {
        let y = top + 23.0 + (r as f64 + 1.0) * row_h - 6.0;
        for (k, c) in cols.iter().enumerate() {
            let (x, a) = anchor(k);
            // A `::LINK` cell: its raw value is a drill-through template —
            // fill it from this row ({value} = the row's first column,
            // {column} any named column), then draw a real `<a>` so the
            // link works without a script (#327: it used to print the
            // unfilled template, e.g. `?v.supplier={value}`, as plain text).
            if c.fmt == Some("LINK") {
                let raw = c
                    .cells
                    .get(r)
                    .map(|v| match v {
                        Cell::Text(s) => s.clone(),
                        _ => text(c, r),
                    })
                    .unwrap_or_default();
                let filled = fill_link_row(&raw, rows, r, value_idx);
                let (label, tip) =
                    fit_cell(&link_label(&filled), false, (widths[k] - gutter).max(10.0));
                match headless_link_href(&filled) {
                    Some(href) => s.push_str(&format!(
                        "<a href=\"{href}\"><text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{link}\" text-decoration=\"underline\">{label}{tip}</text></a>",
                        href = esc(&href),
                        link = hex(th.colors.link),
                    )),
                    None => s.push_str(&format!(
                        "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{muted}\">{label}{tip}</text>"
                    )),
                }
                continue;
            }
            // A `::SPARKLINE` cell (#427): a list of numbers drawn as a tiny
            // trend, through the same ggplot-rs path as a standalone
            // `::SPARKLINE` panel ([`crate::render_sparkline`], via
            // [`render_with_at`]) — no hand-written SVG here. Fewer than 2
            // numbers (the browser's own cut-off) draws the usual dash.
            if c.fmt == Some("SPARKLINE") {
                let nums = c.cells.get(r).map_or_else(Vec::new, |cell| match cell {
                    Cell::Text(s) => crate::kpi::spark_values(&Value::Str(s.clone())),
                    _ => Vec::new(),
                });
                if nums.len() < 2 {
                    s.push_str(&format!(
                        "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{muted}\">\u{2014}</text>"
                    ));
                    continue;
                }
                let row_top = top + 23.0 + r as f64 * row_h;
                let sw = (widths[k] - 6.0).max(32.0);
                // `SPARKLINE_MIN_H` itself, not `row_h - 6.0`: a shorter
                // request still gets clamped up to it inside
                // `render_sparkline` (#457), which would otherwise spill
                // past this row's own height without this cell centring
                // the taller panel on its own.
                let sh = crate::SPARKLINE_MIN_H;
                let sx = xs[k] + 2.0;
                let sy = row_top + (row_h - sh) / 2.0;
                let spark_col = Column::new(
                    "value",
                    Role::Value(Kind::Sparkline),
                    nums.into_iter().map(Value::Float).collect(),
                );
                match render_with_at(&[spark_col], sx, sy, sw as u32, sh as u32, ropts) {
                    Ok(frag) => s.push_str(&frag),
                    Err(_) => s.push_str(&format!(
                        "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{muted}\">\u{2014}</text>"
                    )),
                }
                continue;
            }
            // A `::SPARKBAR` cell (#425): a list of numbers (one series) or
            // `{'ref','cur'}` objects (two overlaid series) drawn as a tiny
            // bar histogram, through the same ggplot-rs path as a standalone
            // `::SPARKBAR` panel (`render_sparkbar`, via `render_with_at`) —
            // no hand-written SVG here. No data draws the usual dash.
            if c.fmt == Some("SPARKBAR") {
                let raw = match c.cells.get(r) {
                    Some(Cell::Text(s)) => Some(s.clone()),
                    _ => None,
                };
                let spark_cols: Vec<Column> = raw
                    .as_deref()
                    .map(|s| {
                        let v = Value::Str(s.to_string());
                        let pairs = crate::kpi::spark_pairs(&v);
                        if !pairs.is_empty() {
                            vec![
                                Column::new(
                                    "ref",
                                    Role::Value(Kind::Sparkbar),
                                    pairs.iter().map(|(r, _)| Value::Float(*r)).collect(),
                                ),
                                Column::new(
                                    "cur",
                                    Role::Value(Kind::Sparkbar),
                                    pairs.iter().map(|(_, c)| Value::Float(*c)).collect(),
                                ),
                            ]
                        } else {
                            let nums = crate::kpi::spark_values(&v);
                            vec![Column::new(
                                "value",
                                Role::Value(Kind::Sparkbar),
                                nums.into_iter().map(Value::Float).collect(),
                            )]
                        }
                    })
                    .unwrap_or_default();
                let n_vals = spark_cols.first().map_or(0, |c| c.values.len());
                if n_vals == 0 {
                    s.push_str(&format!(
                        "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{muted}\">\u{2014}</text>"
                    ));
                    continue;
                }
                let row_top = top + 23.0 + r as f64 * row_h;
                let sw = (widths[k] - 6.0).max(32.0);
                // `SPARKLINE_MIN_H` itself, not `row_h - 6.0`: a shorter
                // request still gets clamped up to it inside
                // `render_sparkbar`, which would otherwise spill past this
                // row's own height without this cell centring the taller
                // panel on its own (same reasoning as the `::SPARKLINE`
                // cell above, #457/#425).
                let sh = crate::SPARKLINE_MIN_H;
                let sx = xs[k] + 2.0;
                let sy = row_top + (row_h - sh) / 2.0;
                match render_with_at(&spark_cols, sx, sy, sw as u32, sh as u32, ropts) {
                    Ok(frag) => s.push_str(&frag),
                    Err(_) => s.push_str(&format!(
                        "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{muted}\">\u{2014}</text>"
                    )),
                }
                continue;
            }
            let t = text(c, r);
            let neg_num = right(k) && c.cells.get(r).and_then(Cell::num).is_some_and(|n| n < 0.0);
            let trend = c.fmt == Some("TREND");
            let state = c
                .cells
                .get(r)
                .and_then(Cell::num)
                .filter(|_| trend)
                .map(|n| crate::table::trend_state(n, c.band));
            let fill = match state {
                Some(crate::table::TrendState::Up) => hex(th.colors.positive),
                Some(crate::table::TrendState::Down) => hex(th.colors.negative),
                Some(crate::table::TrendState::Neutral) => muted.clone(),
                _ if neg_num && neg == Negatives::Red => hex(th.colors.negative),
                _ => ink.clone(),
            };
            let bold = k == 0 && !c.p.numeric;
            let (shown, tip) = fit_cell(&t, bold, (widths[k] - gutter).max(10.0));
            let num = c.cells.get(r).and_then(Cell::num);
            // #1084: what the browser draws around a cell — a ::COLORSCALE
            // tint, a ::BADGE pill, the slim bar of a plain numeric column
            let tw = ggplot_rs::render::text::text_width(&t, 12.0) * 1.08;
            let (fill, bold) = match (c.fmt, num) {
                (Some(f), Some(n)) if f.starts_with("COLORSCALE") => {
                    let stops = th.scale_stops();
                    let cs = if f == "COLORSCALE_DIVERGING" {
                        let u = (n / c.p.max_abs.max(f64::MIN_POSITIVE)).clamp(-1.0, 1.0);
                        mix(th.colors.card, stops[if u >= 0.0 { 0 } else { 2 }], u.abs())
                    } else {
                        let t = ((n - c.p.min) / (c.p.max - c.p.min).max(f64::MIN_POSITIVE))
                            .clamp(0.0, 1.0);
                        let t = if f == "COLORSCALE_HIGH_GOOD" {
                            1.0 - t
                        } else {
                            t
                        };
                        let (a, b, u) = if t < 0.5 {
                            (stops[0], stops[1], t / 0.5)
                        } else {
                            (stops[1], stops[2], (t - 0.5) / 0.5)
                        };
                        mix(a, b, u)
                    };
                    let bw = (tw + 16.0).max(48.0).min(widths[k] - 4.0);
                    let x0 = if a == "end" { x + 6.0 - bw } else { x - 6.0 };
                    s.push_str(&format!(
                        "<rect x=\"{x0:.1}\" y=\"{ry:.1}\" width=\"{bw:.1}\" height=\"18\" rx=\"5\" fill=\"{}\"/><rect x=\"{x0:.1}\" y=\"{ry:.1}\" width=\"3\" height=\"18\" fill=\"{}\"/>",
                        hex(mix(th.colors.card, cs, 0.22)),
                        hex(cs),
                        ry = y - 13.0,
                    ));
                    (fill, true)
                }
                (Some("BADGE"), _) if !t.is_empty() => {
                    use crate::thresholds::Status;
                    let base = match crate::diagram::badge_status(&t) {
                        Some(Status::Good) => th.colors.positive,
                        Some(Status::Warn) => th.colors.warning,
                        Some(Status::Bad) => th.colors.negative,
                        _ => th.colors.muted,
                    };
                    let (bg, ink) = th.badge_colors(base);
                    let bw = (tw + 14.0).min(widths[k] - 4.0);
                    let x0 = if a == "end" { x + 7.0 - bw } else { x - 7.0 };
                    s.push_str(&format!(
                        "<rect x=\"{x0:.1}\" y=\"{ry:.1}\" width=\"{bw:.1}\" height=\"18\" rx=\"9\" fill=\"{}\"/>",
                        hex(bg),
                        ry = y - 13.0,
                    ));
                    (hex(ink), true)
                }
                (None, Some(n)) if c.p.bars && c.p.max_abs > 0.0 => {
                    let frac = (n.abs() / c.p.max_abs).clamp(0.02, 1.0);
                    let bw = frac * (widths[k] - 24.0).max(8.0);
                    let color = if n < 0.0 {
                        th.colors.negative
                    } else {
                        th.colors.accent
                    };
                    s.push_str(&format!(
                        "<rect x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{bw:.1}\" height=\"3\" rx=\"1.5\" fill=\"{}\" opacity=\"0.32\"/>",
                        hex(color),
                        bx = xs[k] + widths[k] - 8.0 - bw,
                        by = y + 3.0,
                    ));
                    (fill, bold)
                }
                _ => (fill, bold),
            };
            let weight = if bold { " font-weight=\"600\"" } else { "" };
            s.push_str(&format!(
                "<text x=\"{x:.1}\" y=\"{y:.0}\" text-anchor=\"{a}\" fill=\"{fill}\"{weight}>{shown}{tip}</text>"
            ));
        }
        if r + 1 < max_rows {
            s.push_str(&format!(
                "<line x1=\"12\" y1=\"{ly:.0}\" x2=\"{x2:.0}\" y2=\"{ly:.0}\" stroke=\"{line}\" stroke-width=\"0.6\"/>",
                ly = y + 7.0,
                x2 = w - 12.0
            ));
        }
    }
    let mut y = top + 23.0 + max_rows as f64 * row_h;
    if nrow > max_rows {
        y += row_h;
        s.push_str(&format!(
            "<text x=\"12\" y=\"{y:.0}\" fill=\"{muted}\">… {} more rows</text>",
            nrow - max_rows,
            y = y - 6.0
        ));
    }
    if show_totals {
        // the double rule, then the totals
        let ly = y + 4.0;
        s.push_str(&format!(
            "<line x1=\"12\" y1=\"{ly:.1}\" x2=\"{x2:.0}\" y2=\"{ly:.1}\" stroke=\"{ink}\" stroke-width=\"0.8\"/>\
             <line x1=\"12\" y1=\"{ly2:.1}\" x2=\"{x2:.0}\" y2=\"{ly2:.1}\" stroke=\"{ink}\" stroke-width=\"0.8\"/>",
            ly2 = ly + 2.5,
            x2 = w - 12.0
        ));
        let ty = ly + row_h - 2.0;
        s.push_str(&format!(
            "<text x=\"12\" y=\"{ty:.0}\" font-size=\"10\" font-weight=\"700\" letter-spacing=\"0.6\" fill=\"{muted}\">TOTAL</text>"
        ));
        for (k, t) in totals.iter().enumerate() {
            if let Some((agg, t)) = t {
                let (x, a) = anchor(k);
                // a mean / median / min / max says so, as the browser's tag
                let tag = if agg == "sum" {
                    String::new()
                } else {
                    format!(
                        "<tspan font-size=\"9\" font-weight=\"600\" letter-spacing=\"0.4\" fill=\"{muted}\">{} </tspan>",
                        esc(agg)
                    )
                };
                s.push_str(&format!(
                    "<text x=\"{x:.1}\" y=\"{ty:.0}\" text-anchor=\"{a}\" font-weight=\"700\" fill=\"{ink}\">{tag}{}</text>",
                    esc(t)
                ));
            }
        }
    }
    s.push_str("</g></svg>");
    s
}

/// `{name}` placeholders of a `::LINK` table cell, filled from the row at
/// `r`: `{value}` is the row's first column (`value_idx`, as the browser's
/// table reads it — `k0` in `web/app.js` `renderTable`), `{column}` any
/// named column of the same row — URL-encoded. Mirrors the browser's
/// `fillLink` / `linkCell` (web/app.js), so a headless/served table link
/// cell fills the same template the interactive one does (#327).
fn fill_link_row(
    tpl: &str,
    rows: &[(String, Vec<Value>)],
    r: usize,
    value_idx: Option<usize>,
) -> String {
    let lookup = |name: &str| -> String {
        let v = if name == "value" {
            value_idx
                .and_then(|i| rows.get(i))
                .and_then(|(_, vs)| vs.get(r))
        } else {
            // The row's own column names — a case-sensitive lookup, as a JS
            // object property read is (`vars[k]` in web/app.js `linkCell`).
            rows.iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, vs)| vs.get(r))
        };
        v.map(value_str).unwrap_or_default()
    };
    let chars: Vec<char> = tpl.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            let start = i + 1;
            let mut j = start;
            if j < chars.len() && (chars[j].is_ascii_alphabetic() || chars[j] == '_') {
                j += 1;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                if j < chars.len() && chars[j] == '}' {
                    let name: String = chars[start..j].iter().collect();
                    out.push_str(&url_encode_component(&lookup(&name)));
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `encodeURIComponent`-equivalent percent-encoding (the unreserved set:
/// letters, digits, `- _ . ! ~ * ' ( )`), matching the browser's `fillLink`.
fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The filled `::LINK` target as an `href` for the headless/served page,
/// which has no tabs (every `::TAB`'s panels are flattened onto one page —
/// see `execute` / `src/bin/serve.rs` `render_dashboard_page`): `#Tab?v.x=1`
/// keeps only `?v.x=1` (a same-page reload that sets the variable — there is
/// no tab to jump to), `?v.x=1`, `/d/<id>?…` and an `http(s)://` URL are kept
/// whole. `None` when there is nothing safe or useful to link to (another
/// scheme, or a bare `#Tab` with no variable to set).
fn headless_link_href(url: &str) -> Option<String> {
    // A backslash, control character or non-space whitespace anywhere in the
    // part we actually emit lets a browser reinterpret the URL (e.g.
    // `/\evil.example` is read as `//evil.example`, an off-site,
    // protocol-relative link; a tab/LF/CR is stripped by the WHATWG URL
    // parser, which can smuggle a scheme change past this prefix check) even
    // though the checks below see a safe-looking prefix. A literal ASCII
    // space has none of those effects — a URL parser percent-encodes it in
    // place rather than stripping or reinterpreting it — so it is encoded
    // below instead of failing the whole link (#340 C).
    let has_unsafe_char = |s: &str| {
        s.chars()
            .any(|c| c == '\\' || (c.is_whitespace() && c != ' ') || c.is_control())
    };
    let encode_space = |s: &str| s.replace(' ', "%20");
    let url = url.trim();
    if let Some(rest) = url.strip_prefix('#') {
        // The tab name before `?` is discarded headless (see the doc
        // comment) and may legitimately contain spaces (`#Stock & pipeline`),
        // so only the emitted query string needs the unsafe-char check.
        let q = rest.find('?')?;
        let qs = encode_space(&rest[q..]);
        return (qs.len() > 1 && !has_unsafe_char(&qs)).then_some(qs);
    }
    let url = encode_space(url);
    if has_unsafe_char(&url) {
        return None;
    }
    if url.starts_with('?') || (url.starts_with('/') && !url.starts_with("//")) {
        return Some(url);
    }
    let low = url.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return Some(url);
    }
    None
}

/// The cell's visible text for a filled `::LINK` — never the raw URL (an
/// internal `?v.x=…` / `#Tab…` is plumbing, not something to show), matching
/// the browser's `linkCell` label (web/app.js): the tab name for `#Tab…`,
/// "Open ↗" for an external `http(s)` URL, else "Open →".
fn link_label(url: &str) -> String {
    let url = url.trim();
    if let Some(rest) = url.strip_prefix('#') {
        let tab = rest.split('?').next().unwrap_or("").trim();
        if !tab.is_empty() {
            return format!("{tab} →");
        }
    }
    let low = url.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        "Open ↗".to_string()
    } else {
        "Open →".to_string()
    }
}

/// Line height of a headless ::MARKDOWN box.
pub(crate) const MD_LINE: f64 = 18.0;
/// Gap (px) below a block `MdLine::Image` row before the next line (#601
/// review N5) — close to [`MD_LINE`], the gap a text paragraph already
/// gets ABOVE it (the blank `MdLine::Text("")` [`markdown_lines`] pushes
/// ahead of every block), so the whitespace around an image reads roughly
/// even instead of a wide gap above and a narrow one below.
pub(crate) const MD_IMAGE_GAP: f64 = 16.0;

/// A static ::IMAGE panel's resolved content (#514).
struct ImagePanel {
    src: String,
    alt: String,
    caption: Option<String>,
}

/// `rows`/`roles` as an ::IMAGE panel, if it is one. `dark` picks
/// ::IMAGE_DARK when set, else falls back to ::IMAGE. `::ALT` is read even
/// when `''` (decorative — no fallback then); when ::ALT is absent
/// entirely, the alt text falls back to ::TITLE, then ::LABEL (decision 4).
fn image_panel(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
    dark: bool,
) -> Option<ImagePanel> {
    let text_of = |role: Role| -> Option<String> {
        let (i, _) = roles.iter().find(|(_, r)| *r == role)?;
        column_at(rows, *i)
            .and_then(|(_, v)| v.first())
            .map(value_str)
    };
    let src = (dark.then(|| text_of(Role::ImageDark)).flatten())
        .or_else(|| text_of(Role::Image))
        .filter(|s| !s.trim().is_empty())?;
    let alt = if roles.iter().any(|(_, r)| *r == Role::Alt) {
        text_of(Role::Alt).unwrap_or_default()
    } else {
        text_of(Role::Title)
            .or_else(|| text_of(Role::Label))
            .unwrap_or_default()
    };
    let caption = text_of(Role::Label).filter(|s| !s.trim().is_empty());
    Some(ImagePanel { src, alt, caption })
}

/// `src`'s href for a static `<image href=…>`: `data:`/`https:` sources are
/// used as-is; a relative path is inlined from `asset_root`'s `assets/`
/// folder as a `data:` URI (PR B: [`crate::image::resolve_relative`]) when
/// one is given and accepts it; anything else — no root, a path not under
/// `assets/`, a refused file, or anything [`crate::image::src_ok`] itself
/// rejects — draws the alt-text placeholder instead (`None`).
fn image_href(src: &str, asset_root: Option<&std::path::Path>) -> Option<String> {
    use crate::image::{resolve_relative, src_ok, SrcKind};
    match src_ok(src) {
        SrcKind::Data(_) | SrcKind::Https => Some(src.to_string()),
        SrcKind::Relative => resolve_relative(src, asset_root)
            .map(|(mime, bytes)| crate::host::app_brand::data_uri(&mime, &bytes)),
        SrcKind::Bad(_) => None,
    }
}

/// #1516 S4: each column of a ```` ```{=columns} ```` block as HTML (its
/// Markdown rendered as prose is, pictures from the report's `assets/`).
fn column_html(
    mut nodes: Vec<serde_json::Value>,
    rows: &[(String, Vec<Value>)],
    o: &RenderOptions,
) -> Vec<serde_json::Value> {
    use serde_json::Value as J;
    fn text(v: &J) -> String {
        match v {
            J::String(s) => s.clone(),
            J::Array(a) => a.iter().map(text).collect(),
            J::Object(m) => m.get("c").map(text).unwrap_or_default(),
            _ => String::new(),
        }
    }
    for n in nodes.iter_mut() {
        if n.get("raw").and_then(J::as_str) != Some("columns") {
            continue;
        }
        let Ok(mut v) = serde_json::from_str::<J>(&text(&n["c"])) else {
            continue;
        };
        if let Some(cols) = v["columns"].as_array_mut() {
            for c in cols {
                let md = c["md"].as_str().unwrap_or("").to_string();
                c["html"] = J::String(markdown_html(&md, rows, o));
            }
        }
        n["c"] = J::Array(vec![J::String(v.to_string())]);
    }
    nodes
}

/// #1523: the pictures of a ```` ```{=shapes} ```` block's cards as `data:`
/// URIs from the report's `assets/` (dropped when they can't be read).
fn shape_pictures(
    mut nodes: Vec<serde_json::Value>,
    asset_root: Option<&std::path::Path>,
) -> Vec<serde_json::Value> {
    use serde_json::Value;
    fn text(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().map(text).collect(),
            Value::Object(m) => m.get("c").map(text).unwrap_or_default(),
            _ => String::new(),
        }
    }
    for n in nodes.iter_mut() {
        if n.get("raw").and_then(Value::as_str) != Some("shapes") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&text(&n["c"])) else {
            continue;
        };
        let mut sh = crate::shapes::Shapes::from_json(&v);
        if !sh.shapes.iter().any(|s| s.picture.is_some()) {
            continue;
        }
        for s in &mut sh.shapes {
            s.picture = s.picture.take().and_then(|p| image_href(&p, asset_root));
        }
        n["c"] = Value::Array(vec![Value::String(sh.json().to_string())]);
    }
    nodes
}

/// `src`'s own aspect (width, height): decoded from a `data:` payload, or
/// (PR B) read from `asset_root`'s `assets/` folder for a relative path —
/// either way via [`crate::image::intrinsic_size`]. [`crate::image::FALLBACK_ASPECT`]
/// when there's nothing to read (an `https:`/bad source, no root, or a size
/// that can't be read).
fn image_aspect(src: &str, asset_root: Option<&std::path::Path>) -> (f64, f64) {
    use crate::image::{
        decode_data_uri, intrinsic_size, resolve_relative, src_ok, SrcKind, FALLBACK_ASPECT,
    };
    let payload = match src_ok(src) {
        SrcKind::Data(_) => decode_data_uri(src),
        SrcKind::Relative => resolve_relative(src, asset_root),
        SrcKind::Https | SrcKind::Bad(_) => None,
    };
    payload
        .and_then(|(mime, bytes)| intrinsic_size(&bytes, &mime))
        .unwrap_or(FALLBACK_ASPECT)
}

/// The text of a ::MARKDOWN panel, if it is one.
pub(crate) fn markdown_text(
    rows: &[(String, Vec<Value>)],
    roles: &[(usize, Role)],
) -> Option<String> {
    let (i, _) = roles.iter().find(|(_, r)| matches!(r, Role::Markdown))?;
    column_at(rows, *i)
        .and_then(|(_, v)| v.first())
        .map(value_str)
}

/// A `'caption'::MARKDOWN_STYLE` statement's text (#692), if it is one.
fn caption_text(rows: &[(String, Vec<Value>)], roles: &[(usize, Role)]) -> Option<String> {
    let (i, _) = roles.iter().find(|(_, r)| *r == Role::MarkdownStyle)?;
    let style = column_at(rows, *i)?.1.first().map(value_str)?;
    if !crate::roles::is_caption_style(&style) {
        return None;
    }
    markdown_text(rows, roles)
}

/// The static HTML pages' captions (#692: `dashboard <file>.sql`'s export,
/// a served dashboard's no-script page): when `prev_rows` / `prev_roles` (a
/// panel, as queried) is a chart and `rows` / `roles` a
/// `'caption'::MARKDOWN_STYLE` statement, its text — `{{values}}` filled,
/// HTML-escaped, a paragraph per blank-line block — for the chart's figure.
pub fn caption_html(
    prev_rows: &[serde_json::Map<String, serde_json::Value>],
    prev_roles: &[(usize, Role)],
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
    o: &RenderOptions,
) -> Option<String> {
    if !is_chart(&crate::sql::result_columns(prev_rows), prev_roles, o) {
        return None;
    }
    let cols = crate::sql::result_columns(rows);
    let html = markdown_html(&caption_text(&cols, roles)?, &cols, o);
    Some(format!("<div class=\"dp-caption md-body\">{html}</div>"))
}

/// [`caption_html`] under a contract plot call (#1520): no chart check —
/// the call is always a plot.
pub fn contract_caption_html(
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
    o: &RenderOptions,
) -> Option<String> {
    let cols = crate::sql::result_columns(rows);
    let html = markdown_html(&caption_text(&cols, roles)?, &cols, o);
    Some(format!("<div class=\"dp-caption md-body\">{html}</div>"))
}

/// A chart's `'caption'::MARKDOWN_STYLE` text as bare HTML (#1468: a
/// PDF's figure caption) — [`caption_html`] without its wrapper.
pub fn caption_body_html(
    prev_rows: &[serde_json::Map<String, serde_json::Value>],
    prev_roles: &[(usize, Role)],
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
    o: &RenderOptions,
) -> Option<String> {
    if !is_chart(&crate::sql::result_columns(prev_rows), prev_roles, o) {
        return None;
    }
    let cols = crate::sql::result_columns(rows);
    Some(markdown_html(&caption_text(&cols, roles)?, &cols, o))
}

/// A ::MARKDOWN panel as its `::TITLE` and bare HTML (#1468: a PDF's prose).
pub fn markdown_body_html(
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
    o: &RenderOptions,
) -> Option<(Option<String>, String)> {
    let cols = crate::sql::result_columns(rows);
    let md = markdown_text(&cols, roles)?;
    Some((title_of(&cols, roles), markdown_html(&md, &cols, o)))
}

/// A ::MARKDOWN text as HTML for a static page (#1345): the browser's own
/// rendering (`crate::markdown_html`), its `{{values}}` filled from `rows`,
/// a formula as readable text, an image inlined from the dashboard's
/// `assets/` (or a `data:` URI) — never fetched from elsewhere, so an
/// `https:` image shows its alt text.
pub fn markdown_html(md: &str, rows: &[(String, Vec<Value>)], o: &RenderOptions) -> String {
    markdown_html_with(md, rows, o, true)
}

/// [`markdown_html`] for a typeset document (PDF, Word, PowerPoint): its
/// ```` ```{=columns} ```` blocks stay raw, for the document's own columns.
fn markdown_html_doc(md: &str, rows: &[(String, Vec<Value>)], o: &RenderOptions) -> String {
    markdown_html_with(md, rows, o, false)
}

fn markdown_html_with(
    md: &str,
    rows: &[(String, Vec<Value>)],
    o: &RenderOptions,
    columns: bool,
) -> String {
    let mut budget = MD_IMAGE_BUDGET_BYTES;
    let root = o.asset_root.as_deref();
    let mut image = |src: &str| md_image(src, root, &mut budget).map(|(href, _)| href);
    let mut mo = crate::markdown_html::Opts {
        breaks: false,
        tex_text: true,
        image: &mut image,
    };
    let html = crate::markdown_html::render_with_values(md, rows, &o.locale, &mut mo);
    if !columns {
        return html;
    }
    static_columns(&html, &mut |t: &str| {
        let mut mo = crate::markdown_html::Opts {
            breaks: false,
            tex_text: true,
            image: &mut image,
        };
        crate::markdown_html::render_with_values(t, rows, &o.locale, &mut mo)
    })
}

/// A report's ```` ```{=columns} ```` blocks (#1516 S4), which the Markdown
/// renderer keeps hidden, as columns side by side: each at its width (the
/// rest shared by those without one), its Markdown through `md`.
fn static_columns(html: &str, md: &mut dyn FnMut(&str) -> String) -> String {
    const OPEN: &str = "<pre class=\"md-raw\" data-raw=\"columns\" hidden><code>";
    const CLOSE: &str = "</code></pre>";
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(a) = rest.find(OPEN) {
        let Some(b) = rest[a..].find(CLOSE) else {
            break;
        };
        out.push_str(&rest[..a]);
        let json = crate::format::unescape_xml(&rest[a + OPEN.len()..a + b]);
        let cols = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| v["columns"].as_array().cloned());
        match cols {
            Some(cols) => {
                out.push_str("<div class=\"dp-columns\">");
                for c in &cols {
                    let style = c["width"]
                        .as_f64()
                        .filter(|w| *w > 0.0 && *w <= 1.0)
                        .map(|w| format!(" style=\"flex:0 0 {:.2}%\"", w * 100.0))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "<div class=\"dp-column\"{style}>{}</div>",
                        md(c["md"].as_str().unwrap_or(""))
                    ));
                }
                out.push_str("</div>");
            }
            None => out.push_str(&rest[a..a + b + CLOSE.len()]),
        }
        rest = &rest[a + b + CLOSE.len()..];
    }
    out.push_str(rest);
    out
}

/// A ::MARKDOWN panel's content for a static page (#1345), if it is one:
/// its ::TITLE bar and its text as HTML (`markdown_html`) — a 'details'
/// ::MARKDOWN_TONE folds it, open, under its label (`fold`).
pub fn markdown_panel_html(
    rows: &[serde_json::Map<String, serde_json::Value>],
    roles: &[(usize, Role)],
    fold: Option<&str>,
    o: &RenderOptions,
) -> Option<String> {
    let cols = crate::sql::result_columns(rows);
    let md = markdown_text(&cols, roles)?;
    let title = title_of(&cols, roles)
        .map(|t| format!("<figcaption class=\"panel-title\">{}</figcaption>", esc(&t)))
        .unwrap_or_default();
    let body = format!(
        "<div class=\"md-body\">{}</div>",
        markdown_html(&md, &cols, o)
    );
    Some(match fold {
        Some(label) => format!(
            "{title}<details class=\"md-details\" open><summary>{}</summary>{body}</details>",
            esc(label)
        ),
        None => format!("{title}{body}"),
    })
}

/// Caption text size and line height (smaller than a ::MARKDOWN box's 13 px
/// text, which [`markdown_lines`] wraps for: it wraps a caption at the width
/// that many more characters take).
const MD_FONT: f64 = 13.0;
const CAPTION_FONT: f64 = 11.5;
const CAPTION_LINE: f64 = 16.0;

/// The height of a chart card's captions at card width `w` (0 with none):
/// a rule, then each caption's wrapped lines.
fn captions_height(captions: &[String], w: f64) -> f64 {
    if captions.is_empty() {
        return 0.0;
    }
    let lines: usize = captions
        .iter()
        .map(|c| markdown_lines(c, w * MD_FONT / CAPTION_FONT).len())
        .sum();
    14.0 + lines as f64 * CAPTION_LINE
}

/// A chart card's captions (#692) under the chart: a thin rule, then the
/// text in the muted ink — wrapped, no rich formatting (as a ::MARKDOWN
/// box's static text).
fn captions_svg(captions: &[String], place: Place, w: f64, h: f64, t: &ResolvedTheme) -> String {
    let pad = 14.0;
    let mut svg = svg_open(place, format!("{w:.0}"), format!("{h:.0}"));
    svg.push_str(&format!(
        "<line x1=\"{pad}\" y1=\"2\" x2=\"{:.1}\" y2=\"2\" stroke=\"{}\" stroke-width=\"1\"/>\
         <g class=\"dp-caption\" font-family=\"{}\" font-size=\"{CAPTION_FONT}\" fill=\"{}\">",
        w - pad,
        hex(t.colors.line),
        esc(&t.font.family),
        hex(t.colors.muted),
    ));
    let mut y = 2.0 + CAPTION_LINE;
    for c in captions {
        for line in markdown_lines(c, w * MD_FONT / CAPTION_FONT) {
            if let MdLine::Text(text) = line {
                if !text.is_empty() {
                    svg.push_str(&format!(
                        "<text x=\"{pad}\" y=\"{y:.0}\">{}</text>",
                        markdown_line_svg(&text)
                    ));
                }
            }
            y += CAPTION_LINE;
        }
    }
    svg.push_str("</g></svg>");
    svg
}

/// How a panel's outer SVG `<rect>` is drawn (#536): today's bordered card
/// (`Card` — every panel but a styled `::MARKDOWN`), nothing at all
/// (`Plain` — the page background shows through) or a tinted box with a
/// left accent bar (`Callout`). Mirrors the browser's `.md-box` / `.md-
/// plain` (web/theme-base.css) and `resolveMdStyle()` (web/app.js); the
/// icon itself stays browser-only.
enum PanelChrome {
    Card,
    Plain,
    Callout {
        fill: Rgb,
        border: Rgb,
        bar: Rgb,
    },
    /// A 'card' with a `::MARKDOWN_TONE` (#659): the card plus a thin left
    /// accent bar (the browser's `.md-tone`; its small label stays
    /// browser/HTML-only).
    Tone {
        bar: Rgb,
    },
}

/// `roles`/`rows`'s [`PanelChrome`]: `Card` for every panel that isn't a
/// `::MARKDOWN`; otherwise [`crate::roles::resolve_markdown_chrome`] of its
/// own `::MARKDOWN_STYLE` cell, `::CALLOUT`'s presence, its `::MARKDOWN_TONE` and `md_default`
/// (the dashboard's own `-- @markdown_style`). A static render has no
/// backdrop to alpha-blend a translucent wash against, so the tinted fill
/// approximates the browser's look by mixing the kind's colour into the
/// card colour instead — the same recipe as the existing `badge-warn-bg` /
/// `badge-good-bg` tokens (`src/theme.rs`'s `derived_tokens`).
fn panel_chrome(
    roles: &[(usize, Role)],
    rows: &[(String, Vec<Value>)],
    md_default: Option<&str>,
    t: &ResolvedTheme,
) -> PanelChrome {
    if !roles.iter().any(|(_, r)| matches!(r, Role::Markdown)) {
        return PanelChrome::Card;
    }
    let text_of = |role: Role| -> Option<String> {
        let (i, _) = roles.iter().find(|(_, r)| *r == role)?;
        column_at(rows, *i)
            .and_then(|(_, v)| v.first())
            .map(value_str)
    };
    let explicit = text_of(Role::MarkdownStyle);
    let callout_present = roles.iter().any(|(_, r)| matches!(r, Role::Callout));
    let tone = text_of(Role::MarkdownTone);
    let (style, tone) = crate::roles::resolve_markdown_chrome(
        explicit.as_deref(),
        callout_present,
        tone.as_deref(),
        md_default,
    );
    match style {
        "plain" => PanelChrome::Plain,
        "card" => match tone {
            Some((tone, _)) => PanelChrome::Tone {
                bar: crate::theme::tone_color(&t.colors, tone),
            },
            None => PanelChrome::Card,
        },
        _ => {
            let kind = crate::roles::callout_kind(&text_of(Role::Callout).unwrap_or_default());
            let dark = luminance(t.colors.card) < 0.25;
            let m = if dark { 0.22 } else { 0.12 };
            let base = match kind {
                "warning" => t.colors.warning,
                "success" => t.colors.positive,
                _ => t.colors.accent,
            };
            PanelChrome::Callout {
                fill: mix(t.colors.card, base, m),
                border: mix(t.colors.card, base, (m * 1.5).min(1.0)),
                bar: base,
            }
        }
    }
}

/// `{{name}}` / `{{name:fmt}}` in a ::MARKDOWN panel's text, filled from the
/// statement's own row (`crate::sql::MD_PREFIX`'s `"md:name"` columns, else a
/// `*`-expanded column of that name — `crate::lint::md_column`). The headless
/// / served counterpart of the browser's `markdownWithValues` (web/app.js),
/// minus the rich-text rendering itself — only the value substitution, which
/// does not depend on a script. An unknown column, or anything that is not a
/// `{{…}}` placeholder (a `$…$` TeX formula, `**bold**`, …), is left exactly
/// as written for `markdown_lines` below to handle (#327).
///
/// Each value goes in inert ([`inert_value`]): [`markdown_lines`] shows it
/// as written, never as Markdown, and drops it from an image or link URL,
/// as the HTML path does (#1426).
pub(crate) fn markdown_fill(md: &str, rows: &[(String, Vec<Value>)], l: &Locale) -> String {
    markdown_fill_with(md, rows, l, &mut inert_value)
}

/// Brackets a filled `{{name}}` value in the text [`markdown_fill`] hands
/// to [`markdown_lines`].
const VAL_OPEN: char = '\u{E0FE}';
const VAL_CLOSE: char = '\u{E0FF}';
/// ASCII punctuation in a value is shifted to `U+E100 + c`, so no Markdown
/// (emphasis, links, `$` math, list or heading marks) reads it.
const VAL_SHIFT: u32 = 0xE100;

/// A filled value, inert for [`markdown_lines`]: bracketed, its ASCII
/// punctuation shifted out of Markdown's reach, line breaks as spaces.
fn inert_value(v: String) -> String {
    let mut o = String::with_capacity(v.len() + 8);
    o.push(VAL_OPEN);
    for c in v.chars() {
        match c {
            '\n' | '\r' | '\t' => o.push(' '),
            c if c.is_ascii_punctuation() => {
                o.push(char::from_u32(VAL_SHIFT + c as u32).unwrap_or(c));
            }
            c => o.push(c),
        }
    }
    o.push(VAL_CLOSE);
    o
}

/// Text with its inert values back as written.
pub(crate) fn plain_values(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c as u32 {
            0xE0FE | 0xE0FF => None,
            u @ 0xE121..=0xE17E => char::from_u32(u - VAL_SHIFT),
            _ => Some(c),
        })
        .collect()
}

/// A URL without its inert values (a placeholder in a URL is dropped).
fn drop_values(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0;
    for c in s.chars() {
        match c {
            VAL_OPEN => depth += 1,
            VAL_CLOSE => depth = 0,
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// [`markdown_fill`], with each filled value passed through `put` (the
/// static HTML export puts an inert token in its place, filled in after the
/// Markdown is rendered — `crate::markdown_html::render_with_values`).
pub(crate) fn markdown_fill_with(
    md: &str,
    rows: &[(String, Vec<Value>)],
    l: &Locale,
    put: &mut dyn FnMut(String) -> String,
) -> String {
    let keys: Vec<&String> = rows.iter().map(|(n, _)| n).collect();
    let mut out = String::new();
    let mut rest = md;
    loop {
        let Some(a) = rest.find("{{") else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..a]);
        let Some(b) = rest[a + 2..].find("}}") else {
            out.push_str(&rest[a..]);
            break;
        };
        let inner = &rest[a + 2..a + 2 + b];
        let next = &rest[a + 2 + b + 2..];
        let (name, spec) = match inner.split_once(':') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let ident = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == ' ');
        let filled = ident
            .then(|| crate::lint::md_column(keys.iter().copied(), name))
            .flatten()
            .and_then(|key| rows.iter().find(|(n, _)| n == key))
            .and_then(|(_, vs)| vs.first())
            .map(|v| md_format_value(v, spec, l));
        match filled {
            Some(text) => out.push_str(&put(text)),
            None => {
                out.push_str("{{");
                out.push_str(inner);
                out.push_str("}}");
            }
        }
        rest = next;
    }
    out
}

/// One `{{col:fmt}}` value: money / percent / compact / metric (numbers, as
/// the KPI roles), `text` as written, `date` as the stored value reads
/// (headless: no locale reformat); no spec = a plain grouped number or the
/// value as written. Mirrors the browser's `mdValue` (web/app.js).
fn md_format_value(v: &Value, spec: Option<&str>, l: &Locale) -> String {
    if matches!(v, Value::Na) {
        return "–".to_string();
    }
    let spec = spec.map(|s| s.to_ascii_lowercase());
    if let Some(fmt) = spec.as_deref().and_then(md_metric_fmt) {
        if let Some(n) = v.as_f64() {
            return crate::format::format_number_l(n, fmt, l);
        }
    }
    match spec.as_deref() {
        Some("text") | Some("date") => value_str(v),
        _ => match v.as_f64() {
            Some(n) => crate::format::format_number_l(n, crate::MetricFmt::Plain, l),
            None => value_str(v),
        },
    }
}

/// `{{col:fmt}}` → [`MetricFmt`](crate::MetricFmt) (`web/app.js` `MD_FMT`).
fn md_metric_fmt(spec: &str) -> Option<crate::MetricFmt> {
    use crate::MetricFmt::*;
    Some(match spec {
        "money" | "currency" | "usd" | "eur" | "dollar" => Money,
        "percent" | "pct" => Percent,
        "compact" => Compact,
        "metric" | "number" | "num" => Plain,
        _ => return None,
    })
}

/// A forced line break in [`markdown_lines`]' word list (around `$$…$$`).
const MD_BREAK: &str = "\u{E003}";

/// 13 px is the ::MARKDOWN body's own font size (`markdown_panel_svg` /
/// `render_panel_svg`'s `md-text` group) — [`markdown_lines`] wraps against
/// it, not a guessed chars-per-line count.
const MD_SIZE: f64 = 13.0;

/// One line of a static `::MARKDOWN` panel's content (#524). Plain wrapped
/// text, same as before — or a markdown image that is the WHOLE of its own
/// paragraph (a block figure — #514's own motivating examples, an SVG
/// infographic, are all this shape; this renderer has no inline image
/// layout, so an image mixed with other text in the same paragraph still
/// falls back to `[alt]`/the raw syntax as plain text, same as before
/// #524), kept UNRESOLVED (`src`, not a `data:` href) — #601 review S1:
/// resolving every block image up front, including ones a caller will
/// never actually draw (past its panel's own height cutoff), read
/// arbitrarily many files into memory and base64-encoded them for
/// nothing. [`md_image`] / [`md_image_aspect`] resolve one LAZILY, only
/// when a caller is actually about to draw or measure it, through
/// #514/#554's own source rules — not a new one.
#[derive(Debug, PartialEq)]
pub(crate) enum MdLine {
    Text(String),
    Image { src: String, alt: String },
}

/// Trims a paragraph, markdown is one in whole `![alt](src)` and nothing
/// else — `(alt, src)` if so. The same manual bracket-scan style
/// [`markdown_lines`]' own inline image handling already uses (no `regex`
/// dependency for this crate's wasm build). `src`'s optional CommonMark
/// title (`src "title"` / `src 'title'`, #601 review N2) is stripped —
/// `crate::image::src_ok` rejects a bare quote, so a titled source used to
/// always fall back to `[alt]`; the title text itself has nowhere to show
/// in this headless renderer (no hover tooltip on plain SVG text; the
/// `<image>` row this becomes already gets its own SVG `<title>` from the
/// alt text) and is simply dropped, not shown anywhere.
fn whole_paragraph_image(trimmed: &str) -> Option<(String, String)> {
    let rest = trimmed.strip_prefix("![")?;
    let b = rest.find("](")?;
    let after = &rest[b + 2..];
    let c = after.find(')')?;
    if !after[c + 1..].trim().is_empty() {
        return None; // trailing content after the `)` — not the WHOLE paragraph
    }
    Some((
        rest[..b].to_string(),
        strip_image_title(&after[..c]).to_string(),
    ))
}

/// `src "title"` / `src 'title'` → `src` (#601 review N2) — see
/// [`whole_paragraph_image`]'s own comment for why the title is dropped,
/// not shown. A quote not preceded by a space (so not a title at all, just
/// a malformed source) is left as-is — `src_ok` then correctly rejects it.
fn strip_image_title(spec: &str) -> &str {
    let t = spec.trim_end();
    let Some(q @ ('"' | '\'')) = t.chars().last() else {
        return spec;
    };
    let body = &t[..t.len() - q.len_utf8()];
    let Some(open) = body.rfind(q) else {
        return spec;
    };
    let before = &body[..open];
    if before.ends_with(' ') {
        before.trim_end()
    } else {
        spec
    }
}

/// Per-panel byte budget for resolving markdown block images (#601 review
/// S1) — shared across every image ONE height-estimate or render pass
/// actually resolves for a single `::MARKDOWN` panel (a fresh budget each
/// call — the CLI path's own two passes, estimate then render, #601 S2,
/// get roughly this much each, not a combined cap across both). A `data:`
/// source is already capped near 1.5 MB by `crate::image::MAX_SRC_CHARS`;
/// a `relative` one at `crate::image::DEFAULT_MAX_ASSET_BYTES` (5 MiB)
/// each — this budget just bounds how many of either ONE panel's worth of
/// paragraphs can actually be read/decoded, so a markdown cell of dozens
/// of large block images (an author's mistake, or — the script-free
/// served page resolves `{{col}}` placeholders first — a reflected viewer
/// value) can't read or base64-encode arbitrarily much.
pub(crate) const MD_IMAGE_BUDGET_BYTES: i64 = 8 * 1024 * 1024;

/// An `MdLine::Image`'s `src`, resolved to an embeddable `(href, aspect)` —
/// reusing #514/#554's own source rules exactly
/// ([`crate::image::resolve_relative`] / [`crate::image::intrinsic_size`],
/// no new path handling). Only ever called for a `src` [`markdown_lines`]
/// already classified `Data`/`Relative` (an `Https`/rejected source
/// becomes `MdLine::Text` there directly, never reaching this function) —
/// called LAZILY, only for an image a caller is actually about to draw,
/// never from `markdown_lines` itself (#601 review S1). `budget` (a fresh
/// [`MD_IMAGE_BUDGET_BYTES`] per call site's own loop) is decremented by
/// every file actually read or `data:` payload actually decoded; `None`
/// once it's exhausted (the caller then draws `[alt]` instead, same as a
/// source [`crate::image::resolve_relative`] itself refuses). See
/// [`md_image_aspect`] for the height-ESTIMATE twin, which never builds
/// this (possibly large) href string.
pub(crate) fn md_image(
    src: &str,
    asset_root: Option<&std::path::Path>,
    budget: &mut i64,
) -> Option<(String, (f64, f64))> {
    use crate::image::{
        decode_data_uri, intrinsic_size, resolve_relative, src_ok, SrcKind, FALLBACK_ASPECT,
    };
    if *budget <= 0 {
        return None;
    }
    let (mime, bytes, href) = match src_ok(src) {
        SrcKind::Data(_) => {
            let (mime, bytes) = decode_data_uri(src)?;
            let href = src.to_string();
            (mime, bytes, href)
        }
        SrcKind::Relative => {
            let (mime, bytes) = resolve_relative(src, asset_root)?;
            let href = crate::host::app_brand::data_uri(&mime, &bytes);
            (mime, bytes, href)
        }
        SrcKind::Https | SrcKind::Bad(_) => return None, // unreachable via markdown_lines' own classification below; defensive
    };
    *budget -= bytes.len() as i64;
    Some((
        href,
        intrinsic_size(&bytes, &mime).unwrap_or(FALLBACK_ASPECT),
    ))
}

/// [`md_image`]'s height-ESTIMATE twin (`render_inner`): same budget-gated
/// resolution, but only the aspect ratio — never builds the href string at
/// all (#601 review S1).
pub(crate) fn md_image_aspect(
    src: &str,
    asset_root: Option<&std::path::Path>,
    budget: &mut i64,
) -> Option<(f64, f64)> {
    use crate::image::{
        decode_data_uri, intrinsic_size, resolve_relative, src_ok, SrcKind, FALLBACK_ASPECT,
    };
    if *budget <= 0 {
        return None;
    }
    let (mime, bytes) = match src_ok(src) {
        SrcKind::Data(_) => decode_data_uri(src)?,
        SrcKind::Relative => resolve_relative(src, asset_root)?,
        SrcKind::Https | SrcKind::Bad(_) => return None,
    };
    *budget -= bytes.len() as i64;
    Some(intrinsic_size(&bytes, &mime).unwrap_or(FALLBACK_ASPECT))
}

/// An `MdLine::Image`'s `<image>` SVG element, boxed at `(x, y, w, h)` —
/// `preserveAspectRatio="xMidYMid meet"` letterboxes it without distortion
/// even though `h` here is only an estimate (from the image's own aspect,
/// capped to the panel's remaining room), the same pattern the standalone
/// `::IMAGE` panel branch (`render_panel_svg`, below) and `image_panel_svg`
/// (`lib.rs`) draw their own `<image>` with too. Shared by this file's own
/// `render_panel_svg` and `lib.rs`'s `markdown_panel_svg` — the two
/// MARKDOWN-image call sites — so there is exactly one `<image>` writer
/// for a markdown figure (#601 review N4: the ::IMAGE panel kind is its
/// own, separate writer in each of those files, not this one — it draws a
/// fixed box with its own title/caption chrome this shape doesn't have).
pub(crate) fn markdown_image_svg(href: &str, alt: &str, x: f64, y: f64, w: f64, h: f64) -> String {
    let alt_title = if alt.is_empty() {
        String::new()
    } else {
        format!("<title>{}</title>", esc(alt))
    };
    format!(
        "<image href=\"{}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" preserveAspectRatio=\"xMidYMid meet\">{alt_title}</image>",
        esc(href),
    )
}

/// The render height (px) an `MdLine::Image` of `aspect` gets within an
/// `avail_w`-wide, `remaining`-tall budget: its own aspect against the full
/// available width, capped to whatever vertical room is left — `None` when
/// there isn't enough of either to be worth drawing (mirrors the `y > h -
/// 8.0` cutoff [`markdown_lines`]' own callers already use for a text
/// line).
pub(crate) fn markdown_image_height(
    aspect: (f64, f64),
    avail_w: f64,
    remaining: f64,
) -> Option<f64> {
    if remaining < 20.0 || avail_w <= 0.0 {
        return None;
    }
    let natural = avail_w * aspect.1 / aspect.0.max(1.0);
    Some(natural.min(remaining))
}

/// Greedy word-wraps `text` into `out` as `MdLine::Text` lines, each at
/// most `avail` px wide (ggplot-rs's own text-width estimate) — the same
/// wrap [`markdown_lines`]' own per-paragraph loop below does for ordinary
/// text, reused for a markdown image's `Https`/rejected text (#601 review
/// N3: a long `https:` url now wraps like any other long text instead of
/// overflowing the panel's right edge as one unbroken line).
fn push_wrapped_text(out: &mut Vec<MdLine>, text: &str, avail: f64) {
    let mut line = String::new();
    for wd in text.split_whitespace() {
        let candidate = if line.is_empty() {
            wd.to_string()
        } else {
            format!("{line} {wd}")
        };
        if !line.is_empty() && ggplot_rs::render::text::text_width(&candidate, MD_SIZE) > avail {
            out.push(MdLine::Text(std::mem::take(&mut line)));
            line = wd.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        out.push(MdLine::Text(line));
    }
}

/// Markdown as plain text lines wrapped to a `w`-wide box (13 px text):
/// emphasis / code / heading marks dropped, `[text](url)` → text, paragraphs
/// separated by an empty line. A formula is rendered to plain text by
/// [`crate::math::tex_to_text`] (#351: this has no KaTeX) — a `$$…$$` one
/// gets lines of its own.
///
/// Wraps by ggplot-rs's own (Hanken Grotesk) pixel-width estimate
/// (`ggplot_rs::render::text::text_width`, the same estimator
/// `truncate_header`/`map::legend` already use elsewhere in this codebase),
/// not a fixed chars-per-line guess (#569: the old guess under-counted how
/// much text actually fits at the browser's real proportional-font width —
/// 5 ragged lines with a wide empty right margin where the browser fits 3).
///
/// An `MdLine::Image` is never produced for an `https:`/rejected source —
/// [`crate::image::src_ok`]'s own classification is cheap (no I/O), so
/// `markdown_lines` decides that much eagerly; only the possibly-expensive
/// part (reading a `relative` file / decoding a `data:` payload, #601
/// review S1) is deferred to [`md_image`]/[`md_image_aspect`], called
/// lazily by a caller that is actually about to draw or measure the image.
pub(crate) fn markdown_lines(md: &str, w: f64) -> Vec<MdLine> {
    // 0.96: a small safety cushion against text_width's own estimate error
    // (it models Hanken Grotesk; a box without that font, e.g. this crate's
    // own rsvg-based PNG crops, substitutes a wider fallback — see
    // rules.md) — tuned by eye against this exact fallback-font rendering
    // so a wrapped line never clips the panel's right edge.
    let avail = ((w - 28.0) * 0.96).max(40.0);
    let mut out: Vec<MdLine> = Vec::new();
    // #601 review N1: an image inside a fenced (```/~~~) or indented (4+
    // leading spaces/tab) code block must not be treated as a live block
    // image — shown as inert text instead, same as any other code content
    // (this renderer has no code-block styling at all, a pre-existing gap;
    // the point here is only to not wrongly EMBED it as a real image). A
    // fence can itself span several `\n\n`-separated paragraphs, so
    // `in_fence` carries across loop iterations; `fence_marks` (this
    // paragraph's own count of fence-marker lines) also guards a
    // self-contained single-paragraph fence, open and close both inside it.
    let mut in_fence = false;
    for para in md.split("\n\n") {
        let trimmed = para.trim();
        let is_indented = para.starts_with("    ") || para.starts_with('\t');
        let fence_marks = trimmed
            .lines()
            .filter(|l| {
                let s = l.trim_start();
                s.starts_with("```") || s.starts_with("~~~")
            })
            .count();
        let was_fenced = in_fence;
        if fence_marks % 2 == 1 {
            in_fence = !in_fence;
        }
        let in_code = was_fenced || fence_marks > 0 || is_indented;
        // #524: the paragraph is nothing but one markdown image — drawn as
        // its own row (or kept/alt-boxed as text), not word-wrapped. An
        // image mixed with other text in the same paragraph falls through
        // to the inline substitution below instead (no inline image layout
        // here).
        if !in_code {
            if let Some((alt, src)) = whole_paragraph_image(trimmed) {
                let (alt, src) = (plain_values(&alt), drop_values(&src));
                if !out.is_empty() {
                    out.push(MdLine::Text(String::new()));
                }
                match crate::image::src_ok(&src) {
                    crate::image::SrcKind::Data(_) | crate::image::SrcKind::Relative => {
                        out.push(MdLine::Image { src, alt });
                    }
                    // #524: a static export never fetches a remote url on
                    // its own account — kept as the raw markdown image
                    // syntax instead of drawing it; #601 review N3: through
                    // the SAME word-wrap as any other text (not pushed as
                    // one raw unbroken line), so a long url wraps instead
                    // of overflowing the panel's right edge.
                    crate::image::SrcKind::Https => {
                        push_wrapped_text(&mut out, &format!("![{alt}]({src})"), avail);
                    }
                    crate::image::SrcKind::Bad(_) => {
                        push_wrapped_text(&mut out, &format!("[{alt}]"), avail);
                    }
                }
                continue;
            }
        }
        let flat = flatten_blocks(trimmed);
        let mut words: Vec<String> = Vec::new();
        for seg in crate::math::spans(&flat) {
            match seg {
                crate::math::Seg::Text(t) => {
                    let mut plain = String::new();
                    let mut rest = t.as_str();
                    // [text](url) → text; ![alt](src) → [alt], except an
                    // `https:` source (#524: kept as the raw markdown image
                    // syntax instead — a static export never fetches a
                    // remote url on its own account, but a reader can still
                    // see and open it this way, unlike `[alt]` dropping the
                    // url entirely). A block image (its own paragraph) is
                    // handled above instead — this loop only ever sees one
                    // mixed inline with other text, where it can't be drawn
                    // as a real image regardless of its source kind.
                    while let Some(a) = rest.find('[') {
                        let Some(b) = rest[a..].find("](").map(|b| a + b) else {
                            break;
                        };
                        let Some(c) = rest[b..].find(')').map(|c| b + c) else {
                            break;
                        };
                        let is_image = a > 0 && rest.as_bytes()[a - 1] == b'!';
                        let pre_end = if is_image { a - 1 } else { a };
                        plain.push_str(&rest[..pre_end]);
                        // #601 review N2: drop an optional title the same
                        // way whole_paragraph_image does.
                        let src = drop_values(strip_image_title(&rest[b + 2..c]));
                        let src = src.as_str();
                        if is_image
                            && matches!(crate::image::src_ok(src), crate::image::SrcKind::Https)
                        {
                            plain.push_str("![");
                            plain.push_str(&rest[a + 1..b]);
                            plain.push_str("](");
                            plain.push_str(src);
                            plain.push(')');
                        } else if is_image {
                            plain.push('[');
                            plain.push_str(&rest[a + 1..b]);
                            plain.push(']');
                        } else {
                            plain.push_str(&rest[a + 1..b]);
                        }
                        rest = &rest[c + 1..];
                    }
                    plain.push_str(rest);
                    let plain = plain.replace(['*', '`'], "").replace("__", "");
                    words.extend(
                        plain
                            .split_whitespace()
                            .filter(|w| !w.chars().all(|c| c == '#'))
                            .map(|w| {
                                if w == LINE_MARK {
                                    MD_BREAK.to_string()
                                } else {
                                    plain_values(w)
                                }
                            })
                            .filter(|w| !w.is_empty()),
                    );
                }
                crate::math::Seg::Math { tex, display } => {
                    if display {
                        words.push(MD_BREAK.into());
                    }
                    words.extend(
                        crate::math::tex_to_text(&tex)
                            .split_whitespace()
                            .map(plain_values)
                            .filter(|w| !w.is_empty()),
                    );
                    if display {
                        words.push(MD_BREAK.into());
                    }
                }
            }
        }
        if words.iter().all(|w| w == MD_BREAK) {
            continue;
        }
        if !out.is_empty() {
            out.push(MdLine::Text(String::new()));
        }
        let mut line = String::new();
        for wd in words {
            if wd == MD_BREAK {
                if !line.is_empty() {
                    out.push(MdLine::Text(std::mem::take(&mut line)));
                }
                continue;
            }
            let candidate = if line.is_empty() {
                wd.clone()
            } else {
                format!("{line} {wd}")
            };
            if !line.is_empty() && ggplot_rs::render::text::text_width(&candidate, MD_SIZE) > avail
            {
                out.push(MdLine::Text(std::mem::take(&mut line)));
                line = wd;
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            out.push(MdLine::Text(line));
        }
    }
    out
}

/// Marks a line that must start a new line in [`markdown_lines`]' wrapped
/// text (a private-use character, never in a dashboard's text).
const LINE_MARK: &str = "\u{E010}";

/// #759: within one paragraph, a list item or a GFM table row starts its
/// own line (the browser shows a list or a table; a static export at least
/// keeps one item per line). A table's separator row is dropped and its
/// cells are joined with " · ".
fn flatten_blocks(para: &str) -> String {
    let para = para.replace(LINE_MARK, "");
    let lines: Vec<&str> = para.lines().collect();
    let is_sep = |l: &str| {
        let t = l.trim().trim_matches('|');
        l.contains('|')
            && !t.is_empty()
            && t.split('|').all(|c| {
                let c = c.trim().trim_start_matches(':').trim_end_matches(':');
                !c.is_empty() && c.chars().all(|ch| ch == '-')
            })
    };
    let has_table = lines.iter().any(|l| is_sep(l));
    let is_item = |l: &str| {
        let t = l.trim_start();
        t.starts_with("- ")
            || t.starts_with("* ")
            || t.starts_with("+ ")
            || t.split_once(". ")
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        if has_table && is_sep(l) {
            continue;
        }
        let row = has_table && l.contains('|');
        let text = if row {
            let t = l.trim();
            let t = t.strip_prefix('|').unwrap_or(t);
            let t = t.strip_suffix('|').unwrap_or(t);
            t.split('|').map(str::trim).collect::<Vec<_>>().join(" · ")
        } else {
            l.to_string()
        };
        if !out.is_empty() && (row || is_item(l)) {
            out.push(format!("{LINE_MARK} {text}"));
        } else {
            out.push(text);
        }
    }
    out.join("\n")
}

/// One [`markdown_lines`] line as SVG text content (escaped). Formula words
/// are now already plain text ([`crate::math::tex_to_text`], #351), so this
/// is no longer anything more than that.
pub(crate) fn markdown_line_svg(line: &str) -> String {
    esc(line)
}

#[cfg(test)]
mod md_tests {
    use super::MdLine;
    use ggplot_rs::prelude::Value;

    /// A test-only unwrap: every line in these (non-image) fixtures is
    /// `MdLine::Text` — panics (with a clear message) if #524's image
    /// handling ever misclassifies one of them.
    fn text_of(l: &MdLine) -> &str {
        match l {
            MdLine::Text(t) => t,
            MdLine::Image { .. } => panic!("expected MdLine::Text, got {l:?}"),
        }
    }

    #[test]
    fn lists_and_tables_keep_one_item_per_line() {
        let lines: Vec<String> = super::markdown_lines(
            "Columns:\n- **Rank**: position\n- Trend: change\n\n| Column | Meaning |\n|---|:--:|\n| Rank | position |\n| Places | count |",
            900.0,
        )
        .iter()
        .map(|l| text_of(l).to_string())
        .collect();
        assert_eq!(
            lines,
            vec![
                "Columns:",
                "- Rank: position",
                "- Trend: change",
                "",
                "Column · Meaning",
                "Rank · position",
                "Places · count",
            ],
            "{lines:?}"
        );
        // a plain paragraph's lines still flow together
        let p: Vec<String> = super::markdown_lines("one\ntwo", 900.0)
            .iter()
            .map(|l| text_of(l).to_string())
            .collect();
        assert_eq!(p, vec!["one two"]);
    }

    #[test]
    fn markdown_is_plain_and_wrapped() {
        let l = super::markdown_lines(
            "## Hi\n\nOne **bold** and `code` with a [link](https://x.y) — and a longer tail.",
            200.0,
        );
        let t: Vec<&str> = l.iter().map(text_of).collect();
        assert_eq!(t[0], "Hi");
        assert_eq!(t[1], "");
        // #569: pixel-width wrap fits more per line than the old
        // chars-per-line guess did (it used to break after "with a").
        assert!(t[2].starts_with("One bold and code with a"), "{t:?}");
        assert!(
            t.iter()
                .all(|x| ggplot_rs::render::text::text_width(x, super::MD_SIZE)
                    <= (200.0 - 28.0) * 0.96),
            "{t:?}"
        );
        assert!(t.join(" ").contains("link —"), "{t:?}");
    }

    #[test]
    fn formulas_render_to_plain_text() {
        // #351: headless output has no KaTeX, so a formula used to show its
        // raw TeX source (`\hat{y}_t = \alpha y_t`) verbatim. It reads as
        // text: Greek letters, subscripts, and (#878) an accent as a
        // combining mark.
        let l = super::markdown_lines(
            "Smoothing $\\hat{y}_t = \\alpha y_t$ for $5 and $10:\n$$ \\sum_i x_i $$\nafter",
            400.0,
        );
        assert_eq!(l.len(), 3, "{l:?}");
        let t: Vec<&str> = l.iter().map(text_of).collect();
        assert!(t[0].contains("y\u{302}ₜ = α yₜ"), "{t:?}");
        assert!(t[0].contains("$5 and $10"), "{t:?}");
        assert!(t[1].contains("Σᵢ xᵢ"), "{t:?}");
        let svg = super::markdown_line_svg(t[0]);
        assert!(!svg.contains("<tspan") && !svg.contains("md-tex"), "{svg}");
        assert!(svg.contains("Smoothing y\u{302}ₜ = α yₜ for"), "{svg}");
    }

    // ---- #524: block/inline markdown images in static output ----
    // #601 review S1: markdown_lines itself never resolves a block image
    // any more (Data:/Relative: become an unresolved `MdLine::Image{src,
    // alt}`) — resolution is asserted separately, via md_image/
    // md_image_aspect, as a caller would call them lazily.

    #[test]
    fn a_block_data_uri_image_is_unresolved_in_markdown_lines_but_embeds_via_md_image() {
        let src = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI0MCIgaGVpZ2h0PSI0MCI+PHJlY3Qgd2lkdGg9IjQwIiBoZWlnaHQ9IjQwIiBmaWxsPSIjMmE3OGQ2Ii8+PC9zdmc+";
        let l = super::markdown_lines(&format!("![data drift]({src})"), 200.0);
        assert_eq!(
            l,
            vec![MdLine::Image {
                src: src.to_string(),
                alt: "data drift".to_string(),
            }],
            "{l:?}"
        );
        let mut budget = super::MD_IMAGE_BUDGET_BYTES;
        let (href, aspect) = super::md_image(src, None, &mut budget).expect("should embed");
        assert_eq!(href, src);
        assert_eq!(aspect, (40.0, 40.0), "the decoded SVG's own intrinsic size");
        assert!(budget < super::MD_IMAGE_BUDGET_BYTES, "budget was spent");
    }

    #[test]
    fn a_block_relative_image_under_assets_resolves_via_md_image() {
        // A real assets/ folder this time (#524's `asset_root` threaded
        // through to [`crate::image::resolve_relative`], exactly as the
        // standalone `::IMAGE` panel's own `image_href` already does).
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "anofox-md-image-test-{}-{nanos}",
            std::process::id()
        ));
        let assets = dir.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(
            assets.join("concept.svg"),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="20"/>"#,
        )
        .unwrap();
        let root = assets.canonicalize().unwrap();
        let l = super::markdown_lines("![concept](assets/concept.svg)", 200.0);
        assert_eq!(
            l,
            vec![MdLine::Image {
                src: "assets/concept.svg".to_string(),
                alt: "concept".to_string(),
            }],
            "{l:?} — markdown_lines itself never touches the filesystem (#601 S1)"
        );
        let mut budget = super::MD_IMAGE_BUDGET_BYTES;
        let (href, aspect) =
            super::md_image("assets/concept.svg", Some(&root), &mut budget).expect("should embed");
        assert!(href.starts_with("data:image/svg+xml"), "{href}");
        assert_eq!(aspect, (80.0, 20.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_block_relative_image_outside_assets_falls_back_to_alt_via_md_image() {
        // markdown_lines still classifies it as an (unresolved) Image —
        // the fallback to [alt] is now the CALLER's decision, made only
        // once resolution is actually attempted (#601 S1).
        let l = super::markdown_lines("![concept](assets/concept.svg)", 200.0);
        assert_eq!(
            l,
            vec![MdLine::Image {
                src: "assets/concept.svg".to_string(),
                alt: "concept".to_string(),
            }]
        );
        // No asset_root at all: a relative path can never resolve (#524,
        // reusing #514/#554's own rule — a locked/static render with no
        // folder to read from draws the alt placeholder, same as ::IMAGE).
        let mut budget = super::MD_IMAGE_BUDGET_BYTES;
        assert_eq!(
            super::md_image("assets/concept.svg", None, &mut budget),
            None
        );
    }

    #[test]
    fn a_block_https_image_keeps_the_raw_markdown_syntax() {
        // #524: never fetched into a static export — kept as plain text so
        // the reader still sees the alt AND the url, unlike `[alt]`. Still
        // decided eagerly, inside markdown_lines (src_ok is cheap, no I/O).
        let l = super::markdown_lines("![chart](https://example.com/a.png)", 200.0);
        assert_eq!(
            l,
            vec![MdLine::Text(
                "![chart](https://example.com/a.png)".to_string()
            )],
            "{l:?}"
        );
    }

    #[test]
    fn a_rejected_block_source_falls_back_to_alt() {
        let l = super::markdown_lines("![x](../outside/escape.svg)", 200.0);
        assert_eq!(l, vec![MdLine::Text("[x]".to_string())], "{l:?}");
    }

    #[test]
    fn an_inline_https_image_keeps_the_raw_syntax_mid_text() {
        // Mixed with other text in the same paragraph: can't be drawn as a
        // real image here (no inline image layout), but an https source
        // still keeps its full markdown syntax, not just `[alt]`.
        let l = super::markdown_lines("See ![chart](https://example.com/a.png) above.", 400.0);
        let t: Vec<&str> = l.iter().map(text_of).collect();
        assert!(
            t.join(" ").contains("![chart](https://example.com/a.png)"),
            "{t:?}"
        );
    }

    #[test]
    fn an_inline_data_image_still_falls_back_to_alt() {
        // Mixed with text: even a normally-embeddable data: source can't be
        // drawn inline here, so it's still `[x]`, unchanged from before
        // #524 (only a WHOLE-paragraph image embeds).
        let l = super::markdown_lines("See ![x](data:image/png;base64,iVBORw0KGgo=) here.", 400.0);
        let t: Vec<&str> = l.iter().map(text_of).collect();
        assert!(t.join(" ").contains("See [x] here."), "{t:?}");
        assert!(!t.join(" ").contains("data:image"), "{t:?}");
    }

    // ---- #601 review S1: the per-panel byte budget ----

    #[test]
    fn md_image_stops_resolving_once_the_budget_runs_out() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "anofox-md-budget-test-{}-{nanos}",
            std::process::id()
        ));
        let assets = dir.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        std::fs::write(assets.join("a.svg"), svg).unwrap();
        let root = assets.canonicalize().unwrap();
        // Just enough budget for ONE read of this exact file.
        let mut budget = svg.len() as i64;
        let first = super::md_image("assets/a.svg", Some(&root), &mut budget);
        assert!(first.is_some(), "the first image, within budget, resolves");
        assert!(budget <= 0, "the budget is now spent: {budget}");
        // A second image would need to read the SAME (or another) file —
        // the exhausted budget refuses it WITHOUT even trying (checked by
        // pointing at a asset_root that would error loudly if read were
        // attempted — a nonexistent one still just resolves to None either
        // way, so the real assertion is the budget check alone, above, has
        // already made any further read moot).
        let second = super::md_image("assets/a.svg", Some(&root), &mut budget);
        assert_eq!(second, None, "no budget left for a second image");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn md_image_aspect_shares_the_same_budget_semantics_as_md_image() {
        let src = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI0MCIgaGVpZ2h0PSI0MCI+PHJlY3Qgd2lkdGg9IjQwIiBoZWlnaHQ9IjQwIiBmaWxsPSIjMmE3OGQ2Ii8+PC9zdmc+";
        let mut budget = 0i64; // already exhausted
        assert_eq!(super::md_image_aspect(src, None, &mut budget), None);
        let mut budget = super::MD_IMAGE_BUDGET_BYTES;
        assert_eq!(
            super::md_image_aspect(src, None, &mut budget),
            Some((40.0, 40.0))
        );
    }

    // ---- #601 review S2: the height estimate must see the FILLED text ----

    #[test]
    fn a_value_in_an_image_source_is_dropped() {
        // #1426: a `{{name}}` value is text, never Markdown — one in an
        // image or link URL is dropped, as the HTML path does, so a value
        // can't make the static render embed a file from the asset root.
        let rows = vec![(
            "md:src".to_string(),
            vec![Value::Str("assets/wide.svg".into())],
        )];
        let l = crate::format::Locale::EN_US;
        let filled = super::markdown_fill("![filled]({{src}})", &rows, &l);
        assert!(
            !super::markdown_lines(&filled, 400.0)
                .iter()
                .any(|m| matches!(m, MdLine::Image { src, .. } if !src.is_empty())),
            "no image from a value"
        );
        let rows = vec![(
            "md:v".to_string(),
            vec![Value::Str("![a](assets/wide.svg)".into())],
        )];
        let filled = super::markdown_fill("{{v}}", &rows, &l);
        match &super::markdown_lines(&filled, 400.0)[..] {
            [MdLine::Text(t)] => assert_eq!(t, "![a](assets/wide.svg)"),
            other => panic!("expected the value as text, got {other:?}"),
        }
    }

    #[test]
    fn values_are_not_markdown_in_the_static_render() {
        let rows = vec![(
            "md:product".to_string(),
            vec![Value::Str("A_B **Promo** [draft](x) 2*3*4 $x$".into())],
        )];
        let l = crate::format::Locale::EN_US;
        let filled = super::markdown_fill("Top **product**: {{product}}", &rows, &l);
        let lines: Vec<String> = super::markdown_lines(&filled, 900.0)
            .iter()
            .map(|l| text_of(l).to_string())
            .collect();
        assert_eq!(lines, ["Top product: A_B **Promo** [draft](x) 2*3*4 $x$"]);
    }

    // ---- #601 review N1: an image inside a fenced/indented code block ----

    #[test]
    fn a_fenced_block_image_is_shown_as_inert_text_not_embedded() {
        let l = super::markdown_lines("```\n\n![fenced](assets/ok.svg)\n\n```", 200.0);
        assert!(
            l.iter().all(|x| !matches!(x, MdLine::Image { .. })),
            "no MdLine::Image anywhere: {l:?}"
        );
    }

    #[test]
    fn a_single_paragraph_fence_around_an_image_is_also_left_as_text() {
        let l = super::markdown_lines("```\n![fenced](assets/ok.svg)\n```", 200.0);
        assert!(
            l.iter().all(|x| !matches!(x, MdLine::Image { .. })),
            "{l:?}"
        );
    }

    #[test]
    fn an_indented_block_image_is_shown_as_inert_text_not_embedded() {
        let l = super::markdown_lines("    ![indented](assets/ok.svg)", 200.0);
        assert!(
            l.iter().all(|x| !matches!(x, MdLine::Image { .. })),
            "{l:?}"
        );
    }

    #[test]
    fn a_block_image_after_a_closed_fence_still_embeds_normally() {
        // The fence state must not leak past its own close.
        let l = super::markdown_lines("```\ncode\n```\n\n![after](assets/ok.svg)", 200.0);
        assert!(
            matches!(l.last(), Some(MdLine::Image { src, .. }) if src == "assets/ok.svg"),
            "{l:?}"
        );
    }

    // ---- #601 review N2: an optional CommonMark image title ----

    #[test]
    fn whole_paragraph_image_strips_a_double_quoted_title() {
        assert_eq!(
            super::whole_paragraph_image(r#"![t](assets/ok.svg "a title")"#),
            Some(("t".to_string(), "assets/ok.svg".to_string()))
        );
    }

    #[test]
    fn whole_paragraph_image_strips_a_single_quoted_title() {
        assert_eq!(
            super::whole_paragraph_image("![t](assets/ok.svg 'a title')"),
            Some(("t".to_string(), "assets/ok.svg".to_string()))
        );
    }

    #[test]
    fn whole_paragraph_image_without_a_title_is_unaffected() {
        assert_eq!(
            super::whole_paragraph_image("![t](assets/ok.svg)"),
            Some(("t".to_string(), "assets/ok.svg".to_string()))
        );
    }

    // ---- #601 review N3: a long Keep/Alt line wraps like any other text ----

    #[test]
    fn a_long_https_block_image_wraps_across_multiple_lines() {
        let url =
            "https://example.com/a/very/long/path/that/does/not/fit/on/one/line/at/all/chart.png";
        let l = super::markdown_lines(&format!("![a long chart title]({url})"), 200.0);
        assert!(l.len() > 1, "expected more than one wrapped line: {l:?}");
        assert!(
            l.iter().all(|x| !matches!(x, MdLine::Image { .. })),
            "{l:?}"
        );
        let t: Vec<&str> = l.iter().map(text_of).collect();
        assert!(t.join(" ").contains(url), "{t:?}");
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn value_is_the_rows_first_non_title_column() {
        let rows = vec![
            ("Supplier".to_string(), vec![Value::Str("Castings".into())]),
            (
                "Highlight".to_string(),
                vec![Value::Str("?v.supplier={value}".into())],
            ),
        ];
        let filled = fill_link_row("?v.supplier={value}", &rows, 0, Some(0));
        assert_eq!(filled, "?v.supplier=Castings");
    }

    #[test]
    fn named_column_placeholders_are_looked_up_by_exact_name() {
        let rows = vec![
            ("sku".to_string(), vec![Value::Str("SKU-1".into())]),
            ("city".to_string(), vec![Value::Str("Berlin, DE".into())]),
        ];
        // {value} still reads the first column; {city} the named one — and a
        // non-ASCII / reserved value gets URL-encoded, as the browser's
        // `fillLink` does.
        let filled = fill_link_row("#Detail?v.sku={value}&v.city={city}", &rows, 0, Some(0));
        assert_eq!(filled, "#Detail?v.sku=SKU-1&v.city=Berlin%2C%20DE");
    }

    #[test]
    fn an_unknown_placeholder_fills_empty_like_the_browser() {
        let rows = vec![("sku".to_string(), vec![Value::Str("SKU-1".into())])];
        assert_eq!(fill_link_row("?v.x={nope}", &rows, 0, Some(0)), "?v.x=");
    }

    #[test]
    fn headless_href_drops_a_tab_fragment_the_flattened_page_has_no_use_for() {
        // Every ::TAB is flattened onto one page headless (see `execute`) —
        // only the query string is a same-page reload that means anything.
        assert_eq!(
            headless_link_href("#Stock & pipeline?v.sku=SKU-1"),
            Some("?v.sku=SKU-1".to_string())
        );
        // A bare tab jump with nothing to set links nowhere useful headless.
        assert_eq!(headless_link_href("#Stock & pipeline"), None);
        assert_eq!(
            headless_link_href("?v.supplier=Castings"),
            Some("?v.supplier=Castings".to_string())
        );
        assert_eq!(
            headless_link_href("/d/other?v.x=1"),
            Some("/d/other?v.x=1".to_string())
        );
        assert_eq!(
            headless_link_href("https://en.wikipedia.org/wiki/Castings"),
            Some("https://en.wikipedia.org/wiki/Castings".to_string())
        );
        assert_eq!(headless_link_href("javascript:alert(1)"), None);
        assert_eq!(headless_link_href("//evil.example"), None);
        // A backslash lets a browser read `/\evil.example` as the
        // protocol-relative (off-site) `//evil.example` — refuse it even
        // though it starts with a single `/`.
        assert_eq!(headless_link_href("/\\evil.example"), None);
        assert_eq!(headless_link_href("?v.x=1\\2"), None);
        // Control characters and non-space whitespace are refused.
        assert_eq!(headless_link_href("?v.x=1\u{0}2"), None);
        assert_eq!(headless_link_href("?v.x=1\n2"), None);
        // A literal space in an author's template isn't a bypass (a URL
        // parser percent-encodes it in place, it never gets stripped or
        // reinterpreted the way backslash/tab/LF/CR can), so it's encoded
        // rather than refusing the whole link (#340 C) — the browser app
        // would still have followed it.
        assert_eq!(
            headless_link_href("?v.x=1 2"),
            Some("?v.x=1%202".to_string())
        );
        assert_eq!(
            headless_link_href("/d/other name?v.x=1"),
            Some("/d/other%20name?v.x=1".to_string())
        );
        assert_eq!(
            headless_link_href("#Stock & pipeline?v.sku=SKU 1"),
            Some("?v.sku=SKU%201".to_string())
        );
    }

    #[test]
    fn label_matches_the_browsers_linkcell_convention() {
        assert_eq!(link_label("?v.supplier=Castings"), "Open \u{2192}");
        assert_eq!(
            link_label("#Stock & pipeline?v.sku=1"),
            "Stock & pipeline \u{2192}"
        );
        assert_eq!(
            link_label("https://en.wikipedia.org/wiki/Castings"),
            "Open \u{2197}"
        );
    }

    #[test]
    fn markdown_fill_substitutes_known_columns_and_leaves_unknown_ones_as_written() {
        let rows = vec![
            ("c0".to_string(), vec![Value::Str("x".into())]),
            ("md:z".to_string(), vec![Value::Float(1.64)]),
            ("md:lvl".to_string(), vec![Value::Str("95 %".into())]),
        ];
        let l = crate::format::Locale::EN_US;
        let out = markdown_fill("z = {{z}} at {{lvl}}; {{nope}} stays", &rows, &l);
        assert_eq!(plain_values(&out), "z = 1.64 at 95 %; {{nope}} stays");
    }

    #[test]
    fn markdown_fill_honours_a_format_spec() {
        let rows = vec![("md:extra".to_string(), vec![Value::Float(18.2)])];
        let l = crate::format::Locale::EN_US;
        assert_eq!(
            plain_values(&markdown_fill("{{extra:eur}}", &rows, &l)),
            crate::format::format_number_l(18.2, crate::MetricFmt::Money, &l)
        );
    }
}

#[cfg(test)]
mod doc_table_tests {
    use super::*;

    // #427: the plain static-HTML CLI (`dashboard file.sql out.html`) built
    // a `::TABLE`/`::PAGED` panel's columns the same way a chart/KPI's does
    // (role-filtered, looked up by `cN`) — but that statement's rewrite
    // keeps every column's own name instead of aliasing it to `cN`
    // (`sql::rewrite_list`'s `keep_intact`), so the lookup found nothing and
    // the whole table (not just a `::SPARKLINE` cell) rendered blank.
    // `render_panel_doc_svg` takes the same raw, name-keyed rows `--svg` and
    // `serve` already use.
    #[test]
    fn a_table_with_no_role_cast_columns_still_renders() {
        let rows = vec![
            ("feature".to_string(), vec![Value::Str("a".into())]),
            ("mx".to_string(), vec![Value::Float(4.0)]),
        ];
        let roles = vec![(0usize, Role::Table)];
        let ropts = RenderOptions::default();
        let svg = render_panel_doc_svg(
            &rows,
            &roles,
            &[],
            460.0,
            300.0,
            &ropts,
            false,
            &[],
            TableDirectives::default(),
            false,
        );
        assert!(
            svg.contains(">Feature<") && svg.contains(">Mx<") && svg.contains(">4<"),
            "every column must render, not just the ::TABLE's own: {svg}"
        );
    }

    #[test]
    fn narrow_columns_keep_their_width_when_the_table_overflows() {
        // #1011: room to spare → proportional; overflow → only the widest
        // columns give way, to one cap, and the total fits.
        assert_eq!(
            column_widths(&[50.0, 50.0], 200.0, 100.0),
            vec![100.0, 100.0]
        );
        let w = column_widths(&[40.0, 60.0, 300.0, 300.0], 400.0, 700.0);
        assert_eq!(&w[..2], &[40.0, 60.0]);
        assert!(
            (w[2] - 150.0).abs() < 1e-9 && (w[3] - 150.0).abs() < 1e-9,
            "{w:?}"
        );
    }

    #[test]
    fn long_cells_end_in_an_ellipsis_instead_of_running_into_the_next() {
        // #1011: a narrow card, a long text column next to a short id column.
        let long = "a long reason that cannot fit in its column at all";
        let rows = vec![
            ("item".to_string(), vec![Value::Str("SKU-040".into())]),
            ("why".to_string(), vec![Value::Str(long.into())]),
            ("more".to_string(), vec![Value::Str(long.into())]),
            ("n".to_string(), vec![Value::Float(4.0)]),
        ];
        let roles = vec![(0usize, Role::Table)];
        let svg = render_panel_doc_svg(
            &rows,
            &roles,
            &[],
            360.0,
            200.0,
            &RenderOptions::default(),
            false,
            &[],
            TableDirectives::default(),
            false,
        );
        assert!(svg.contains(">SKU-040<"), "the short id stays whole: {svg}");
        assert!(
            svg.contains("\u{2026}<title>a long reason"),
            "shortened, full text on hover: {svg}"
        );
        // every drawn cell fits its column: x positions of the row's texts
        // are at least their measured widths apart
        let row: Vec<(f64, String)> = svg
            .split("<text ")
            .filter_map(|t| {
                let x: f64 = t.split("x=\"").nth(1)?.split('"').next()?.parse().ok()?;
                let body = t.split('>').nth(1)?.split('<').next()?.to_string();
                (t.contains("fill=") && !t.contains("font-size")).then_some((x, body))
            })
            .collect();
        for w in row.windows(2) {
            let (x0, t0) = (&w[0].0, &w[0].1);
            if w[1].0 > *x0 {
                let tw = ggplot_rs::render::text::text_width(t0, 12.6);
                assert!(
                    x0 + tw <= w[1].0 + 1.0,
                    "{t0:?} at {x0} runs into {:?} at {}",
                    w[1].1,
                    w[1].0
                );
            }
        }
    }

    #[test]
    fn a_table_sparkline_cell_renders_in_the_static_html_doc_path() {
        let rows = vec![
            ("feature".to_string(), vec![Value::Str("a".into())]),
            ("trend".to_string(), vec![Value::Str("[1,2,3]".into())]),
        ];
        let roles = vec![
            (0usize, Role::Table),
            (1usize, Role::Value(Kind::Sparkline)),
        ];
        let ropts = RenderOptions::default();
        let svg = render_panel_doc_svg(
            &rows,
            &roles,
            &[],
            460.0,
            300.0,
            &ropts,
            false,
            &[],
            TableDirectives::default(),
            false,
        );
        assert!(
            !svg.contains("[1,2,3]"),
            "a cell's raw JSON list must never print literally: {svg}"
        );
        assert!(
            svg.contains("data-geom=\"line\""),
            "the sparkline cell must draw through ggplot-rs, like --svg/serve: {svg}"
        );
    }

    // #457: a table's ::SPARKLINE cell goes through `render_sparkline` the
    // same way a KPI tile's does (see `kpi::tests::
    // kpi_sparkline_minima_stay_inside_the_strip`) — a zigzag with real
    // dips must stay fully inside its own cell's viewBox, not clipped at
    // the bottom by a request shorter than ggplot-rs's `SPARKLINE_MIN_H`
    // layout floor.
    #[test]
    fn a_table_sparkline_cells_minima_stay_inside_the_cell_box() {
        let rows = vec![
            ("feature".to_string(), vec![Value::Str("a".into())]),
            (
                "trend".to_string(),
                vec![Value::Str("[1005,1010,1000,1012,1001,1013,1000]".into())],
            ),
        ];
        let roles = vec![
            (0usize, Role::Table),
            (1usize, Role::Value(Kind::Sparkline)),
        ];
        let ropts = RenderOptions::default();
        let svg = render_panel_doc_svg(
            &rows,
            &roles,
            &[],
            460.0,
            300.0,
            &ropts,
            false,
            &[],
            TableDirectives::default(),
            false,
        );
        let line_at = svg
            .find("data-geom=\"line\"")
            .expect("a drawn sparkline line");
        let svg_open = svg[..line_at].rfind("<svg ").expect("its own nested <svg>");
        let svg_close =
            line_at + svg[line_at..].find("</svg>").expect("a closing </svg>") + "</svg>".len();
        let frag = &svg[svg_open..svg_close];
        let viewbox = frag
            .split("viewBox=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .expect("a viewBox");
        let h: f64 = viewbox
            .split_whitespace()
            .nth(3)
            .and_then(|n| n.parse().ok())
            .expect("a viewBox height");
        let mut ys: Vec<f64> = Vec::new();
        for pts in frag.split("points=\"").skip(1) {
            let pts = pts.split('"').next().unwrap_or("");
            ys.extend(
                pts.split(' ')
                    .filter_map(|p| p.split(',').nth(1))
                    .filter_map(|y| y.parse::<f64>().ok()),
            );
        }
        assert!(!ys.is_empty(), "expected drawn points: {frag}");
        let (mn, mx) = ys
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| {
                (a.min(v), b.max(v))
            });
        assert!(
            mn > -0.5 && mx < h + 0.5,
            "sparkline cell content (y {mn}..{mx}) must stay inside its own \
             {h}px-tall viewBox, not clipped: {frag}"
        );
    }

    // #425/#457: a table's ::SPARKBAR cell goes through `render_sparkbar`
    // the same way a ::SPARKLINE cell goes through `render_sparkline` — it
    // must clamp to ggplot-rs's own 50px panel floor too, or a bar's own
    // baseline (sized against that floor) falls outside a shorter requested
    // viewBox and every bar's bottom gets clipped off instead of sitting on
    // the baseline.
    #[test]
    fn a_table_sparkbar_cells_stay_inside_the_cell_box() {
        let rows = vec![
            ("feature".to_string(), vec![Value::Str("a".into())]),
            ("dist".to_string(), vec![Value::Str("[1,9,2,8,3,7]".into())]),
        ];
        let roles = vec![(0usize, Role::Table), (1usize, Role::Value(Kind::Sparkbar))];
        let ropts = RenderOptions::default();
        let svg = render_panel_doc_svg(
            &rows,
            &roles,
            &[],
            460.0,
            300.0,
            &ropts,
            false,
            &[],
            TableDirectives::default(),
            false,
        );
        let geom_at = svg.find("data-geom=\"col\"").expect("a drawn sparkbar bar");
        let svg_open = svg[..geom_at].rfind("<svg ").expect("its own nested <svg>");
        let svg_close =
            geom_at + svg[geom_at..].find("</svg>").expect("a closing </svg>") + "</svg>".len();
        let frag = &svg[svg_open..svg_close];
        let viewbox = frag
            .split("viewBox=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .expect("a viewBox");
        let h: f64 = viewbox
            .split_whitespace()
            .nth(3)
            .and_then(|n| n.parse().ok())
            .expect("a viewBox height");
        let get_attr = |attrs: &str, name: &str| -> Option<f64> {
            attrs
                .split(&format!("{name}=\""))
                .nth(1)?
                .split('"')
                .next()?
                .parse()
                .ok()
        };
        let mut bars: Vec<(f64, f64)> = Vec::new();
        for rect in frag.split("<rect ").skip(1) {
            let attrs = rect.split('>').next().unwrap_or("");
            if let (Some(y), Some(ht)) = (get_attr(attrs, "y"), get_attr(attrs, "height")) {
                bars.push((y, y + ht));
            }
        }
        assert!(!bars.is_empty(), "expected drawn bars: {frag}");
        for (y, bottom) in &bars {
            assert!(
                *y > -0.5 && *bottom < h + 0.5,
                "sparkbar cell content (bar y {y}..{bottom}) must stay inside \
                 its own {h}px-tall viewBox, not clipped: {frag}"
            );
        }
    }
}

#[cfg(test)]
mod filter_line_tests {
    use super::*;

    // #1063: the "Filtered:" line reads each input default's SET VARIABLE
    #[test]
    fn filter_of_reads_name_and_value() {
        assert_eq!(
            filter_of("SET VARIABLE \"region\" = 'APAC'"),
            Some(("region".into(), "APAC".into()))
        );
        assert_eq!(
            filter_of("SET VARIABLE \"who\" = 'O''Brien'"),
            Some(("who".into(), "O'Brien".into()))
        );
        assert_eq!(
            filter_of("SET VARIABLE \"n\" = 5"),
            Some(("n".into(), "5".into()))
        );
        assert_eq!(
            filter_of("SET VARIABLE \"r\" = ''"),
            Some(("r".into(), "(all)".into()))
        );
        assert_eq!(filter_of("CREATE TABLE t AS SELECT 1"), None);
    }
}
