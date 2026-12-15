//! Regression tests for the statistical-graphics roles (intervals, facets,
//! scales, reference lines, top-k labels, smoothing methods) and for the
//! rendering bugs fixed alongside them.

mod common;
use anofox_visualization::theme::DEFAULT_PALETTE;
use anofox_visualization::{render, Column, Kind, Role};
use common::tick_labels::x_tick_labels;
use ggplot_rs::prelude::Value;

fn strs(v: &[&str]) -> Vec<Value> {
    v.iter().map(|s| Value::Str(s.to_string())).collect()
}
fn nums(v: &[f64]) -> Vec<Value> {
    v.iter().map(|&f| Value::Float(f)).collect()
}
/// Default palette slot `i` as it appears in an SVG (`#rrggbb`, upper case).
fn slot(i: usize) -> String {
    let (r, g, b) = DEFAULT_PALETTE[i];
    format!("#{r:02X}{g:02X}{b:02X}")
}
fn svg(cols: Vec<Column>) -> String {
    render(&cols, 480, 320).expect("renders")
}
/// `(x, width)` of every `<rect>` carrying `data-series="s"`.
fn bars(svg: &str, s: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<rect ") {
        let tag = &rest[i..i + rest[i..].find('>').unwrap()];
        if tag.contains(&format!("data-series=\"{s}\"")) {
            let attr = |a: &str| -> f64 {
                let k = tag.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap()
            };
            out.push((attr("x"), attr("width")));
        }
        rest = &rest[i + 5..];
    }
    out
}
/// `(x, text)` of every `::DATALABELS` text mark (`data-geom="text"`).
fn data_label_centers(svg: &str) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<text ") {
        let end = i + rest[i..].find('>').unwrap();
        let tag = &rest[i..end];
        let body_end = rest[end..].find("</text>").unwrap() + end;
        if tag.contains("data-geom=\"text\"") {
            let k = tag.find(" x=\"").unwrap() + 4;
            let x: f64 = tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap();
            out.push((x, rest[end + 1..body_end].to_string()));
        }
        rest = &rest[body_end + "</text>".len()..];
    }
    out
}

/// Point lists of non-grid `<polyline>`s (the grid is drawn in the theme's
/// grid colour).
fn polylines(svg: &str) -> Vec<String> {
    let (r, g, b) = anofox_visualization::theme::default_light().chart_grid();
    let grid = format!("#{r:02X}{g:02X}{b:02X}");
    svg.split("<polyline ")
        .skip(1)
        .filter(|t| !t.contains(&grid))
        .map(|t| t[..t.find('>').unwrap()].to_string())
        .collect()
}
/// Every `<polygon>` mark (`::HEXBIN` cells on a planar scatter, #426).
fn polygons(svg: &str) -> Vec<String> {
    svg.split("<polygon ")
        .skip(1)
        .map(|t| t[..t.find('>').unwrap()].to_string())
        .collect()
}

// ── A1: grouped bars are dodged, not drawn on top of each other ──────────
#[test]
fn bar_with_category_is_dodged() {
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W1", "W2", "W2"])),
        Column::new("c", Role::Category, strs(&["app", "web", "app", "web"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[30.0, 22.0, 41.0, 28.0])),
    ]);
    let (app, web) = (bars(&s, "app"), bars(&s, "web"));
    assert_eq!((app.len(), web.len()), (2, 2), "{s}");
    for (a, w) in app.iter().zip(&web) {
        assert!(
            a.0 + a.1 <= w.0 + 0.01,
            "app bar left of web bar: {a:?} {w:?}"
        );
    }
    // A real discrete x (position_dodge): every bar names its x level.
    assert!(s.contains("data-x=\"W1\"") && !s.contains("data-xticks="));
    // ggplot-rs 0.22's GeomText/GeomLabel honour `position_dodge` on a
    // discrete x too (ggplot-rs#318 B3-4), so ::DATALABELS dodges the same
    // real discrete x the bars do — no more numeric-slot fallback, and so
    // no `data-xticks` root attribute mapping a slot back to its level.
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W1", "W2", "W2"])),
        Column::new("c", Role::Category, strs(&["app", "web", "app", "web"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[30.0, 22.0, 41.0, 28.0])),
        Column::new("l", Role::DataLabels, nums(&[11.0])),
    ]);
    let (app, web) = (bars(&s, "app"), bars(&s, "web"));
    assert!(app[0].0 + app[0].1 <= web[0].0 + 0.01, "{app:?} {web:?}");
    assert!(s.contains("data-x=\"W1\""), "a real discrete x level");
    assert!(!s.contains("data-xticks="), "no numeric-slot tick map");
    // Each label sits over its own bar's centre, not its group's (a sibling
    // layer needs its own position_dodge() — GeomText honouring dodge
    // doesn't mean it inherits the bars' own position() call).
    let labels = data_label_centers(&s);
    assert_eq!(labels.len(), 4, "{s}");
    let center = |b: (f64, f64)| b.0 + b.1 / 2.0;
    let bar_for = |t: &str| match t {
        "30" => app[0],
        "22" => web[0],
        "41" => app[1],
        "28" => web[1],
        other => panic!("unexpected label {other}"),
    };
    for (x, text) in &labels {
        let want = center(bar_for(text));
        assert!(
            (x - want).abs() < 0.5,
            "label {text} at x={x} not over its bar (centre {want}): {labels:?} {app:?} {web:?}"
        );
    }
    // No two labels share (nearly) the same x: that's the overlap bug this
    // guards against (both of a group's labels stacking at one x).
    for i in 0..labels.len() {
        for j in (i + 1)..labels.len() {
            assert!(
                (labels[i].0 - labels[j].0).abs() > 1.0,
                "{:?} and {:?} overlap",
                labels[i],
                labels[j]
            );
        }
    }
}

// Dodged groups follow the legend (sorted) order, whatever the row order, and
// the x levels keep their first-seen order.
#[test]
fn dodge_order_follows_legend() {
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W2", "W2", "W1", "W1"])),
        Column::new("c", Role::Category, strs(&["web", "app", "web", "app"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[30.0, 22.0, 41.0, 28.0])),
    ]);
    let (app, web) = (bars(&s, "app"), bars(&s, "web"));
    for (a, w) in app.iter().zip(&web) {
        assert!(a.0 + a.1 <= w.0 + 0.01, "{a:?} {w:?}");
    }
    let (w2, w1) = (s.find(">W2</text>").unwrap(), s.find(">W1</text>").unwrap());
    assert!(w2 < w1, "W2 is the first x level");
}

// ── A2: ::BARCHART_PERCENT shows shares, not count × 100 ──────────────────
#[test]
fn bar_percent_is_share_of_x_total() {
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W1"])),
        Column::new("c", Role::Category, strs(&["a", "b"])),
        Column::new("n", Role::Value(Kind::BarPercent), nums(&[30.0, 10.0])),
    ]);
    assert!(!s.contains("000%"), "no 3000% ticks");
    assert!(s.contains("data-value=\"0.75\""), "30 of 40 → 0.75");
    // Fractions are drawn as given.
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["a", "b"])),
        Column::new("n", Role::Value(Kind::BarPercent), nums(&[0.42, 0.3])),
    ]);
    assert!(s.contains("data-value=\"0.42\""));
    // A line in percent units (> 1) keeps its numbers: "40%", not "4000%".
    let s = svg(vec![
        Column::new("x", Role::X, nums(&[0.0, 1.0])),
        Column::new("n", Role::Value(Kind::LinePercent), nums(&[20.0, 40.0])),
    ]);
    assert!(!s.contains("000%") && s.contains("40%"), "{s}");
}

// ── A3: ::STEP draws one line per category ───────────────────────────────
#[test]
fn step_per_category() {
    let s = svg(vec![
        Column::new("x", Role::X, nums(&[0.0, 1.0, 2.0, 0.0, 1.0, 2.0])),
        Column::new("c", Role::Category, strs(&["a", "a", "a", "b", "b", "b"])),
        Column::new(
            "y",
            Role::Value(Kind::Step),
            nums(&[1.0, 2.0, 3.0, 5.0, 6.0, 7.0]),
        ),
    ]);
    // the plotted lines (ggplot-rs 0.40 also draws a line key per series in
    // the legend, without the mark class)
    let lines: Vec<String> = polylines(&s)
        .into_iter()
        .filter(|l| l.contains("gg-mark"))
        .collect();
    assert_eq!(lines.len(), 2, "two step lines: {lines:?}");
    let (l0, l1) = (lines[0].to_uppercase(), lines[1].to_uppercase());
    assert!(l0.contains(&slot(0)) && l1.contains(&slot(1)), "{lines:?}");
}

// ── A4: maps keep their fill (measure, numeric ::CHOROPLETH, category) ───
#[test]
fn map_fill_by_value_and_category() {
    let wkt = strs(&[
        "POLYGON((0 0,1 0,1 1,0 1,0 0))",
        "POLYGON((1 0,2 0,2 1,1 1,1 0))",
    ]);
    // the features: the map writer's `<path>`s that carry a data-row
    let fills = |s: &str| -> Vec<String> {
        s.split("<path ")
            .skip(1)
            .filter(|t| t[..t.find('>').unwrap()].contains("data-row="))
            .map(|t| t[t.find("fill=\"").unwrap() + 6..][..7].to_string())
            .collect()
    };
    // `v::CHOROPLETH` (an alias of ::MAP) holding numbers — as DuckDB writes
    // DECIMALs — is the measure.
    let s = svg(vec![
        Column::new("g", Role::Geometry, wkt.clone()),
        Column::new("v", Role::Geometry, strs(&["1.0", "9.0"])),
    ]);
    let f = fills(&s);
    assert_eq!(f.len(), 2);
    assert_ne!(f[0], f[1], "gradient fill by value: {f:?}");
    let s = svg(vec![
        Column::new("g", Role::Geometry, wkt.clone()),
        Column::new("c", Role::Category, strs(&["a", "b"])),
    ]);
    let f: Vec<String> = fills(&s).iter().map(|c| c.to_uppercase()).collect();
    assert_eq!(f, vec![slot(0), slot(1)]);
    // Unfilled: a brand tint, not ggplot's default blue.
    let s = svg(vec![Column::new("g", Role::Geometry, wkt)]);
    assert!(!s.contains("#619CFF"));
}

// ── A4b: map features carry their row, series, value and label ───────────
/// The opening tags of the drawn map features (`<path`, `<circle`) that
/// carry a `data-row`.
fn map_marks(svg: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find(" data-row=\"") {
        let start = rest[..i].rfind('<').unwrap();
        let end = i + rest[i..].find('>').unwrap();
        out.push(rest[start..=end].to_string());
        rest = &rest[end..];
    }
    out
}

#[test]
fn map_marks_carry_row_series_value_and_label() {
    let wkt = strs(&[
        "LINESTRING(0 0, 2 1, 3 3)",
        "POINT(2 1)",
        "POINT(3 3)",
        "POLYGON((0 0,1 0,1 1,0 1,0 0))",
    ]);
    // By ::CATEGORY, with a multi-line ::LABEL: the series is the category,
    // the label rides along (newlines as &#10;), the title is unchanged.
    let s = svg(vec![
        Column::new("g", Role::Geometry, wkt.clone()),
        Column::new(
            "c",
            Role::Category,
            strs(&["Van 1", "Van 1", "Van 2", "late \"stop\""]),
        ),
        Column::new(
            "l",
            Role::Label,
            vec![
                Value::Str("Van 1: 12 km".into()),
                Value::Str("Bakery & Co\nstop #1".into()),
                Value::Na,
                Value::Str("late".into()),
            ],
        ),
    ]);
    assert!(s.starts_with("<svg") && s[..s.find('>').unwrap()].contains(" data-map=\"\""));
    let m = map_marks(&s);
    assert_eq!(m.len(), 4, "{m:?}");
    assert!(
        // #420 slice 1: an eligible map now draws through ggplot-rs's own
        // geom_sf, which draws a LineString as a plain `<polyline>`, not a
        // `<path>` (the old writer's choice) — app.js's hoverability gate
        // already covers `<polyline>` explicitly, so this is an accepted
        // rendering delta, not a contract break (see the same note in
        // tests/maps.rs). Areas (the polygon below) still draw as `<path>`.
        (m[0].starts_with("<path ") || m[0].starts_with("<polyline "))
            && m[0].contains(" fill=\"none\"")
            && m[0].contains(" data-row=\"0\" data-series=\"Van 1\" data-label=\"Van 1: 12 km\"")
    );
    // Fixed by sipemu/ggplot-rs#234 (#226, ggplot-rs 0.30.1, flagged in
    // tests/maps.rs's own copy of this check): attribute values now
    // entity-escape `\t`/`\n`/`\r`, so the `data-label` attribute gets the
    // old writer's own `&#10;` instead of a literal newline.
    assert!(
        m[1].starts_with("<circle ")
            && m[1].contains(
                " data-row=\"1\" data-series=\"Van 1\" data-label=\"Bakery &amp; Co&#10;stop #1\""
            )
    );
    // no label text: the title is the plain series, as before
    assert!(
        m[2].contains(" data-row=\"2\" data-series=\"Van 2\""),
        "{}",
        m[2]
    );
    // ggplot-rs's own `class="gg-mark …" data-geom="sf"` land between our
    // last data-* attribute and the tag's `>` (every geom_sf mark gets
    // them) — check the title immediately follows the *tag*, not our last
    // attribute specifically (same approach as tests/maps.rs's own copy).
    let van2_tag_end = s.find("data-series=\"Van 2\"").unwrap()
        + s[s.find("data-series=\"Van 2\"").unwrap()..]
            .find('>')
            .unwrap();
    assert!(
        s[van2_tag_end..].starts_with("><title>Van 2</title>"),
        "{}",
        &s[van2_tag_end..van2_tag_end + 60]
    );
    assert!(m[3].starts_with("<path ") && m[3].contains(" data-series=\"late &quot;stop&quot;\""));
    assert!(s.contains("<title>Bakery &amp; Co\nstop #1: Van 1</title>"));
    assert!(
        !s.contains('\u{E000}') && !s.contains('\u{E001}'),
        "no marker left behind"
    );

    // By a measure with a ::LABEL (a choropleth): the label is the series,
    // the raw measure the value.
    let s = svg(vec![
        Column::new("g", Role::Geometry, wkt.clone()),
        Column::new("v", Role::Value(Kind::Bar), nums(&[1.0, 2.5, 3.0, 4.0])),
        Column::new("l", Role::Label, strs(&["A", "B", "C", "D"])),
    ]);
    let m = map_marks(&s);
    assert!(
        m[1].contains(" data-row=\"1\" data-series=\"B\" data-value=\"2.5\" data-label=\"B\""),
        "{}",
        m[1]
    );
    assert!(s.contains("<title>B: 2.5</title>"));

    // Unfilled and unlabelled: rows only, and no tooltip (as before).
    let s = svg(vec![Column::new("g", Role::Geometry, wkt)]);
    let m = map_marks(&s);
    assert_eq!(m.len(), 4);
    assert!(m.iter().all(|t| t.ends_with("\"/>")), "{m:?}");
    assert!(!s.contains("<title>"), "no empty tooltips");
}

// ── A5: violins and boxes have a brand-tinted body ───────────────────────
#[test]
fn violin_and_box_are_filled() {
    for kind in [Kind::Violin, Kind::Boxplot] {
        let x: Vec<&str> = (0..40)
            .map(|i| if i % 2 == 0 { "a" } else { "b" })
            .collect();
        let y: Vec<f64> = (0..40)
            .map(|i| (i as f64).sin() * 5.0 + (i % 7) as f64)
            .collect();
        let s = svg(vec![
            Column::new("x", Role::X, strs(&x)),
            Column::new("y", Role::Value(kind), nums(&y)),
        ]);
        assert!(
            !s.contains("fill=\"#FFFFFF\" fill-opacity=\"1.000\" stroke"),
            "{kind:?}"
        );
        assert!(
            s.contains("#C2D3F9"),
            "{kind:?} brand tint (slot 0, lightened)"
        );
    }
}

// ── A box plot from statistics (#157): one row per box looks like the
// raw-rows box plot, light and dark; its tooltip names every number ──────
/// The `fill` / `stroke` values of every `<rect>` and `<circle>` (the
/// boxes, outlier circles and mean dots; the grid is drawn as lines).
fn mark_colours(svg: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for tag in svg
        .split('<')
        .filter(|t| t.starts_with("rect ") || t.starts_with("circle "))
    {
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        if !tag.contains("<title>") && !tag.contains("data-") && tag.starts_with("rect ") {
            continue; // background / panel rects
        }
        for a in [" fill=\"", " stroke=\""] {
            if let Some(k) = tag.find(a) {
                let v = &tag[k + a.len()..];
                out.insert(v[..v.find('"').unwrap()].to_string());
            }
        }
    }
    out
}

// ggplot-rs 0.22's GeomBoxplot widens the y scale to the outlier extent
// itself (`setup_data`'s internal ymin_final/ymax_final), so the old
// `boxstats::extent_rows` geom_blank layer is gone; the mean dot's own y
// training was always just its ordinary GeomPoint layer, same as any other
// mapped y. Both a mean and an outlier far outside the whiskers must still
// widen the y axis (no silently clipped extent).
#[test]
fn box_from_statistics_y_scale_covers_a_far_mean_and_outlier() {
    let stats = vec![
        Column::new("x", Role::X, strs(&["a"])),
        Column::new("q1", Role::Q1, nums(&[2.0])),
        Column::new("m", Role::Median, nums(&[4.0])),
        Column::new("q3", Role::Q3, nums(&[6.0])),
        Column::new("lo", Role::WhiskerLow, nums(&[0.0])),
        Column::new("hi", Role::WhiskerHigh, nums(&[8.0])),
        Column::new("mean", Role::Mean, nums(&[55.0])),
        Column::new("out", Role::Outliers, strs(&["[-40]"])),
    ];
    let s = svg(stats);
    // The mean dot (y=55) and the outlier (y=-40) must both land strictly
    // inside the panel — proof the y domain widened to cover them, not
    // clipped at the whiskers [0, 8].
    let plot: Vec<f64> = {
        let k = s.find("data-plot=\"").unwrap() + 11;
        s[k..k + s[k..].find('"').unwrap()]
            .split(' ')
            .map(|v| v.parse().unwrap())
            .collect()
    };
    let mean_dot = s
        .split("<circle ")
        .skip(1)
        .find(|t| t.contains("r=\"3.48\""))
        .expect("the mean dot (r=3.48, ggplot2 size units)");
    let outlier = s
        .split("<circle ")
        .skip(1)
        .find(|t| t.contains("r=\"2.31\""))
        .expect("the outlier circle (r=2)");
    for c in [mean_dot, outlier] {
        let k = c.find("cy=\"").unwrap() + 4;
        let cy: f64 = c[k..k + c[k..].find('"').unwrap()].parse().unwrap();
        assert!(
            cy >= plot[1] - 0.5 && cy <= plot[1] + plot[3] + 0.5,
            "cy {cy} outside the panel {plot:?}: the y scale clipped it"
        );
    }
}

#[test]
fn box_from_statistics_looks_like_the_raw_box() {
    use anofox_visualization::{render_with, theme, RenderOptions};
    use std::sync::Arc;
    // Raw rows whose quartiles the engine computes …
    let x: Vec<&str> = (0..40)
        .map(|i| if i % 2 == 0 { "a" } else { "b" })
        .collect();
    let y: Vec<f64> = (0..40)
        .map(|i| (i % 9) as f64 + if i == 38 { 30.0 } else { 0.0 })
        .collect();
    let raw = vec![
        Column::new("x", Role::X, strs(&x)),
        Column::new("y", Role::Value(Kind::Boxplot), nums(&y)),
    ];
    // … and one row per box, computed elsewhere.
    let stats = vec![
        Column::new("x", Role::X, strs(&["a", "b"])),
        Column::new("q1", Role::Q1, nums(&[2.0, 3.0])),
        Column::new("m", Role::Median, nums(&[4.0, 5.0])),
        Column::new("q3", Role::Q3, nums(&[6.0, 7.0])),
        Column::new("lo", Role::WhiskerLow, nums(&[0.0, 1.0])),
        Column::new("hi", Role::WhiskerHigh, nums(&[8.0, 8.0])),
        Column::new("mean", Role::Mean, nums(&[4.4, 5.1])),
        Column::new("out", Role::Outliers, strs(&["[30, 31.5]", "[]"])),
    ];
    for dark in [false, true] {
        let set = theme::default_set();
        let o = RenderOptions {
            theme: Arc::new(if dark {
                set.dark.clone()
            } else {
                set.light.clone()
            }),
            ..RenderOptions::default()
        };
        let r = render_with(&raw, 480, 320, &o).expect("raw renders");
        let s = render_with(&stats, 480, 320, &o).expect("stats render");
        // The same body fill and outline as the raw box plot.
        let (rc, sc) = (mark_colours(&r), mark_colours(&s));
        assert!(rc.is_subset(&sc), "dark={dark}: raw {rc:?} vs stats {sc:?}");
        if !dark {
            assert!(s.contains("#C2D3F9"), "brand tint");
        }
        // Five numbers (and the mean, the outliers) in the box's tooltip.
        assert!(
            s.contains(
                "<title>a: median 4 · Q1 2 · Q3 6 · whiskers 0 – 8 · mean 4.4 · 2 outliers</title>"
            ),
            "{s}"
        );
        assert!(s.contains("<title>b: median 5 · Q1 3 · Q3 7 · whiskers 1 – 8 · mean 5.1</title>"));
        assert!(
            !s.contains("median 4 (2–6)"),
            "the engine's tooltip is replaced"
        );
        assert!(
            !s.contains("mean: "),
            "a mean dot has no tooltip of its own"
        );
        // Two outlier circles (the engine's, r = 2.31 in ggplot2 size units), inside the panel: the
        // y scale covers them.
        let open: Vec<&str> = s
            .split("<circle ")
            .skip(1)
            .filter(|t| t[..t.find('>').unwrap()].contains("r=\"2.31\""))
            .collect();
        assert_eq!(open.len(), 2, "{s}");
        let plot: Vec<f64> = {
            let k = s.find("data-plot=\"").unwrap() + 11;
            s[k..k + s[k..].find('"').unwrap()]
                .split(' ')
                .map(|v| v.parse().unwrap())
                .collect()
        };
        for c in &open {
            let k = c.find("cy=\"").unwrap() + 4;
            let cy: f64 = c[k..k + c[k..].find('"').unwrap()].parse().unwrap();
            assert!(
                cy >= plot[1] - 0.5 && cy <= plot[1] + plot[3] + 0.5,
                "outlier at {cy} outside {plot:?}"
            );
        }
    }
}

#[test]
fn box_from_statistics_needs_its_quartiles() {
    let base = || {
        vec![
            Column::new("x", Role::X, strs(&["a"])),
            Column::new("q1", Role::Q1, nums(&[2.0])),
            Column::new("m", Role::Median, nums(&[4.0])),
        ]
    };
    let e = render(&base(), 480, 320).unwrap_err();
    assert!(e.contains("::Q3"), "{e}");
    let mut with_raw = base();
    with_raw.push(Column::new("q3", Role::Q3, nums(&[6.0])));
    assert!(render(&with_raw, 480, 320).is_ok());
    with_raw.push(Column::new("y", Role::Value(Kind::Boxplot), nums(&[4.0])));
    assert!(render(&with_raw, 480, 320)
        .unwrap_err()
        .contains("no chart measure"));
}

fn coef(kind: Kind, extra: Vec<Column>) -> Vec<Column> {
    let mut v = vec![
        Column::new("term", Role::X, strs(&["a", "b", "a", "b"])),
        Column::new("m", Role::Category, strs(&["m1", "m1", "m2", "m2"])),
        Column::new("est", Role::Value(kind), nums(&[1.0, -0.5, 0.8, -0.2])),
        Column::new("lo", Role::YMin, nums(&[0.5, -1.0, 0.4, -0.6])),
        Column::new("hi", Role::YMax, nums(&[1.5, 0.0, 1.2, 0.2])),
    ];
    v.extend(extra);
    v
}

// ── B1: intervals ─────────────────────────────────────────────────────────
#[test]
fn ymin_ymax_pointrange_flipped_and_dodged() {
    let s = svg(coef(
        Kind::Point,
        vec![
            Column::new("f", Role::Flip, nums(&[1.0])),
            Column::new("z", Role::RefLine, nums(&[0.0])),
        ],
    ));
    assert!(s.contains("data-flip=\"true\""));
    // Horizontal interval segments (flip-safe), one per row and colour.
    let segs: Vec<String> = polylines(&s)
        .into_iter()
        .filter(|p| p.contains("stroke-width=\"1.40\""))
        .collect();
    assert_eq!(segs.len(), 4, "{segs:?}");
    for p in &segs {
        let pts = &p[p.find("points=\"").unwrap() + 8..];
        let ys: Vec<&str> = pts[..pts.find('"').unwrap()]
            .split(' ')
            .map(|xy| xy.split(',').nth(1).unwrap())
            .collect();
        assert_eq!(ys[0], ys[1], "horizontal: {p}");
    }
    // Dodged: the two models of one term are at different heights.
    let mut ys: Vec<&str> = segs
        .iter()
        .map(|p| p.split(',').nth(1).unwrap().split(' ').next().unwrap())
        .collect();
    ys.sort();
    ys.dedup();
    assert_eq!(ys.len(), 4, "every interval on its own row");
    // The zero reference line survives coord_flip: a vertical rule.
    let zero = polylines(&s)
        .into_iter()
        .find(|p| p.contains("data-value=\"0\""))
        .expect("zero line");
    let pts = &zero[zero.find("points=\"").unwrap() + 8..];
    let xs: Vec<&str> = pts[..pts.find('"').unwrap()]
        .split(' ')
        .map(|xy| xy.split(',').next().unwrap())
        .collect();
    assert!(xs.windows(2).all(|w| w[0] == w[1]), "vertical: {zero}");
}

#[test]
fn ymin_ymax_on_bars_are_error_bars() {
    let s = svg(coef(Kind::Bar, vec![]));
    // 4 bars from 0 (not from ymin) + 4 capped whiskers (cap–bar–cap), each
    // centred on its dodged bar.
    let grey: Vec<String> = polylines(&s)
        .into_iter()
        .filter(|p| p.contains("#3C3C3C"))
        .collect();
    assert_eq!(grey.len(), 4, "{s}");
    let mut centres: Vec<f64> = bars(&s, "m1")
        .into_iter()
        .chain(bars(&s, "m2"))
        .map(|(x, w)| x + w / 2.0)
        .collect();
    centres.sort_by(f64::total_cmp);
    let mut whiskers: Vec<f64> = grey
        .iter()
        .map(|p| {
            let pts = &p[p.find("points=\"").unwrap() + 8..];
            pts.split(' ')
                .nth(2)
                .unwrap()
                .split(',')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    whiskers.sort_by(f64::total_cmp);
    for (c, w) in centres.iter().zip(&whiskers) {
        assert!(
            (c - w).abs() < 0.5,
            "whisker on its bar: {centres:?} {whiskers:?}"
        );
    }
    assert_eq!(bars(&s, "m1").len() + bars(&s, "m2").len(), 4);
}

#[test]
fn lone_ymin_is_an_error() {
    let cols = vec![
        Column::new("x", Role::X, nums(&[1.0])),
        Column::new("y", Role::Value(Kind::Point), nums(&[1.0])),
        Column::new("lo", Role::YMin, nums(&[0.5])),
    ];
    let e = render(&cols, 300, 200).unwrap_err();
    assert!(e.contains("::YMIN needs a matching ::YMAX"), "{e}");
}

#[test]
fn xmin_xmax_segments() {
    let s = svg(vec![
        Column::new("x", Role::X, nums(&[1.0, 2.0])),
        Column::new("y", Role::Value(Kind::Point), nums(&[1.0, 2.0])),
        Column::new("a", Role::XMin, nums(&[0.5, 1.5])),
        Column::new("b", Role::XMax, nums(&[1.5, 2.5])),
    ]);
    assert_eq!(polylines(&s).len(), 2);
}

// ── B2: abline / identity ─────────────────────────────────────────────────
#[test]
fn abline_and_identity_in_data_units() {
    let xs: Vec<f64> = (0..10).map(|i| i as f64).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&xs)),
        Column::new("y", Role::Value(Kind::Point), nums(&xs)),
        Column::new("i", Role::Identity, nums(&[1.0])),
        Column::new("a", Role::AbLine, strs(&["0.5,1"])),
    ]);
    let lines = polylines(&s);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("stroke-dasharray")),
        "identity dashed"
    );
    let bad = render(
        &[
            Column::new("x", Role::X, nums(&xs)),
            Column::new("y", Role::Value(Kind::Point), nums(&xs)),
            Column::new("a", Role::AbLine, strs(&["steep"])),
        ],
        300,
        200,
    )
    .unwrap_err();
    assert!(bad.contains("slope,intercept"), "{bad}");
}

// ── B3: facets ────────────────────────────────────────────────────────────
#[test]
fn facet_wrap_and_free() {
    let n = 12;
    let x: Vec<f64> = (0..n).map(|i| (i % 4) as f64).collect();
    let g: Vec<&str> = (0..n).map(|i| ["a", "b", "c"][i / 4]).collect();
    let y: Vec<f64> = (0..n).map(|i| (i * i) as f64).collect();
    for role in [Role::Facet, Role::FacetFree] {
        let s = svg(vec![
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Line), nums(&y)),
            Column::new("g", role, strs(&g)),
            Column::new("n", Role::FacetCols, nums(&[3.0])),
        ]);
        for strip in ["a", "b", "c"] {
            assert!(
                s.contains(&format!(">{strip}</text>")),
                "{role:?} strip {strip}"
            );
        }
    }
    // A reference line is drawn in every panel.
    let s = svg(vec![
        Column::new("x", Role::X, nums(&x)),
        Column::new("y", Role::Value(Kind::Line), nums(&y)),
        Column::new("g", Role::Facet, strs(&g)),
        Column::new("r", Role::RefLine, nums(&[50.0])),
    ]);
    let rules = polylines(&s)
        .into_iter()
        .filter(|p| p.contains("data-value=\"50\""))
        .count();
    assert_eq!(rules, 3, "one per panel");
}

// #471: two ::REFLINE columns on one statement both draw — previously only
// the first was read (`find_role` stops at the first match), so an alert
// band's lower edge was silently dropped. A single ::REFLINE_LABEL column
// labels every ::REFLINE column.
#[test]
fn two_refline_columns_both_draw_with_a_shared_label() {
    let n = 10;
    let x: Vec<f64> = (0..n).map(|i| i as f64).collect();
    let y: Vec<f64> = (0..n).map(|i| 800.0 + 10.0 * i as f64).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&x)),
        Column::new("y", Role::Value(Kind::Line), nums(&y)),
        Column::new("r1", Role::RefLine, nums(&vec![930.0; n])),
        Column::new("r2", Role::RefLine, nums(&vec![760.0; n])),
        Column::new("l", Role::RefLineLabel, strs(&vec!["Alert band"; n])),
    ]);
    for v in ["930", "760"] {
        let rules = polylines(&s)
            .into_iter()
            .filter(|p| p.contains(&format!("data-value=\"{v}\"")))
            .count();
        assert_eq!(rules, 1, "::REFLINE {v} missing: {s}");
    }
    // The single ::REFLINE_LABEL column labels both lines, not just the
    // first.
    assert_eq!(
        s.matches("Alert band").count(),
        2,
        "both lines should get the shared label: {s}"
    );
}

// #471: with two ::REFLINE_LABEL columns, each pairs with its ::REFLINE
// column by position (same rule as ::BAND_LOWER/::BAND_UPPER).
#[test]
fn two_refline_columns_pair_with_two_labels_by_position() {
    let n = 10;
    let x: Vec<f64> = (0..n).map(|i| i as f64).collect();
    let y: Vec<f64> = (0..n).map(|i| 800.0 + 10.0 * i as f64).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&x)),
        Column::new("y", Role::Value(Kind::Line), nums(&y)),
        Column::new("r1", Role::RefLine, nums(&vec![930.0; n])),
        Column::new("r2", Role::RefLine, nums(&vec![760.0; n])),
        Column::new("l1", Role::RefLineLabel, strs(&vec!["Upper"; n])),
        Column::new("l2", Role::RefLineLabel, strs(&vec!["Lower"; n])),
    ]);
    assert!(s.contains("Upper"), "{s}");
    assert!(s.contains("Lower"), "{s}");
}

// ── B4: axis transforms ──────────────────────────────────────────────────
#[test]
fn axis_scales() {
    let x: Vec<f64> = (1..6).map(|i| 10f64.powi(i)).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&x)),
        Column::new("y", Role::Value(Kind::Line), nums(&x)),
        Column::new("xs", Role::XScale, strs(&["log10"])),
        Column::new("ys", Role::YScale, strs(&["log10"])),
    ]);
    // log10 ticks at powers of ten (ggplot2 labels them 1e+03, #1515).
    assert!(
        s.contains(">1000</text>") || s.contains(">1e+03</text>"),
        "{s}"
    );
    let e = render(
        &[
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Line), nums(&x)),
            Column::new("ys", Role::YScale, strs(&["cubic"])),
        ],
        300,
        200,
    )
    .unwrap_err();
    assert!(e.contains("'log10', 'sqrt', 'reverse'"), "{e}");
}

// ── B5: top-k labels ─────────────────────────────────────────────────────
#[test]
fn label_top_k() {
    let x: Vec<f64> = (0..10).map(|i| i as f64).collect();
    let y: Vec<f64> = (0..10)
        .map(|i| if i == 7 { 50.0 } else { i as f64 })
        .collect();
    let names: Vec<String> = (0..10).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let base = || {
        vec![
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Point), nums(&y)),
            Column::new("n", Role::Label, strs(&names)),
            Column::new("k", Role::LabelTop, nums(&[1.0])),
        ]
    };
    let s = svg(base());
    assert!(s.contains(">p7</text>"), "largest |y| labelled");
    assert!(!s.contains(">p3</text>"));
    assert!(!s.contains(">p0</text>"), "::LABEL is no title here");
    let mut by_rank = base();
    by_rank.push(Column::new(
        "r",
        Role::Rank,
        nums(&[0.0, 0.0, 0.0, 9.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ));
    let s = svg(by_rank);
    assert!(s.contains(">p3</text>") && !s.contains(">p7</text>"));
}

// Labels of nearby points are repelled apart rather than dropped.
#[test]
fn label_top_k_repels_close_labels() {
    let x: Vec<f64> = (0..10)
        .map(|i| {
            if i >= 8 {
                9.0 + 0.01 * i as f64
            } else {
                i as f64
            }
        })
        .collect();
    let y: Vec<f64> = (0..10)
        .map(|i| if i >= 8 { 50.0 } else { i as f64 })
        .collect();
    let names: Vec<String> = (0..10).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&x)),
        Column::new("y", Role::Value(Kind::Point), nums(&y)),
        Column::new("n", Role::Label, strs(&names)),
        Column::new("k", Role::LabelTop, nums(&[2.0])),
    ]);
    assert!(s.contains(">p8</text>") && s.contains(">p9</text>"), "{s}");
}

// ── B6: smoothing methods ────────────────────────────────────────────────
#[test]
fn smooth_methods() {
    let x: Vec<f64> = (0..40).map(|i| i as f64).collect();
    let y: Vec<f64> = x.iter().map(|v| (v / 5.0).sin() * 10.0).collect();
    let curve = |method: Option<&str>| -> String {
        let mut c = vec![
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Smooth), nums(&y)),
        ];
        if let Some(m) = method {
            c.push(Column::new("m", Role::SmoothMethod, strs(&[m])));
        }
        let s = svg(c);
        polylines(&s)
            .into_iter()
            .find(|p| p.contains("stroke-width=\"2.00\""))
            .unwrap_or_default()
    };
    let (loess, lm, gam) = (curve(None), curve(Some("lm")), curve(Some("gam")));
    assert!(!loess.is_empty() && !lm.is_empty() && !gam.is_empty());
    assert_ne!(loess, lm);
    assert_ne!(gam, lm);
    assert_eq!(curve(Some("glm")), lm, "glm = Gaussian lm");
    let e = render(
        &[
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Smooth), nums(&y)),
            Column::new("m", Role::SmoothMethod, strs(&["spline"])),
        ],
        300,
        200,
    )
    .unwrap_err();
    assert!(e.contains("::SMOOTH_METHOD 'spline'"), "{e}");
}

// #872: a smoother's points are its data — still inked on a dense series
// (900 rows, as plot.lm's residuals vs fitted), unless `::POINTS 'none'`.
#[test]
fn smooth_keeps_its_points_when_dense() {
    let x: Vec<f64> = (0..900).map(|i| i as f64).collect();
    let y: Vec<f64> = x.iter().map(|v| (v / 50.0).sin() * 10.0).collect();
    let inked = |points: Option<&str>| -> (usize, usize) {
        let mut c = vec![
            Column::new("x", Role::X, nums(&x)),
            Column::new("y", Role::Value(Kind::Smooth), nums(&y)),
        ];
        if let Some(p) = points {
            c.push(Column::new("p", Role::Points, strs(&[p])));
        }
        let s = svg(c);
        // The data points (the trend line's own hover targets are
        // `data-geom="smooth"`, uninked by design).
        let circles: Vec<&str> = s
            .split("<circle")
            .skip(1)
            .filter(|c| c.contains("data-geom=\"point\""))
            .collect();
        let hidden = circles
            .iter()
            .filter(|c| c.contains("fill-opacity=\"0.000\""))
            .count();
        (circles.len(), hidden)
    };
    let (n, hidden) = inked(None);
    assert!(n >= 900, "one circle per row, got {n}");
    assert_eq!(hidden, 0, "{hidden} of {n} points uninked");
    let (n, hidden) = inked(Some("none"));
    assert_eq!(hidden, n, "::POINTS 'none' still hides them");
}

// ── Residuals vs leverage: Cook's distance contours ─────────────────────
#[test]
fn cooks_contours_on_leverage() {
    let h: Vec<f64> = (1..30)
        .map(|i| 0.01 + 0.4 * (i as f64 / 30.0).powi(3))
        .collect();
    let r: Vec<f64> = (1..30).map(|i| ((i as f64) * 0.9).sin() * 2.0).collect();
    let s = svg(vec![
        Column::new("h", Role::X, nums(&h)),
        Column::new("r", Role::Value(Kind::Point), nums(&r)),
        Column::new("p", Role::CooksContour, nums(&[3.0])),
    ]);
    assert!(s.contains("0.5") && s.contains("stroke-dasharray"), "{s}");
    let dashed = polylines(&s)
        .into_iter()
        .filter(|p| p.contains("stroke-dasharray"))
        .count();
    assert!(dashed >= 2, "±contours: {dashed}");
}

// ── QQ: points on a pointwise envelope ───────────────────────────────────
#[test]
fn qq_has_a_band() {
    let y: Vec<f64> = (0..30).map(|i| ((i as f64) * 0.37).sin() * 2.0).collect();
    let s = svg(vec![Column::new("r", Role::Value(Kind::QQ), nums(&y))]);
    assert_eq!(s.matches("<polygon ").count(), 1, "one envelope: {s}");
    assert_eq!(s.matches("<circle ").count(), 30);
}

// ── Contract plots (`{"plot": …}` specs, what the anofox_plot_* macros send) ──
fn spec(plot: &str, rows: &str, options: &str) -> Result<String, String> {
    anofox_visualization::host::render_spec_checked(
        &format!(
            r#"{{"plot":"{plot}","rows":{rows},"options":{options},"width":640,"height":400}}"#
        ),
        &anofox_visualization::host::RenderLimits::default(),
    )
}

#[test]
fn contract_terms_forest_and_path() {
    let s = spec(
        "terms",
        r#"[{"model_id":"a","term":"x1","estimate":0.5,"conf_low":0.1,"conf_high":0.9},
            {"model_id":"b","term":"x1","estimate":"0.4","conf_low":0.2,"conf_high":0.6}]"#,
        "{}",
    )
    .unwrap();
    assert!(s.contains(">x1</text>") && s.contains(">a</text>") && s.contains(">b</text>"));
    assert!(s.contains("estimate (CI)"), "default x label");
    let s = spec(
        "terms",
        r#"[{"term":"x1","estimate":0.5,"index_name":"lambda","index_value":0.01},
            {"term":"x1","estimate":0.2,"index_name":"lambda","index_value":0.1},
            {"term":"x2","estimate":0.1,"index_name":"lambda","index_value":0.01},
            {"term":"x2","estimate":0.0,"index_name":"lambda","index_value":0.1}]"#,
        "{}",
    )
    .unwrap();
    // One panel, direct labels, a log-λ axis; no inner title.
    assert!(s.contains(">x2</text>") && s.contains("λ (log scale)"));
    assert!(!s.contains("estimate by"));
}

#[test]
fn contract_prediction_splits_and_options() {
    let rows = r#"[{"x1":1,"y":1.0,"yhat":1.1,"yhat_lower":0.5,"yhat_upper":1.5,"is_training":true},
                   {"x1":2,"y":2.0,"yhat":1.9,"yhat_lower":1.4,"yhat_upper":2.4,"is_training":false},
                   {"x1":3,"y":null,"yhat":3.0,"yhat_lower":2.4,"yhat_upper":3.6,"is_training":false}]"#;
    let s = spec("prediction", rows, r#"{"x":"x1"}"#).unwrap();
    // Split boundaries as labelled vertical lines.
    for split in ["hold-out", "forecast"] {
        assert!(s.contains(&format!(" {split}</text>")), "{split}");
    }
    let e = spec("prediction", rows, "{}").unwrap_err();
    assert!(e.contains("needs an x position"), "{e}");
}

// A forecast with its history unioned in: history rows have no yhat, future
// rows no y. Both are part of the schema, so the SVG carries no render warning.
#[test]
fn contract_prediction_history_and_future_no_warnings() {
    let rows = r#"[{"id":"a","ds":1,"y":1.0,"yhat":null},{"id":"a","ds":2,"y":2.0,"yhat":null},
                   {"id":"a","ds":3,"y":null,"yhat":3.0,"yhat_lower":2.5,"yhat_upper":3.5},
                   {"id":"a","ds":4,"y":null,"yhat":4.0,"yhat_lower":3.2,"yhat_upper":4.8}]"#;
    let s = spec("prediction", rows, "{}").unwrap();
    assert!(!s.contains("data-warnings"), "{}", &s[..s.len().min(400)]);
    assert!(s.contains(" forecast</text>"));
}

// Kaplan–Meier: one step line per group, a step-ribbon band per group in its
// colour, and `+` censoring marks.
#[test]
fn contract_km_band_and_censor_marks() {
    let mut rows = Vec::new();
    for (g, s) in [("a", 5.0f64), ("b", 9.0)] {
        for t in 0..6 {
            let y = (-(t as f64) / s).exp();
            rows.push(format!(
                r#"{{"curve_type":"km","series":"{g}","x":{t},"y":{y},"y_low":{},"y_high":{},"n_censor":{}}}"#,
                y * 0.9,
                (y * 1.1).min(1.0),
                (t == 3) as u8
            ));
        }
    }
    let s = spec("curve", &format!("[{}]", rows.join(",")), "{}").unwrap();
    assert!(!s.contains("Kaplan-Meier") && s.contains("survival probability"));
    // Two step ribbons, filled in the two series colours.
    let ribbons: Vec<&str> = s
        .split("<polygon ")
        .skip(1)
        .filter(|t| t.contains("fill-opacity=\"0.180\""))
        .collect();
    assert_eq!(ribbons.len(), 2, "{s}");
    let (r0, r1) = (ribbons[0].to_uppercase(), ribbons[1].to_uppercase());
    assert!(
        r0.contains(&slot(0)) && r1.contains(&slot(1)),
        "{ribbons:?}"
    );
    // A `+` censoring mark per group (stroked paths).
    assert_eq!(s.matches("<path ").count(), 2, "{s}");
}

#[test]
fn contract_auto_dispatch_and_errors() {
    let s = spec(
        "auto",
        r#"[{"row_id":1,"fitted":1.0,"residual":0.2},{"row_id":2,"fitted":2.0,"residual":-0.1},
            {"row_id":3,"fitted":3.0,"residual":0.0},{"row_id":4,"fitted":4.0,"residual":0.3}]"#,
        "{}",
    )
    .unwrap();
    assert!(s.contains("Normal Q-Q") && s.contains("Residuals vs fitted"));
    // A 2×2 PlotGrid of nested sub-plots.
    assert!(
        s.contains("data-grid=\"2 2\"") && s.contains("data-panel=\"3\""),
        "{s}"
    );
    let e = spec("auto", r#"[{"a":1}]"#, "{}").unwrap_err();
    assert!(e.contains("match no plottable schema"), "{e}");
    let e = spec("bogus", "[]", "{}").unwrap_err();
    assert!(e.contains("unknown plot 'bogus'"), "{e}");
}

#[test]
fn every_macro_is_documented() {
    let doc = include_str!("../docs/DOCS.md");
    for m in anofox_visualization::macros::MACROS {
        assert!(
            doc.contains(m.name),
            "docs/DOCS.md does not mention {}",
            m.name
        );
    }
}

/// A term without inference (NULL interval, e.g. ridge) is still drawn as a
/// point — it used to be dropped as non-finite with the whole pointrange.
#[test]
fn interval_rows_without_bounds_keep_their_point() {
    let s = svg(vec![
        Column::new("term", Role::X, strs(&["a", "b", "a", "b"])),
        Column::new("m", Role::Category, strs(&["ols", "ols", "ridge", "ridge"])),
        Column::new(
            "est",
            Role::Value(Kind::Point),
            nums(&[1.0, -0.5, 0.8, -0.2]),
        ),
        Column::new(
            "lo",
            Role::YMin,
            vec![Value::Float(0.5), Value::Float(-1.0), Value::Na, Value::Na],
        ),
        Column::new(
            "hi",
            Role::YMax,
            vec![Value::Float(1.5), Value::Float(0.0), Value::Na, Value::Na],
        ),
        Column::new("f", Role::Flip, nums(&[1.0])),
    ]);
    assert!(
        !s.contains("data-warnings"),
        "no rows dropped: {}",
        &s[..s.len().min(400)]
    );
    let ridge = s.matches("data-series=\"ridge\"").count();
    assert!(ridge >= 2, "both ridge terms drawn, found {ridge}");
}

// ── statistics-plot polish (titles, labels, colours, per-plot details) ────

fn path_rows(name: &str, model: &str) -> String {
    let mut r = Vec::new();
    for (i, x) in [0.01f64, 0.1, 1.0, 10.0].iter().enumerate() {
        for (t, b) in [("tv", 2.0), ("radio", 0.5), ("search", 1.5)] {
            r.push(format!(
                r#"{{"model_id":"{model}","term":"{t}","estimate":{},"index_name":"{name}","index_value":{x}}}"#,
                b / (1.0 + i as f64)
            ));
        }
    }
    format!("[{}]", r.join(","))
}

#[test]
fn contract_default_titles_dropped_and_options_apply() {
    let roc = r#"[{"curve_type":"roc","x":0,"y":0},{"curve_type":"roc","x":0.5,"y":0.8},{"curve_type":"roc","x":1,"y":1}]"#;
    let s = spec("curve", roc, "{}").unwrap();
    assert!(!s.contains("ROC curve"), "no inner title by default");
    assert!(s.contains("false positive rate") && s.contains("true positive rate"));
    let s = spec(
        "curve",
        roc,
        r#"{"title":"My ROC","x_label":"FPR","y_label":"TPR"}"#,
    )
    .unwrap();
    assert!(s.contains("My ROC") && s.contains(">FPR<") && s.contains(">TPR<"));
    let glance = r#"[{"model_id":"ols","metric":"r_squared","value":0.81},{"model_id":"ridge","metric":"r_squared","value":0.80},
        {"model_id":"ols","metric":"aic","value":72.4}]"#;
    let s = spec("summary", glance, "{}").unwrap();
    assert!(!s.contains("Model comparison"));
}

#[test]
fn contract_roc_auc_in_legend_and_pr_base_rate() {
    let roc = r#"[{"curve_type":"roc","model_id":"logistic","x":0,"y":0},{"curve_type":"roc","model_id":"logistic","x":0,"y":1},{"curve_type":"roc","model_id":"logistic","x":1,"y":1},
                  {"curve_type":"roc","model_id":"rule","x":0,"y":0},{"curve_type":"roc","model_id":"rule","x":1,"y":1}]"#;
    let s = spec("curve", roc, "{}").unwrap();
    assert!(
        s.contains("logistic · AUC 1.00") && s.contains("rule · AUC 0.50"),
        "{s}"
    );
    let pr = r#"[{"curve_type":"pr","x":0.0,"y":1.0,"threshold":0.9},{"curve_type":"pr","x":0.5,"y":0.6,"threshold":0.5},
                 {"curve_type":"pr","x":1.0,"y":0.3,"threshold":0.1}]"#;
    let s = spec("curve", pr, "{}").unwrap();
    assert!(s.contains("base rate 0.3"), "inferred base rate");
    let s = spec("curve", pr, r#"{"base_rate":0.25}"#).unwrap();
    assert!(s.contains("base rate 0.25"));
}

#[test]
fn contract_acf_drops_lag_zero() {
    let acf = r#"[{"curve_type":"acf","x":0,"y":1.0,"y_low":-0.2,"y_high":0.2},{"curve_type":"acf","x":1,"y":0.5,"y_low":-0.2,"y_high":0.2},
                  {"curve_type":"acf","x":2,"y":0.25,"y_low":-0.2,"y_high":0.2}]"#;
    let s = spec("curve", acf, "{}").unwrap();
    // Two lollipop heads (lags 1, 2), not three.
    assert_eq!(s.matches("<circle ").count(), 2, "{s}");
    assert!(s.contains(">lag<") && s.contains(">autocorrelation<"));
}

#[test]
fn contract_lambda_path_one_panel_with_marks() {
    let rows = path_rows("lambda", "ridge");
    let s = spec(
        "terms",
        &rows,
        r#"{"lambda_min":0.1,"lambda_1se":1.0,"highlight":["tv"]}"#,
    )
    .unwrap();
    assert!(s.contains("λ.min") && s.contains("λ.1se"));
    assert!(s.contains(">tv<") && s.contains(">radio<") && s.contains(">search<"));
    assert!(s.contains(">coefficient<"));
    // One panel: a single `<svg` document (no grid).
    assert_eq!(s.matches("<svg").count(), 1);
    // facet := true keeps the panel-per-term layout.
    let f = spec("terms", &rows, r#"{"facet":true}"#).unwrap();
    assert!(f.matches("<svg").count() > 1, "grid of term panels");
}

#[test]
fn contract_lars_path_on_l1_fraction() {
    let s = spec("terms", &path_rows("alpha", "lars"), "{}").unwrap();
    assert!(s.contains("fraction of L1 norm") && !s.contains("glmnet"));
}

#[test]
fn contract_quantile_process_with_ols_reference_and_rolling_dates() {
    let mut r = Vec::new();
    for tau in [0.1, 0.5, 0.9] {
        r.push(format!(
            r#"{{"model_id":"quantile","term":"x1","estimate":{tau},"conf_low":0,"conf_high":1,"index_name":"tau","index_value":{tau}}}"#
        ));
    }
    r.push(
        r#"{"model_id":"ols","term":"x1","estimate":0.45,"conf_low":0.4,"conf_high":0.5}"#.into(),
    );
    let s = spec("terms", &format!("[{}]", r.join(",")), "{}").unwrap();
    assert!(s.contains("τ (quantile)") && s.contains("full-sample estimate"));
    let rolling = r#"[{"term":"price","estimate":-1.0,"index_name":"window_end","index_value":20,"window_end":"2024-05-20 00:00:00"},
                      {"term":"price","estimate":-1.5,"index_name":"window_end","index_value":21,"window_end":"2024-05-27 00:00:00"},
                      {"term":"price","estimate":-2.0,"index_name":"window_end","index_value":22,"window_end":"2024-06-03 00:00:00"}]"#;
    let s = spec(
        "terms",
        rolling,
        r#"{"reference":[{"term":"price","estimate":-1.4}]}"#,
    )
    .unwrap();
    assert!(s.contains("window end") && s.contains("2024"), "date axis");
}

#[test]
fn contract_forest_marks_rows_without_ci() {
    let rows = r#"[{"model_id":"ols","term":"x1","estimate":0.5,"conf_low":0.1,"conf_high":0.9},
                   {"model_id":"ridge","term":"x1","estimate":0.4,"conf_low":null,"conf_high":null}]"#;
    let s = spec("terms", rows, "{}").unwrap();
    assert!(s.contains("no interval reported") && s.contains("(no CI)"));
}

#[test]
fn contract_model_colours_are_stable_across_charts() {
    // The same model id keeps its colour whatever else is plotted.
    let one = r#"[{"model_id":"ols","term":"x1","estimate":0.5,"conf_low":0.1,"conf_high":0.9},
                  {"model_id":"ridge","term":"x1","estimate":0.4,"conf_low":0.2,"conf_high":0.6}]"#;
    let two = r#"[{"model_id":"huber","term":"x1","estimate":0.5,"conf_low":0.1,"conf_high":0.9},
                  {"model_id":"ridge","term":"x1","estimate":0.4,"conf_low":0.2,"conf_high":0.6}]"#;
    let ridge = slot(5); // ridge = DataZoo slot 5, mapped to the default palette's slot 5
    for rows in [one, two] {
        let s = spec("terms", rows, "{}").unwrap();
        assert!(
            s.to_uppercase().contains(&ridge),
            "ridge keeps its colour in every chart"
        );
    }
}

#[test]
fn contract_summary_order_na_and_baseline() {
    let glance = r#"[{"model_id":"a","metric":"r_squared","value":0.70},{"model_id":"b","metric":"r_squared","value":0.80},
        {"model_id":"b","metric":"aic","value":10.0}]"#;
    let s = spec("summary", glance, "{}").unwrap();
    assert!(s.contains(">n/a<") && s.contains("Δ = 0.1"));
    assert!(spec("summary", glance, r#"{"baseline":"zero"}"#).is_ok());
    assert!(spec("summary", glance, r#"{"baseline":"nope"}"#).is_err());
}

#[test]
fn contract_prediction_band_and_difference() {
    let p = r#"[{"x":1,"y":1.0,"yhat":1.1,"yhat_lower":0.8,"yhat_upper":1.4,"model_id":"ols"},
        {"x":2,"y":2.0,"yhat":1.9,"yhat_lower":1.6,"yhat_upper":2.2,"model_id":"ols"},
        {"x":1,"y":1.0,"yhat":1.0,"yhat_lower":0.7,"yhat_upper":1.3,"model_id":"huber"},
        {"x":2,"y":2.0,"yhat":2.0,"yhat_lower":1.7,"yhat_upper":2.3,"model_id":"huber"}]"#;
    let s = spec("prediction", p, "{}").unwrap();
    assert_eq!(s.matches("<polygon ").count(), 1, "one band: {s}");
    let d = spec("prediction", p, r#"{"kind":"difference"}"#).unwrap();
    assert!(d.contains("difference vs ols"));
    let effects = r#"[{"model_id":"logistic","focal":1,"focal_name":"tenure_months","x":1,"yhat":0.4},
                      {"model_id":"logistic","focal":1,"focal_name":"tenure_months","x":2,"yhat":0.3}]"#;
    let s = spec("prediction", effects, "{}").unwrap();
    assert!(s.contains("P(y = 1)") && s.contains("tenure months"));
}

#[test]
fn contract_tests_fallback_without_ci_and_pair_labels() {
    let rows = r#"[{"test_id":"B-A","group1":"A","group2":"B","estimate":1.2,"p_adj":0.01,"method":"t tests"},
                   {"test_id":"C-A","group1":"A","group2":"C","estimate":0.2,"p_adj":0.6,"method":"t tests"}]"#;
    let s = spec("tests", rows, "{}").unwrap();
    assert!(s.contains("no CI reported") && s.contains("B − A"));
    assert!(s.contains("p = 0.05"), "significance line labelled");
    let s = spec("tests", rows, r#"{"label":"stars"}"#).unwrap();
    assert!(s.contains(">*<") || s.contains(">**<"));
}

#[test]
fn contract_partial_binary_term_has_group_means() {
    let mut r = Vec::new();
    for i in 0..20 {
        let x = (i % 2) as f64;
        r.push(format!(
            r#"{{"term":"promo","x":{x},"partial_residual":{},"component":{}}}"#,
            x * 2.0 + (i as f64 * 0.37).sin(),
            x * 2.0
        ));
    }
    let s = spec("partial", &format!("[{}]", r.join(",")), "{}").unwrap();
    // No smoother path through two columns of points; two mean dots.
    assert!(!s.contains("loess"));
    assert!(s.matches("<circle ").count() >= 22, "points + means");
}

#[test]
fn contract_km_median_and_number_at_risk() {
    let km = r#"[{"curve_type":"km","series":"a","x":2,"y":0.8,"n_risk":10,"n_event":2,"n_censor":0},
                 {"curve_type":"km","series":"a","x":5,"y":0.4,"n_risk":8,"n_event":4,"n_censor":1},
                 {"curve_type":"km","series":"b","x":3,"y":0.6,"n_risk":10,"n_event":4,"n_censor":0}]"#;
    let s = spec("curve", km, "{}").unwrap();
    assert!(s.contains("number at risk") && s.contains(">10<"));
}

#[test]
fn contract_cooks_index_labels_and_reference() {
    let mut r = Vec::new();
    for i in 1..=20 {
        let d = if i == 7 { 0.9 } else { 0.01 * (i % 3) as f64 };
        r.push(format!(
            r#"{{"row_id":{i},"fitted":{i},"residual":0.1,"cooks_d":{d}}}"#
        ));
    }
    let s = spec(
        "obs",
        &format!("[{}]", r.join(",")),
        r#"{"kind":"cooks","label_top":1}"#,
    )
    .unwrap();
    assert!(
        s.contains(">4/n<") && s.contains(">7<") && s.contains("Cook"),
        "{s}"
    );
}

#[test]
fn contract_rolling_accepts_a_date_index_and_compare_stars() {
    let rows = r#"[{"term":"price","estimate":-1.0,"conf_low":-2,"conf_high":0,"index_name":"window_end","index_value":"2024-05-20"},
                   {"term":"price","estimate":-1.5,"conf_low":-2.5,"conf_high":-0.5,"index_name":"window_end","index_value":"2024-05-27"}]"#;
    let s = spec("terms", rows, "{}").unwrap();
    assert!(s.contains("window end"));
    let data = r#"[{"g":"a","y":1.0},{"g":"a","y":1.4},{"g":"b","y":2.1},{"g":"b","y":2.6}]"#;
    let t = r#"[{"group1":"a","group2":"b","p_adj":0.004}]"#;
    let s = spec(
        "compare",
        data,
        &format!(r#"{{"value":"y","factor":"g","label":"stars","tests":{t}}}"#),
    )
    .unwrap();
    assert!(s.contains(">**<") && !s.contains(">stars<"));
    // A ggpubr template still works.
    let s = spec(
        "compare",
        data,
        &format!(r#"{{"value":"y","factor":"g","label":"p = {{p.adj}}","tests":{t}}}"#),
    )
    .unwrap();
    assert!(s.contains("p = 0.004"), "{s}");
}

#[test]
fn plain_bars_with_intervals_are_one_colour() {
    let s = svg(vec![
        Column::new(
            "x",
            Role::X,
            vec![
                Value::Str("a".into()),
                Value::Str("b".into()),
                Value::Str("c".into()),
            ],
        ),
        Column::new("y", Role::Value(Kind::Bar), nums(&[1.0, 2.0, 3.0])),
        Column::new("lo", Role::YMin, nums(&[0.5, 1.5, 2.5])),
        Column::new("hi", Role::YMax, nums(&[1.5, 2.5, 3.5])),
    ]);
    assert!(
        !s.contains("#E86433") && !s.contains("#e86433"),
        "no per-bar palette"
    );
}

// ── Chart chrome follows the dashboard theme ─────────────────────────────
fn hexu((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn render_in(cols: &[Column], spec: &str, dark: bool) -> String {
    use anofox_visualization::{render_with, RenderOptions};
    let set = anofox_visualization::theme::resolve(spec).unwrap();
    let t = if dark { set.dark } else { set.light };
    let o = RenderOptions {
        theme: std::sync::Arc::new(t),
        ..RenderOptions::default()
    };
    render_with(cols, 480, 320, &o).unwrap()
}

#[test]
fn chart_text_and_grid_use_theme_tokens() {
    let cols = vec![
        Column::new("w", Role::X, strs(&["W1", "W2", "W3"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[30.0, 22.0, 41.0])),
    ];
    for dark in [false, true] {
        let set = anofox_visualization::theme::resolve("light").unwrap();
        let t = if dark { &set.dark } else { &set.light };
        let s = render_in(&cols, "light", dark);
        // No ggplot defaults: grey30 tick text, grey92 grid, dark bar outlines,
        // the generic font.
        for gone in [
            "#4D4D4D",
            "#EBEBEB",
            "#323232",
            "font-family=\"sans-serif\"",
        ] {
            assert!(!s.contains(gone), "dark={dark}: {gone} left in {s}");
        }
        assert!(
            s.contains(&format!("fill=\"{}\">W1<", hexu(t.chart_text()))),
            "{s}"
        );
        assert!(
            s.contains(&hexu(t.chart_grid())),
            "grid in the theme colour"
        );
        assert!(s.contains("Hanken Grotesk"), "theme font family");
        // Bars part with a card-coloured hairline.
        assert!(
            s.contains(&format!("stroke=\"{}\"", hexu(t.colors.card))),
            "{s}"
        );
    }
    // A custom theme's muted ink paints the ticks.
    let acme =
        r##"{"name":"acme","colors":{"muted":"#5b6478"},"font":{"family":"Inter, sans-serif"}}"##;
    let s = render_in(&cols, acme, false);
    assert!(
        s.contains("fill=\"#5B6478\">W1<") && s.contains("font-family=\"Inter, sans-serif\""),
        "{s}"
    );
}

fn heatmap_cols(labels: bool) -> Vec<Column> {
    let mut cols = vec![
        Column::new("w", Role::X, strs(&["W1", "W2", "W1", "W2"])),
        Column::new("c", Role::Y, strs(&["web", "web", "api", "api"])),
        Column::new(
            "v",
            Role::Value(Kind::Heatmap),
            nums(&[1.5, 40.25, 20.0, 1234.5]),
        ),
        Column::new("f", Role::YFormat, strs(&["$"])),
    ];
    if labels {
        cols.push(Column::new("l", Role::DataLabels, strs(&[""])));
    }
    cols
}

#[test]
fn heatmap_labels_contrast_and_order() {
    let t = anofox_visualization::theme::default_light();
    let s = svg(heatmap_cols(true));
    // Values in the panel format, written into the cells.
    assert!(s.contains(">$1.5<") && s.contains(">$1,235<"), "{s}");
    // Dark text on the pale low cell, light (card) text on the deep high cell.
    assert!(
        s.contains(&format!(
            "fill=\"{}\" class=\"gg-mark gg-text\" data-geom=\"text\">$1.5<",
            hexu(t.colors.ink)
        )),
        "{s}"
    );
    assert!(
        s.contains(&format!(
            "fill=\"{}\" class=\"gg-mark gg-text\" data-geom=\"text\">$1,235<",
            hexu(t.colors.card)
        )),
        "{s}"
    );
    // Rows keep the SQL order, first on top: "web" is drawn above "api".
    let y_of = |label: &str| -> f64 {
        let i = s.find(&format!(">{label}</text>")).unwrap();
        let tag = &s[s[..i].rfind("<text").unwrap()..i];
        let k = tag.find(" y=\"").unwrap() + 4;
        tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap()
    };
    assert!(y_of("web") < y_of("api"));
    // Thin card-coloured gaps between cells, no dark borders.
    assert!(s.contains(&format!(
        "stroke=\"{}\" stroke-width=\"2.00\"",
        hexu(t.colors.card)
    )));
    assert!(!s.contains("#323232"));
    // Formatted tooltip values beside the raw ones; the colourbar in dollars.
    assert!(
        s.contains("data-value=\"1234.5\"") && s.contains("data-fvalue=\"$1,234.50\""),
        "{s}"
    );
    assert!(
        s.contains(">W1, api: $20<") || s.contains("W1, api: $20"),
        "{s}"
    );
    // Without ::DATALABELS no cell text.
    assert!(!svg(heatmap_cols(false)).contains(">$1.5<"));
}

#[test]
fn heatmap_diverges_around_zero() {
    let t = anofox_visualization::theme::default_light();
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["a", "b", "c"])),
        Column::new("c", Role::Y, strs(&["r", "r", "r"])),
        Column::new("v", Role::Value(Kind::Heatmap), nums(&[-10.0, 0.0, 10.0])),
    ]);
    let [lo, mid, hi] = t.diverging_ramp();
    for c in [lo, mid, hi] {
        assert!(s.contains(&hexu(c)), "{} in {s}", hexu(c));
    }
}

fn status_heatmap(extra: Column) -> Vec<Column> {
    vec![
        Column::new("w", Role::X, strs(&["a", "b", "c"])),
        Column::new("c", Role::Y, strs(&["r", "r", "r"])),
        Column::new("v", Role::Value(Kind::Heatmap), nums(&[10.0, 30.0, 60.0])),
        Column::new("f", Role::YFormat, strs(&["percent"])),
        Column::new("l", Role::DataLabels, strs(&[""])),
        extra,
    ]
}

/// `::COLORSCALE` on a heatmap: a status ramp good → warn → bad in the
/// theme's status tiles (light, dark, colour-blind), reversed for
/// `_HIGH_GOOD`; tooltips keep the formatted value.
#[test]
fn heatmap_colorscale_runs_good_to_bad() {
    use anofox_visualization::Scale;
    for spec in ["light", "colorblind", "high-contrast"] {
        for dark in [false, true] {
            let set = anofox_visualization::theme::resolve(spec).unwrap();
            let t = if dark { &set.dark } else { &set.light };
            let [good, _, bad] = t.status_tiles();
            let cs = |sc| Column::new("s", Role::ColorScale(sc), strs(&[""]));
            let s = render_in(&status_heatmap(cs(Scale::LowGood)), spec, dark);
            let fill_at = |s: &str, label: &str| -> String {
                let i = s.find(&format!("data-fvalue=\"{label}\"")).expect(label);
                let tag = &s[s[..i].rfind('<').unwrap()..i];
                let k = tag.find("fill=\"").unwrap() + 6;
                tag[k..k + 7].to_string()
            };
            assert_eq!(fill_at(&s, "10%"), hexu(good), "{spec} dark={dark}");
            assert_eq!(fill_at(&s, "60%"), hexu(bad), "{spec} dark={dark}");
            let s = render_in(&status_heatmap(cs(Scale::HighGood)), spec, dark);
            assert_eq!(fill_at(&s, "10%"), hexu(bad), "{spec} dark={dark}");
            assert_eq!(fill_at(&s, "60%"), hexu(good), "{spec} dark={dark}");
        }
    }
}

/// `::THRESHOLDS` on a heatmap: one status colour per band, a stepped legend
/// naming the bands high to low, data labels legible on each band.
#[test]
fn heatmap_thresholds_step_by_band() {
    for dark in [false, true] {
        let set = anofox_visualization::theme::resolve("light").unwrap();
        let t = if dark { &set.dark } else { &set.light };
        let [good, warn, bad] = t.status_tiles();
        let rules = Column::new("t", Role::Thresholds, strs(&[">=50:bad; >=20:warn; good"]));
        let s = render_in(&status_heatmap(rules), "light", dark);
        for c in [good, warn, bad] {
            assert!(s.contains(&hexu(c)), "{} in {s}", hexu(c));
        }
        let hi = s.find(">≥ 50%<").expect("≥ 50% band");
        let mid = s.find(">20%–50%<").expect("20–50% band");
        let lo = s
            .find(">< 20%<")
            .or_else(|| s.find(">&lt; 20%<"))
            .expect("< 20% band");
        assert!(hi < mid && mid < lo, "bands listed high to low");
        for (v, fill) in [("10%", good), ("30%", warn), ("60%", bad)] {
            let ink = hexu(t.text_on(fill));
            assert!(
                s.contains(&format!(
                    "fill=\"{ink}\" class=\"gg-mark gg-text\" data-geom=\"text\">{v}<"
                )),
                "{v} ink {ink}"
            );
        }
        assert!(s.contains("data-fvalue=\"30%\""), "tooltips keep the value");
    }
}

/// `::COLORSCALE_DIVERGING`: negative bad, positive good, the neutral midpoint
/// at 0 — and in the dark variant the near-midpoint tiles stay data colours
/// (the dark remap greys neither them nor the theme's own diverging tiles).
#[test]
fn heatmap_diverging_status_and_dark_midpoint() {
    use anofox_visualization::Scale;
    let cols = |extra: Option<Column>| {
        let mut v = vec![
            Column::new("w", Role::X, strs(&["a", "b", "c", "d"])),
            Column::new("c", Role::Y, strs(&["r", "r", "r", "r"])),
            Column::new(
                "v",
                Role::Value(Kind::Heatmap),
                nums(&[-10.0, -1.0, 0.0, 10.0]),
            ),
        ];
        v.extend(extra);
        v
    };
    for dark in [false, true] {
        let set = anofox_visualization::theme::resolve("light").unwrap();
        let t = if dark { &set.dark } else { &set.light };
        let [bad, good] = t.status_arms();
        let mid = t.diverging_ramp()[1];
        let div = Column::new("s", Role::ColorScale(Scale::Diverging), strs(&[""]));
        let s = render_in(&cols(Some(div)), "light", dark);
        for c in [bad, mid, good] {
            assert!(s.contains(&hexu(c)), "{} in {s}", hexu(c));
        }
        // The tile just below zero: a hint of the bad (red) end, not a grey the
        // dark remap inverted; likewise on the theme's own diverging ramp.
        let fill_of = |s: &str| -> (u8, u8, u8) {
            let i = s.find("data-value=\"-1\"").expect("tile -1");
            let tag = &s[s[..i].rfind('<').unwrap()..i];
            let k = tag.find("fill=\"#").unwrap() + 7;
            let p = |j: usize| u8::from_str_radix(&tag[k + j..k + j + 2], 16).unwrap();
            (p(0), p(2), p(4))
        };
        let near = fill_of(&s);
        let d = |a: (u8, u8, u8), b: (u8, u8, u8)| {
            (a.0 as i32 - b.0 as i32).abs()
                + (a.1 as i32 - b.1 as i32).abs()
                + (a.2 as i32 - b.2 as i32).abs()
        };
        assert!(
            near.0 > near.1 && d(near, mid) < 60,
            "near-zero {near:?} (dark={dark})"
        );
        let near = fill_of(&render_in(&cols(None), "light", dark));
        assert!(
            d(near, t.diverging_ramp()[1]) < 60,
            "theme near-zero {near:?} (dark={dark})"
        );
    }
}

/// `(x, y, width, height)` of every `<rect data-geom="tile">` — a heatmap cell.
fn tile_rects(svg: &str) -> Vec<(f64, f64, f64, f64)> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<rect ") {
        let tag = &rest[i..i + rest[i..].find('>').unwrap()];
        if tag.contains("data-geom=\"tile\"") {
            let attr = |a: &str| -> f64 {
                let k = tag.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap()
            };
            out.push((attr("x"), attr("y"), attr("width"), attr("height")));
        }
        rest = &rest[i + 6..];
    }
    out
}

/// #332: a row with fewer distinct x points than its neighbours (a sparse
/// `::YAXIS` level on a shared, dense date `::XAXIS`) still gets tiles the
/// same size as every other row — the x scale's resolution (the smallest
/// gap anywhere in the shared column, ggplot-rs `GeomTile`) and the y
/// scale's fixed category slots size every tile alike; only the sparse
/// row's row has fewer of them, with gaps where it has no data (not taller
/// or narrower ones).
#[test]
fn heatmap_tiles_are_uniform_for_a_sparse_row() {
    let dense = [
        "2026-09-01",
        "2026-09-03",
        "2026-09-05",
        "2026-09-07",
        "2026-09-09",
        "2026-09-11",
        "2026-09-13",
        "2026-09-15",
    ];
    let sparse = ["2026-09-01", "2026-09-08", "2026-09-15"];
    let mut x = Vec::new();
    let mut y = Vec::new();
    for d in dense {
        x.push(d);
        y.push("sys1");
    }
    for d in sparse {
        x.push(d);
        y.push("sys2");
    }
    let cols = vec![
        Column::new("w", Role::X, strs(&x)),
        Column::new("c", Role::Y, strs(&y)),
        Column::new(
            "v",
            Role::Value(Kind::Heatmap),
            nums(&vec![0.0; dense.len() + sparse.len()]),
        ),
    ];
    let s = svg(cols);
    let tiles = tile_rects(&s);
    assert_eq!(tiles.len(), dense.len() + sparse.len(), "{s}");
    let (w0, h0) = (tiles[0].2, tiles[0].3);
    for (x, y, w, h) in &tiles {
        assert!(
            (w - w0).abs() < 1e-6 && (h - h0).abs() < 1e-6,
            "every tile is {w0}x{h0}; got {w}x{h} at ({x}, {y}) — {s}"
        );
    }
    // sys1 (dense, on top) and sys2 (sparse, below) occupy the same height.
    let heights_of = |series: &str| -> Vec<f64> {
        let mut rest = s.as_str();
        let mut out = Vec::new();
        while let Some(i) = rest.find("<rect ") {
            let tag = &rest[i..i + rest[i..].find('>').unwrap()];
            if tag.contains("data-geom=\"tile\"")
                && tag.contains(&format!("data-series=\"{series}\""))
            {
                let k = tag.find(" y=\"").unwrap() + 4;
                out.push(tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap());
            }
            rest = &rest[i + 6..];
        }
        out
    };
    let sys1_y = heights_of("sys1");
    let sys2_y = heights_of("sys2");
    assert!(!sys1_y.is_empty() && !sys2_y.is_empty(), "{s}");
    assert!(
        (sys1_y[0] - sys2_y[0]).abs() > 1.0,
        "sys1 and sys2 are drawn in different bands: {s}"
    );
}

/// #332 follow-up: a *date* `::XAXIS` (the real case — DuckDB's DATE type,
/// `Value::DateTime` here, not the text dates the test above uses) must
/// still have every tile fill its grid column, not ggplot-rs `GeomTile`'s
/// own continuous-axis `resolution()` (the smallest gap *anywhere in the
/// whole shared column*): with two rows at different, interleaved cadences
/// — sys1 every 2 days, sys2 every 7 but landing 1 day from a sys1 point —
/// that global minimum (1 day) is narrower than either row's own spacing
/// (2 and 7 days), so a tile used to fill only a fraction of the gap to its
/// neighbour. `render_heatmap`'s `heatmap_x_axis` discretizes a date x the
/// same way the `::YAXIS` already is, so every tile now fills the full
/// column width (its x step, the gap to its neighbour on the same row) —
/// asserted at >= 90% to allow the thin card-coloured gap between cells.
#[test]
fn heatmap_date_x_tiles_fill_their_column_width() {
    const DAY: i64 = 86_400;
    const T0: i64 = 1_788_220_800; // 2026-09-01 UTC, a whole day
    let dense_days = [0, 2, 4, 6, 8, 10, 12, 14]; // every 2 days
    let sparse_days = [0, 7, 14]; // every 7 days — day 7 sits 1 day from day 6/8
    let mut x = Vec::new();
    let mut y = Vec::new();
    for &d in &dense_days {
        x.push(Value::DateTime(T0 + d * DAY));
        y.push(Value::Str("sys1".to_string()));
    }
    for &d in &sparse_days {
        x.push(Value::DateTime(T0 + d * DAY));
        y.push(Value::Str("sys2".to_string()));
    }
    let n = dense_days.len() + sparse_days.len();
    let cols = vec![
        Column::new("w", Role::X, x),
        Column::new("c", Role::Y, y),
        Column::new("v", Role::Value(Kind::Heatmap), nums(&vec![0.0; n])),
    ];
    let s = svg(cols);
    let tiles = tile_rects(&s);
    assert_eq!(tiles.len(), n, "{s}");
    // Grid-column width: the x gap between any two adjacent distinct days
    // in the series — the minimum here is 1 day (sys1's day 6 to sys2's
    // day 7), which the discretized axis turns into one shared slot width.
    let mut xs: Vec<f64> = tiles.iter().map(|(x, _, _, _)| *x).collect();
    xs.sort_by(|a, b| a.total_cmp(b));
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let step = xs
        .windows(2)
        .map(|w| w[1] - w[0])
        .fold(f64::INFINITY, f64::min);
    let (w0, h0) = (tiles[0].2, tiles[0].3);
    for (tx, ty, w, h) in &tiles {
        assert!(
            (w - w0).abs() < 1e-6 && (h - h0).abs() < 1e-6,
            "every tile is {w0}x{h0}; got {w}x{h} at ({tx}, {ty}) — {s}"
        );
    }
    assert!(
        w0 >= 0.9 * step,
        "tile width {w0} is less than 90% of the x step {step} — {s}"
    );
    // The axis prints clean dates, not a half-day continuous-axis artefact.
    assert!(s.contains(">2026-09-"), "{s}");
    assert!(!s.contains("12:00:00"), "{s}");
    // #332 follow-up: thinning the printed labels (9 distinct days down to
    // 5 drawn ones in this 480px panel) must not trip ggplot-rs's crowded-
    // axis auto-rotate. Before ggplot-rs 0.22.1 (sipemu/ggplot-rs#162) the
    // auto-rotate estimated spacing from *every* grid column
    // (`Scale::breaks().len()`), not just the ones that got a label, so it
    // still thought this was too crowded to sit flat and rotated to 45° —
    // this is why #341 carried a local `axis_text_x_angle` workaround.
    // 0.22.1 counts only the drawn labels, correctly sees 5 labels fit flat
    // in 480px, and leaves them unrotated — no theme override needed any
    // more. The kept labels stay centred under their tick
    // (`text-anchor="middle"`), not right-anchored the way a genuinely
    // rotated label is.
    assert!(!s.contains("rotate(45.0"), "{s}");
    assert!(!s.contains("rotate(-45.0"), "{s}");
    assert!(!s.contains("rotate(90.0"), "{s}");
    assert!(!s.contains("rotate(270.0"), "{s}");
    let before_label = &s[..s.find(">2026-09-01<").unwrap()];
    let tag_start = before_label.rfind("<text").unwrap();
    assert!(
        before_label[tag_start..].contains("text-anchor=\"middle\""),
        "the kept label stays centred under its tick, not right-anchored: {}",
        &before_label[tag_start..]
    );
}

/// #332: a text `::HEATMAP` measure (a status word, coloured with `::COLORS`
/// as a level map) renders — never the old `Conversion Error: Could not
/// convert string … to DOUBLE` from the SQL planner forcing the column to
/// DOUBLE, nor a blank "No numeric values to plot" note — and its legend
/// prints the words themselves, not numeric band boundaries.
#[test]
fn heatmap_text_measure_gets_a_categorical_legend() {
    let cols = vec![
        Column::new("w", Role::X, strs(&["a", "b", "c", "d"])),
        Column::new("c", Role::Y, strs(&["r", "r", "r", "r"])),
        Column::new(
            "v",
            Role::Value(Kind::Heatmap),
            strs(&["blocked", "peer violation", "QP-ready", "QP-ready"]),
        ),
        Column::new(
            "m",
            Role::GaugeColors,
            strs(&["blocked:bad; peer violation:warn; QP-ready:good"]),
        ),
    ];
    let t = anofox_visualization::theme::ResolvedTheme::default();
    let s = render(&cols, 480, 320).expect("renders").to_lowercase();
    for (word, (r, g, b)) in [
        ("blocked", t.colors.negative),
        ("peer violation", t.colors.warning),
        ("qp-ready", t.colors.positive),
    ] {
        let hex = format!("#{r:02x}{g:02x}{b:02x}");
        let rgb = format!("rgb({r},{g},{b})");
        assert!(
            s.contains(&hex) || s.contains(&rgb),
            "{word}'s colour in {s}"
        );
    }
    // The legend names the words, in the map's written order — never a
    // numeric band like "≥ 2" / "1–2".
    let (b, p, q) = (
        s.find(">blocked<"),
        s.find(">peer violation<"),
        s.find(">qp-ready<"),
    );
    assert!(b.is_some() && p.is_some() && q.is_some(), "{s}");
    assert!(b < p && p < q, "legend order follows the ::COLORS map: {s}");
    assert!(!s.contains("no numeric values"), "{s}");
    // Without ::COLORS: still a plain discrete legend (dz_scale), not an error.
    let plain = render(&cols[..3], 480, 320).expect("renders");
    assert!(
        !plain.to_lowercase().contains("no numeric values"),
        "{plain}"
    );
}

#[test]
fn tooltip_values_follow_yformat_and_locale() {
    use anofox_visualization::{format::Locale, render_with, RenderOptions};
    let cols = vec![
        Column::new("d", Role::X, strs(&["2024-03-01", "2024-03-02"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[1234.5, 12.0])),
        Column::new("f", Role::YFormat, strs(&["€"])),
    ];
    let s = svg(cols.clone());
    assert!(s.contains("data-fvalue=\"€1,234.50\""), "{s}");
    assert!(!s.contains("data-fx="), "en-US keeps ISO dates");
    let o = RenderOptions {
        locale: Locale::DE_DE,
        ..RenderOptions::default()
    };
    let s = render_with(&cols, 480, 320, &o).unwrap();
    assert!(
        s.contains("data-fvalue=\"1.234,50 €\"") && s.contains("data-fx=\"01.03.2024\""),
        "{s}"
    );
    // A percent kind's fractions read as percent.
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W1"])),
        Column::new("c", Role::Category, strs(&["a", "b"])),
        Column::new("n", Role::Value(Kind::BarPercent), nums(&[30.0, 10.0])),
    ]);
    assert!(s.contains("data-fvalue=\"75%\""), "{s}");
}

// ── a bar + line combo: the line takes the next palette colour, drawn above
// the bars (it used to share the bars' brand colour and vanish into them) ──
#[test]
fn bar_line_combo_line_is_visible() {
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W2", "W3"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[30.0, 41.0, 26.0])),
        Column::new("r", Role::Value(Kind::Line), nums(&[24.0, 32.0, 20.0])),
    ]);
    let lines = polylines(&s);
    assert_eq!(lines.len(), 1, "{s}");
    assert!(
        lines[0].contains(&slot(1)),
        "line in palette slot 1: {}",
        lines[0]
    );
    assert!(
        !lines[0].contains(&slot(0)),
        "not the bars' colour: {}",
        lines[0]
    );
    let last_bar = s.rfind("<rect ").unwrap();
    assert!(
        s.rfind("<polyline ").unwrap() > last_bar,
        "line drawn above the bars"
    );
}

// ── a ::YFORMAT starting with a space is a suffix (`' kg'` → "12 kg"), on the
// axis and in tooltips — the spec must reach the formatter untrimmed ──
#[test]
fn yformat_leading_space_is_a_suffix() {
    let s = svg(vec![
        Column::new("w", Role::X, strs(&["W1", "W2"])),
        Column::new("n", Role::Value(Kind::Bar), nums(&[12.0, 30.0])),
        Column::new("f", Role::YFormat, strs(&[" kg", " kg"])),
    ]);
    assert!(s.contains("12 kg"), "suffix in the tooltip value: {s}");
    assert!(!s.contains(">kg"), "no unit before the number: {s}");
}

// One model's coefficients: above the null value in the brand blue, below it
// in the theme's red (the sign at a glance); several models keep series colours.
#[test]
fn contract_terms_colour_by_sign() {
    let th = anofox_visualization::theme::default_light();
    let hex = |(r, g, b): (u8, u8, u8)| format!("#{r:02X}{g:02X}{b:02X}");
    let (blue, red) = (slot(0), hex(th.colors.negative));
    let s = spec(
        "terms",
        r#"[{"term":"up","estimate":0.5,"conf_low":0.2,"conf_high":0.8},
            {"term":"down","estimate":-0.4,"conf_low":-0.7,"conf_high":-0.1}]"#,
        "{}",
    )
    .unwrap();
    let circles: Vec<&str> = s.split("<circle ").skip(1).collect();
    assert!(
        circles.iter().any(|c| c.contains(&blue)),
        "a blue point: {s}"
    );
    assert!(circles.iter().any(|c| c.contains(&red)), "a red point: {s}");
    // odds ratios: below 1 is red
    let s = spec(
        "terms",
        r#"[{"term":"or","estimate":0.8,"conf_low":0.7,"conf_high":0.9}]"#,
        r#"{"reference":1}"#,
    )
    .unwrap();
    assert!(s.split("<circle ").skip(1).any(|c| c.contains(&red)), "{s}");
}

// ── #32: waterfall / bullet / funnel ─────────────────────────────────────
/// Every start tag carrying `attr="v"`.
fn tags_with<'a>(svg: &'a str, attr: &str, v: &str) -> Vec<&'a str> {
    let needle = format!(" {attr}=\"{v}\"");
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find(&needle) {
        let start = rest[..i].rfind('<').unwrap();
        let end = i + rest[i..].find('>').unwrap();
        out.push(&rest[start..end]);
        rest = &rest[end..];
    }
    out
}
fn attr_of<'a>(tag: &'a str, a: &str) -> Option<&'a str> {
    let k = tag.find(&format!(" {a}=\""))? + a.len() + 3;
    Some(&tag[k..k + tag[k..].find('"')?])
}
fn dump(name: &str, s: &str) {
    if let Ok(dir) = std::env::var("ANOFOX_DUMP_SVG") {
        std::fs::write(format!("{dir}/{name}.svg"), s).unwrap();
    }
}

fn waterfall_cols() -> Vec<Column> {
    vec![
        Column::new(
            "step",
            Role::X,
            strs(&["Budget", "Volume", "Price", "Mix", "FX"]),
        ),
        Column::new(
            "eur",
            Role::Value(Kind::Waterfall),
            nums(&[100.0, 25.0, -12.0, 8.0, -6.0]),
        ),
        Column::new("t", Role::Label, strs(&["Budget to actual"])),
    ]
}

#[test]
fn waterfall_bridges_start_to_end() {
    let s = svg(waterfall_cols());
    dump("waterfall", &s);
    // Start total, four steps and the closing End total.
    for x in ["Budget", "Volume", "Price", "Mix", "FX", "End"] {
        let t = tags_with(&s, "data-x", x);
        assert!(t.iter().any(|t| t.starts_with("<rect")), "bar for {x}: {s}");
    }
    let end = tags_with(&s, "data-x", "End");
    let end = end.iter().find(|t| t.starts_with("<rect")).unwrap();
    // Each bar reports its own value: the steps signed, the totals their level.
    assert_eq!(attr_of(end, "data-value"), Some("115"));
    // The series is the step itself: a click selects the step.
    assert_eq!(attr_of(end, "data-series"), Some("End"));
    let price = tags_with(&s, "data-x", "Price");
    let price = price.iter().find(|t| t.starts_with("<rect")).unwrap();
    assert_eq!(attr_of(price, "data-value"), Some("-12"));
    assert_eq!(attr_of(price, "data-series"), Some("Price"));
    // Increases / decreases in the theme's positive / negative colours.
    let th = anofox_visualization::theme::default_light();
    assert_eq!(
        attr_of(price, "fill"),
        Some(hexu(th.colors.negative).as_str())
    );
    let vol = tags_with(&s, "data-x", "Volume");
    let vol = vol.iter().find(|t| t.starts_with("<rect")).unwrap();
    assert_eq!(
        attr_of(vol, "fill"),
        Some(hexu(th.colors.positive).as_str())
    );
    // The Price step floats: it starts at the running level, not at 0, so it
    // is shorter than the Budget bar.
    let budget = tags_with(&s, "data-x", "Budget");
    let budget = budget.iter().find(|t| t.starts_with("<rect")).unwrap();
    let h = |t: &str| attr_of(t, "height").unwrap().parse::<f64>().unwrap();
    assert!(h(price) < h(budget) / 4.0, "{price} vs {budget}");
    // Signed data labels and connectors between the bars.
    assert!(
        s.contains(">+25<") && s.contains(">-12<") && s.contains(">115<"),
        "{s}"
    );
    assert!(s.matches("<line ").count() + s.matches("<polyline ").count() >= 5);
}

/// #1318: `::LOWER_GOOD` — a cost waterfall draws a saving (a decrease) in
/// the positive colour and an increase in the negative one.
#[test]
fn a_lower_good_waterfall_flips_its_colours() {
    let th = anofox_visualization::theme::default_light();
    let fill = |s: &str, x: &str| {
        let t = tags_with(s, "data-x", x);
        let t = t
            .iter()
            .find(|t| t.starts_with("<rect"))
            .unwrap()
            .to_string();
        attr_of(&t, "fill").unwrap().to_string()
    };
    let mut cols = waterfall_cols();
    cols.push(Column::new("lg", Role::LowerGood, strs(&["true"])));
    let s = svg(cols);
    assert_eq!(fill(&s, "Price"), hexu(th.colors.positive));
    assert_eq!(fill(&s, "Volume"), hexu(th.colors.negative));
    // 'no' (or false) keeps the usual colours
    let mut cols = waterfall_cols();
    cols.push(Column::new("lg", Role::LowerGood, strs(&["no"])));
    let s = svg(cols);
    assert_eq!(fill(&s, "Price"), hexu(th.colors.negative));
}

#[test]
fn waterfall_null_and_tagged_rows_are_totals() {
    let s = svg(vec![
        Column::new("s", Role::X, strs(&["Q1", "+A", "-B", "Q2", "+C", "Q3"])),
        Column::new(
            "v",
            Role::Value(Kind::Waterfall),
            vec![
                Value::Float(50.0),
                Value::Float(10.0),
                Value::Float(-5.0),
                Value::Na,
                Value::Float(20.0),
                Value::Float(70.0),
            ],
        ),
        Column::new("k", Role::Category, strs(&["", "", "", "", "", "total"])),
    ]);
    let bar = |x: &str| {
        tags_with(&s, "data-x", x)
            .into_iter()
            .find(|t| t.starts_with("<rect"))
            .unwrap()
            .to_string()
    };
    assert_eq!(attr_of(&bar("Q2"), "data-value"), Some("55"));
    let th = anofox_visualization::theme::default_light();
    let brand = hexu(th.color(0));
    assert_eq!(attr_of(&bar("Q2"), "fill"), Some(brand.as_str()));
    assert_eq!(attr_of(&bar("Q3"), "data-value"), Some("70"));
    // The last row is a total: no extra End bar.
    assert!(tags_with(&s, "data-x", "End").is_empty());
}

#[test]
fn bullet_draws_bands_measure_and_goal() {
    let s = svg(vec![
        Column::new("r", Role::X, strs(&["North", "South"])),
        Column::new("v", Role::Value(Kind::Bullet), nums(&[72.0, 91.0])),
        Column::new("g", Role::RefLine, nums(&[80.0, 85.0])),
        Column::new("b", Role::Range, strs(&["50,75,100"])),
    ]);
    dump("bullet", &s);
    let north: Vec<&str> = tags_with(&s, "data-x", "North")
        .into_iter()
        .filter(|t| t.starts_with("<rect"))
        .collect();
    // Three bands, the measure and the goal tick.
    assert_eq!(north.len(), 5, "{north:#?}");
    // Every mark of the row selects the row; only the measure has a value.
    assert!(north
        .iter()
        .all(|t| attr_of(t, "data-series") == Some("North")));
    let valued: Vec<_> = north
        .iter()
        .filter_map(|t| attr_of(t, "data-value"))
        .collect();
    assert_eq!(valued, ["72"]);
    // The goal tick and the bands say what they are in the tooltip.
    assert!(s.contains("<title>Goal 80</title>"), "{s}");
    assert!(s.contains("<title>Range 50 – 75</title>"), "{s}");
    // Horizontal: the measure bar is wider than tall, and North (first row)
    // sits above South.
    let m = north
        .iter()
        .find(|t| attr_of(t, "data-value") == Some("72"))
        .unwrap();
    let f = |t: &str, a: &str| attr_of(t, a).unwrap().parse::<f64>().unwrap();
    assert!(f(m, "width") > f(m, "height"), "{m}");
    let south = tags_with(&s, "data-x", "South")
        .into_iter()
        .find(|t| t.starts_with("<rect") && attr_of(t, "data-value") == Some("91"))
        .unwrap();
    assert!(f(m, "y") < f(south, "y"));
}

#[test]
fn funnel_widths_by_value_with_conversion() {
    let s = svg(vec![
        Column::new(
            "st",
            Role::X,
            strs(&["Visits", "Signups", "Trials", "Paid"]),
        ),
        Column::new(
            "n",
            Role::Value(Kind::Funnel),
            nums(&[10000.0, 2500.0, 1000.0, 250.0]),
        ),
    ]);
    dump("funnel", &s);
    let bar = |x: &str| {
        tags_with(&s, "data-x", x)
            .into_iter()
            .find(|t| t.starts_with("<rect"))
            .unwrap()
            .to_string()
    };
    let f = |t: &str, a: &str| attr_of(t, a).unwrap().parse::<f64>().unwrap();
    let (v, p) = (bar("Visits"), bar("Paid"));
    assert_eq!(attr_of(&v, "data-value"), Some("10000"));
    // Widths by value, centred on one axis, first stage on top.
    assert!((f(&v, "width") / f(&p, "width") - 40.0).abs() < 1.0);
    let mid = |t: &str| f(t, "x") + f(t, "width") / 2.0;
    assert!((mid(&v) - mid(&p)).abs() < 0.5);
    assert!(f(&v, "y") < f(&p, "y"));
    // Conversion from the previous stage.
    assert!(s.contains("25%") && s.contains("40%"), "{s}");
}

#[test]
fn bullet_bands_stay_quiet_in_dark_mode() {
    let cols = vec![
        Column::new("r", Role::X, strs(&["North"])),
        Column::new("v", Role::Value(Kind::Bullet), nums(&[72.0])),
        Column::new("b", Role::Range, strs(&["50,75,100"])),
    ];
    let lum = |hex: &str| {
        let p = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap() as f64;
        (0.299 * p(1) + 0.587 * p(3) + 0.114 * p(5)) / 255.0
    };
    for dark in [false, true] {
        let s = render_in(&cols, "default", dark);
        let bands: Vec<f64> = tags_with(&s, "data-x", "North")
            .into_iter()
            .filter(|t| t.contains("<title>Range") || attr_of(t, "data-value").is_none())
            .filter_map(|t| attr_of(t, "fill").map(lum))
            .collect();
        assert_eq!(bands.len(), 3, "{s}");
        // Light: pale greys; dark: close to the dark card, never light.
        for l in &bands {
            assert!(
                if dark { *l < 0.4 } else { *l > 0.7 },
                "dark={dark} {bands:?}"
            );
        }
    }
}

// ── #208: stacked marks under ::FACET ────────────────────────────────────
/// Cost per day by component, faceted by plan (two panels side by side).
fn stacked_facets(kind: Kind, flip: bool) -> Vec<Column> {
    let mut cols = vec![
        Column::new(
            "day",
            Role::X,
            strs(&["D1", "D1", "D2", "D2", "D1", "D1", "D2", "D2"]),
        ),
        Column::new(
            "part",
            Role::Category,
            strs(&["a", "b", "a", "b", "a", "b", "a", "b"]),
        ),
        Column::new(
            "cost",
            Role::Value(kind),
            nums(&[3.0, 5.0, 7.0, 2.0, 4.0, 1.0, 2.0, 6.0]),
        ),
        Column::new(
            "plan",
            Role::Facet,
            strs(&["P", "P", "P", "P", "Q", "Q", "Q", "Q"]),
        ),
        Column::new("n", Role::FacetCols, nums(&[2.0])),
    ];
    if flip {
        cols.push(Column::new("f", Role::Flip, nums(&[1.0])));
    }
    cols
}
/// `(x, y, width, height)` of every data `<rect>` (one per stacked segment).
fn segments(svg: &str) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<rect ") {
        let tag = &rest[i..i + rest[i..].find('>').unwrap()];
        if tag.contains("data-series=\"") {
            let attr = |a: &str| -> f64 {
                let k = tag.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap()
            };
            out.push([attr("x"), attr("y"), attr("width"), attr("height")]);
        }
        rest = &rest[i + 5..];
    }
    out
}

#[test]
fn stacked_bars_start_at_zero_in_every_facet_panel() {
    for kind in [Kind::BarStacked, Kind::BarStackedPercent] {
        let s = svg(stacked_facets(kind, false));
        let segs = segments(&s);
        assert_eq!(segs.len(), 8, "{kind:?}: one rect per segment");
        // Bars (one per panel × day) keyed by their left edge; each bar's
        // lowest segment sits on the shared baseline.
        let baseline = segs.iter().map(|r| r[1] + r[3]).fold(f64::MIN, f64::max);
        let mut lefts: Vec<f64> = segs.iter().map(|r| r[0]).collect();
        lefts.sort_by(f64::total_cmp);
        lefts.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        assert_eq!(lefts.len(), 4, "{kind:?}: 2 panels × 2 days");
        for l in lefts {
            let bottom = segs
                .iter()
                .filter(|r| (r[0] - l).abs() < 0.01)
                .map(|r| r[1] + r[3])
                .fold(f64::MIN, f64::max);
            assert!(
                (bottom - baseline).abs() < 0.05,
                "{kind:?}: bar at x={l} floats ({bottom} vs {baseline})"
            );
        }
    }
    // Plain stacks: the y axis ends near the largest panel total (9), not at
    // the pooled one (8 + 5 = 13).
    let s = svg(stacked_facets(Kind::BarStacked, false));
    assert!(
        !s.contains(">12</text>") && !s.contains(">16</text>"),
        "pooled y range"
    );
}

#[test]
fn horizontal_stacked_bars_start_at_zero_in_every_facet_panel() {
    let mut segs = segments(&svg(stacked_facets(Kind::BarStacked, true)));
    assert_eq!(segs.len(), 8);
    // ::FLIP: a bar is a row of touching segments; its left end is 0, i.e.
    // its panel's left edge — so there are exactly 2 distinct left ends.
    segs.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
    let mut starts: Vec<f64> = Vec::new();
    for (k, r) in segs.iter().enumerate() {
        let joined = k > 0 && {
            let p = segs[k - 1];
            (p[1] - r[1]).abs() < 0.05 && (p[0] + p[2] - r[0]).abs() < 0.05
        };
        if !joined {
            starts.push(r[0]);
        }
    }
    assert_eq!(starts.len(), 4, "2 panels × 2 days: {starts:?}");
    starts.sort_by(f64::total_cmp);
    starts.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    assert_eq!(
        starts.len(),
        2,
        "every bar starts at its panel's 0: {starts:?}"
    );
}

#[test]
fn stacked_areas_start_at_zero_in_every_facet_panel() {
    let s = svg(stacked_facets(Kind::AreaStacked, false));
    // Each band is a polygon; the lowest band of each panel closes on the
    // shared baseline (the largest y of all polygon points).
    let polys: Vec<Vec<(f64, f64)>> = s
        .match_indices("<polygon points=\"")
        .map(|(i, m)| {
            let rest = &s[i + m.len()..];
            rest[..rest.find('"').unwrap()]
                .split_whitespace()
                .map(|p| {
                    let (x, y) = p.split_once(',').unwrap();
                    (x.parse().unwrap(), y.parse().unwrap())
                })
                .collect()
        })
        .collect();
    assert_eq!(polys.len(), 4, "2 panels × 2 bands");
    let baseline = polys.iter().flatten().map(|p| p.1).fold(f64::MIN, f64::max);
    let on_baseline = polys
        .iter()
        .filter(|ps| ps.iter().filter(|p| (p.1 - baseline).abs() < 0.05).count() >= 2)
        .count();
    assert_eq!(on_baseline, 2, "one band per panel sits on 0");
}

#[test]
fn event_labels_over_stacked_facets_sit_above_the_panel_totals() {
    // An ::XLINE_LABEL sits just above the tallest stack of any one panel
    // (9), not above the pooled stacks of all panels (13).
    let mut cols = stacked_facets(Kind::BarStacked, false);
    cols[0] = Column::new(
        "day",
        Role::X,
        nums(&[1.0, 1.0, 2.0, 2.0, 1.0, 1.0, 2.0, 2.0]),
    );
    cols.push(Column::new("e", Role::VLine, nums(&[1.5; 8])));
    cols.push(Column::new("el", Role::VLineLabel, strs(&["go-live"; 8])));
    let s = svg(cols);
    assert!(s.contains("go-live"), "label drawn");
    let ticks: Vec<f64> = s
        .match_indices("</text>")
        .filter_map(|(i, _)| s[..i].rsplit('>').next()?.parse().ok())
        .collect();
    let top = ticks.iter().copied().fold(f64::MIN, f64::max);
    assert!(
        top < 12.0,
        "y axis stretched to the pooled stacks: {ticks:?}"
    );
}

// ── #218 / #219: values and data labels on stacked marks ─────────────────
/// `(data-value, data-fvalue)` of every data `<rect>`, in drawing order.
fn hover_values(svg: &str) -> Vec<(f64, String)> {
    svg.split("<rect ")
        .skip(1)
        .map(|t| &t[..t.find('>').unwrap()])
        .filter(|t| t.contains("data-value=\""))
        .map(|t| {
            let attr = |a: &str| {
                let k = t.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                t[k..k + t[k..].find('"').unwrap()].to_string()
            };
            (attr("data-value").parse().unwrap(), attr("data-fvalue"))
        })
        .collect()
}
/// `(x, y, text)` of every data label (drawn at the ::DATALABELS size, 11).
fn data_labels(svg: &str) -> Vec<(f64, f64, String)> {
    svg.split("<text")
        .skip(1)
        .filter(|t| t.contains("font-size=\"11.00\""))
        .map(|t| {
            let attr = |a: &str| -> f64 {
                let k = t.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                t[k..k + t[k..].find('"').unwrap()].parse().unwrap()
            };
            let text = t[t.find('>').unwrap() + 1..t.find("</text>").unwrap()].to_string();
            (attr("x"), attr("y"), text)
        })
        .collect()
}
fn with_labels(mut cols: Vec<Column>) -> Vec<Column> {
    cols.push(Column::new("l", Role::DataLabels, nums(&[11.0])));
    cols
}

#[test]
fn percent_stacked_hover_shows_each_segments_share() {
    // Shares per panel and day: P = 3/8, 5/8, 7/9, 2/9; Q = 4/5, 1/5, 2/8, 6/8.
    let want = [0.375, 0.625, 7.0 / 9.0, 2.0 / 9.0, 0.8, 0.2, 0.25, 0.75];
    for flip in [false, true] {
        let got = hover_values(&svg(stacked_facets(Kind::BarStackedPercent, flip)));
        assert_eq!(got.len(), 8, "flip={flip}");
        for ((v, fv), w) in got.iter().zip(want) {
            assert!((v - w).abs() < 1e-9, "flip={flip}: data-value {v} vs {w}");
            assert!(fv.ends_with('%'), "flip={flip}: {fv}");
            let pct: f64 = fv.trim_end_matches('%').parse().unwrap();
            assert!((pct - w * 100.0).abs() < 0.51, "flip={flip}: {fv} vs {w}");
        }
    }
    // Values that are fractions already are still divided by their stack.
    let s = svg(vec![
        Column::new("d", Role::X, strs(&["D1", "D1"])),
        Column::new("c", Role::Category, strs(&["a", "b"])),
        Column::new("v", Role::Value(Kind::BarStackedPercent), nums(&[0.3, 0.2])),
    ]);
    let got: Vec<String> = hover_values(&s).into_iter().map(|(_, f)| f).collect();
    assert_eq!(got, ["60%", "40%"]);
}

#[test]
fn stacked_data_labels_sit_in_the_middle_of_their_segment() {
    for kind in [Kind::BarStacked, Kind::BarStackedPercent] {
        for flip in [false, true] {
            let s = svg(with_labels(stacked_facets(kind, flip)));
            let (segs, labels) = (segments(&s), data_labels(&s));
            assert_eq!(labels.len(), 8, "{kind:?} flip={flip}: {labels:?}");
            for r in &segs {
                let (cx, cy) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
                assert!(
                    labels
                        .iter()
                        .any(|l| (l.0 - cx).abs() < 0.6 && (l.1 - cy).abs() < 0.6),
                    "{kind:?} flip={flip}: no label at the middle of {r:?}: {labels:?}"
                );
            }
        }
    }
    // Percent stacks: the labels are the shares, and the y axis stays 0–100 %.
    let s = svg(with_labels(stacked_facets(Kind::BarStackedPercent, false)));
    let texts: Vec<String> = data_labels(&s).into_iter().map(|l| l.2).collect();
    assert_eq!(
        texts,
        ["37.5%", "62.5%", "77.8%", "22.2%", "80%", "20%", "25%", "75%"]
    );
    assert!(!s.contains(">200%</text>"), "y axis trained on raw values");
}

#[test]
fn stacked_area_data_labels_sit_in_the_middle_of_their_band() {
    // The same stacks as bars on the same y scale: an area's labels sit at
    // the heights of the bar segments' middles.
    let mut area: Vec<f64> =
        data_labels(&svg(with_labels(stacked_facets(Kind::AreaStacked, false))))
            .into_iter()
            .map(|l| l.1)
            .collect();
    let mut mids: Vec<f64> = segments(&svg(with_labels(stacked_facets(Kind::BarStacked, false))))
        .into_iter()
        .map(|r| r[1] + r[3] / 2.0)
        .collect();
    area.sort_by(f64::total_cmp);
    mids.sort_by(f64::total_cmp);
    assert_eq!(area.len(), 8);
    for (a, m) in area.iter().zip(&mids) {
        assert!((a - m).abs() < 0.6, "{area:?} vs {mids:?}");
    }
}

// ── #175: a top legend wraps onto rows inside the chart ───────────────────
/// `n` cartons stacked into three containers (the anofox-optimize packing
/// view), rendered at `w`×`h`.
fn cartons(kind: Kind, n: usize, w: u32, h: u32) -> anofox_visualization::Rendered {
    use anofox_visualization::{render_with_warnings, RenderOptions};
    let (mut x, mut c, mut y) = (Vec::new(), Vec::new(), Vec::new());
    for i in 1..=n {
        x.push(Value::Str(format!("container {}", i % 3 + 1)));
        c.push(Value::Str(format!("carton {i:02}")));
        y.push(Value::Float((1 + i % 4) as f64));
    }
    let mut cols = vec![
        Column::new("item", Role::Category, c),
        Column::new("size", Role::Value(kind), y),
    ];
    if kind != Kind::Pie {
        cols.insert(0, Column::new("bin", Role::X, x));
    }
    render_with_warnings(&cols, w, h, &RenderOptions::default()).expect("renders")
}
/// A number attribute of a start tag.
fn num_attr(tag: &str, a: &str) -> Option<f64> {
    let k = tag.find(&format!(" {a}=\""))? + a.len() + 3;
    tag[k..k + tag[k..].find('"')?].parse().ok()
}
/// The panel rect `[x, y, w, h]` (`data-plot`).
fn panel(svg: &str) -> [f64; 4] {
    let k = svg.find("data-plot=\"").unwrap() + 11;
    let v: Vec<f64> = svg[k..k + svg[k..].find('"').unwrap()]
        .split(' ')
        .map(|s| s.parse().unwrap())
        .collect();
    [v[0], v[1], v[2], v[3]]
}
/// The legend labels above the panel as `(x0, x1, y, text)`: from the key's
/// left edge (16 px before the label) to the label's estimated end.
fn top_legend(svg: &str) -> Vec<(f64, f64, f64, String)> {
    let top = panel(svg)[1];
    svg.split("<text ")
        .skip(1)
        .filter_map(|t| {
            let end = t.find('>')?;
            let tag = format!(" {}", &t[..end]);
            let text = t[end + 1..t.find("</text>")?].to_string();
            let (x, y, size) = (
                num_attr(&tag, "x")?,
                num_attr(&tag, "y")?,
                num_attr(&tag, "font-size")?,
            );
            let legend = text.starts_with("carton ") || text.starts_with('+');
            (legend && y < top).then(|| {
                let w = ggplot_rs::render::text::text_width(&text, size);
                (x - 16.0, x + w, y, text)
            })
        })
        .collect()
}

#[test]
fn top_legend_wraps_inside_the_chart() {
    for n in [1, 3, 12, 30] {
        let r = cartons(Kind::BarStacked, n, 640, 400);
        let l = top_legend(&r.svg);
        assert_eq!(l.len(), n, "{n} cartons: every entry shown");
        assert!(r.warnings.is_empty(), "{n} cartons: {:?}", r.warnings);
        for (x0, x1, _, t) in &l {
            assert!(*x0 >= 0.0 && *x1 <= 640.0, "{n} cartons: {t} at {x0}..{x1}");
        }
        for (i, a) in l.iter().enumerate() {
            for b in &l[i + 1..] {
                let apart = (a.2 - b.2).abs() >= 18.0 || a.1 <= b.0 || b.1 <= a.0;
                assert!(apart, "{n} cartons: {} overlaps {}", a.3, b.3);
            }
        }
        let rows = {
            let mut ys: Vec<i64> = l.iter().map(|e| e.2.round() as i64).collect();
            ys.dedup();
            ys.len()
        };
        let [_, top, _, _] = panel(&r.svg);
        let bottom = l.iter().map(|e| e.2).fold(0.0, f64::max) + 6.0;
        assert!(
            bottom < top,
            "{n} cartons: legend ends at {bottom}, panel starts at {top}"
        );
        match n {
            1 | 3 => {
                assert_eq!(rows, 1, "{n} cartons fit on one line");
                assert_eq!(
                    top, 47.5,
                    "{n} cartons: a one-line legend's band is unchanged"
                );
            }
            // three rows since the legend text grew to 11.5 px (#1246)
            12 => assert_eq!(rows, 3, "12 cartons: three rows"),
            _ => assert!(rows >= 4, "30 cartons: {rows} rows"),
        }
    }
}

#[test]
fn legend_wraps_on_line_and_pie_charts() {
    for kind in [Kind::Line, Kind::Pie] {
        let r = cartons(kind, 12, 640, 400);
        let l = top_legend(&r.svg);
        assert_eq!(l.len(), 12, "{kind:?}");
        assert!(
            l.iter().all(|e| e.0 >= 0.0 && e.1 <= 640.0),
            "{kind:?}: {l:?}"
        );
        let bottom = l.iter().map(|e| e.2).fold(0.0, f64::max) + 6.0;
        assert!(bottom < panel(&r.svg)[1], "{kind:?}: legend over the panel");
    }
}

#[test]
fn a_legend_too_long_for_the_chart_ends_in_n_more_and_warns() {
    let r = cartons(Kind::BarStacked, 30, 320, 300);
    let l = top_legend(&r.svg);
    let more = l.last().expect("a legend");
    assert!(
        more.3.starts_with('+') && more.3.ends_with(" more"),
        "{more:?}"
    );
    let hidden: usize = more.3[1..more.3.len() - 5].parse().unwrap();
    assert_eq!(l.len() - 1 + hidden, 30, "shown + hidden = all cartons");
    assert!(l.iter().all(|e| e.0 >= 0.0 && e.1 <= 320.0), "{l:?}");
    assert!(
        r.warnings.iter().any(|w| w.starts_with("legend:")),
        "{:?}",
        r.warnings
    );
    assert!(
        r.svg.contains("data-warnings="),
        "the warning reaches the SVG root"
    );
    let bottom = l.iter().map(|e| e.2).fold(0.0, f64::max) + 6.0;
    assert!(bottom < panel(&r.svg)[1], "legend over the panel");
}

#[test]
fn stacked_data_labels_stay_centred_under_a_wrapped_legend() {
    // #218/#219's centred stacked labels and #175's legend wrap touch the
    // same chart from different passes (the label layer is built with the
    // chart; the legend is wrapped on the finished SVG, which redraws the
    // chart with a taller legend band reserved). Check the two combine: with
    // 12 cartons (two legend rows) every stacked label still sits in the
    // middle of its own segment.
    use anofox_visualization::{render_with_warnings, RenderOptions};
    let n = 12;
    let (mut x, mut c, mut y) = (Vec::new(), Vec::new(), Vec::new());
    for i in 1..=n {
        x.push(Value::Str(format!("container {}", i % 3 + 1)));
        c.push(Value::Str(format!("carton {i:02}")));
        y.push(Value::Float((1 + i % 4) as f64));
    }
    let cols = with_labels(vec![
        Column::new("bin", Role::X, x),
        Column::new("item", Role::Category, c),
        Column::new("size", Role::Value(Kind::BarStacked), y),
    ]);
    let r = render_with_warnings(&cols, 640, 400, &RenderOptions::default()).expect("renders");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);

    let l = top_legend(&r.svg);
    assert_eq!(l.len(), n, "every carton shown in the legend");
    let [_, top, _, _] = panel(&r.svg);
    assert!(
        top > 47.5,
        "12 cartons need a second legend row: panel top is {top}"
    );

    let (segs, labels) = (segments(&r.svg), data_labels(&r.svg));
    assert_eq!(labels.len(), n, "{labels:?}");
    for seg in &segs {
        let (cx, cy) = (seg[0] + seg[2] / 2.0, seg[1] + seg[3] / 2.0);
        assert!(
            labels
                .iter()
                .any(|lbl| (lbl.0 - cx).abs() < 0.6 && (lbl.1 - cy).abs() < 0.6),
            "no label centred on segment {seg:?}: {labels:?}"
        );
    }
}

/// #340 D: ±Infinity/NaN on a discrete x used to all fold into the same
/// blank level as a missing (`Na`) category (they share `""`); each keeps
/// its own visible `∞` / `−∞` / `NaN` level now, same as `value_str`'s
/// `#319` fix already kept them off the raw `inf`/`NaN` text.
#[test]
fn non_finite_x_levels_are_shown_not_merged_with_blank() {
    let cols = vec![
        Column::new(
            "x",
            Role::X,
            vec![
                Value::Str("a".to_string()),
                Value::Float(f64::INFINITY),
                Value::Float(f64::NEG_INFINITY),
                Value::Float(f64::NAN),
                Value::Na,
            ],
        ),
        Column::new(
            "n",
            Role::Value(Kind::Bar),
            nums(&[1.0, 2.0, 3.0, 4.0, 5.0]),
        ),
    ];
    let s = svg(cols);
    assert!(s.contains("data-x=\"a\""), "{s}");
    assert!(
        s.contains("data-x=\"\u{221E}\""),
        "missing +Infinity level: {s}"
    );
    assert!(
        s.contains("data-x=\"\u{2212}\u{221E}\""),
        "missing -Infinity level: {s}"
    );
    assert!(s.contains("data-x=\"NaN\""), "missing NaN level: {s}");
    // Five distinct bars: "a", "∞", "−∞", "NaN" and the blank `Na` level —
    // none of the four non-"a" levels collapsed into one.
    assert_eq!(s.matches("data-geom=\"col\"").count(), 5, "{s}");
}

// ── #423: HISTOGRAM/QQ honour CATEGORY/FACET ────────────────────────────────

/// Pixel widths of every `::HISTOGRAM` bar (no `data-series`, unlike `bars`).
fn histogram_bar_widths(svg: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<rect ") {
        let end = i + rest[i..].find('>').unwrap();
        let tag = &rest[i..end];
        if tag.contains("data-geom=\"histogram\"") {
            let k = tag.find(" width=\"").unwrap() + 8;
            out.push(tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap());
        }
        rest = &rest[end + 1..];
    }
    out
}

#[test]
fn histogram_facet_draws_one_strip_per_group_with_shared_bins() {
    let n = 40;
    let v: Vec<f64> = (0..n).map(|i| (i % 10) as f64).collect();
    let g: Vec<&str> = (0..n)
        .map(|i| if i < n / 2 { "reference" } else { "current" })
        .collect();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::Histogram), nums(&v)),
        Column::new("g", Role::Facet, strs(&g)),
    ]);
    for strip in ["reference", "current"] {
        assert!(
            s.contains(&format!(">{strip}</text>")),
            "{strip} strip: {s}"
        );
    }
    // Every bar's xmin/xmax is on the same shared grid, in both panels: the
    // set of bar widths (xmax - xmin, in px) collapses to a single value.
    let widths: std::collections::BTreeSet<i64> = histogram_bar_widths(&s)
        .into_iter()
        .map(|w| (w * 100.0).round() as i64)
        .collect();
    assert_eq!(widths.len(), 1, "every bar the same width: {s}");
}

#[test]
fn histogram_hist_norm_share_sums_to_one_per_facet_panel() {
    let n = 30;
    // Unequal group sizes: 10 "reference" rows, 20 "current" rows.
    let v: Vec<f64> = (0..n).map(|i| (i % 10) as f64).collect();
    let g: Vec<&str> = (0..n)
        .map(|i| if i < 10 { "reference" } else { "current" })
        .collect();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::Histogram), nums(&v)),
        Column::new("g", Role::Facet, strs(&g)),
        Column::new("norm", Role::HistNorm, strs(&["share"])),
    ]);
    assert!(s.contains("Share"), "y axis labelled Share: {s}");
}

#[test]
fn histogram_hist_bins_sets_an_explicit_bin_count() {
    let v: Vec<f64> = (0..100).map(|i| (i % 50) as f64).collect();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::Histogram), nums(&v)),
        Column::new("b", Role::HistBins, strs(&["5"])),
    ]);
    // 5 bins: at most 5 bars (some may be empty / dropped).
    assert!(
        s.matches("data-geom=\"histogram\"").count() <= 5,
        "at most 5 bins: {s}"
    );
}

#[test]
fn histogram_without_new_roles_is_unchanged() {
    // No ::FACET / ::HIST_BINS / ::HIST_NORM: the original single-series
    // GeomHistogram/StatBin path, byte-for-byte (verified separately against
    // origin/master in review) — this just pins the shape stays a plain
    // single-panel histogram.
    let v: Vec<f64> = (0..60).map(|i| (i % 13) as f64).collect();
    let s = svg(vec![Column::new(
        "v",
        Role::Value(Kind::Histogram),
        nums(&v),
    )]);
    assert!(s.matches("data-geom=\"histogram\"").count() > 1, "{s}");
    assert!(!s.contains("Share"));
}

// ── #1127: ::HISTOGRAM takes the chart modifiers on its count axis ─────────

/// Pixel heights of every `::HISTOGRAM` bar.
fn histogram_bar_heights(svg: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut rest = svg;
    while let Some(i) = rest.find("<rect ") {
        let end = i + rest[i..].find('>').unwrap();
        let tag = &rest[i..end];
        if tag.contains("data-geom=\"histogram\"") {
            let k = tag.find(" height=\"").unwrap() + 9;
            out.push(tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap());
        }
        rest = &rest[end + 1..];
    }
    out
}

fn distinct_px(v: Vec<f64>) -> usize {
    v.into_iter()
        .map(|w| (w * 100.0).round() as i64)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

/// 13 rows at 1, 29 at 9, 4 at 6 — bins `0,5,10` count 13 and 33.
fn hist_values() -> Vec<f64> {
    let mut v = vec![1.0; 13];
    v.extend(vec![9.0; 29]);
    v.extend(vec![6.0; 4]);
    v
}

#[test]
fn a_sparse_label_names_its_points_on_a_scatter() {
    // 11-11 bench (rel-label-outliers): `CASE WHEN rnk <= 5 THEN name END
    // ::LABEL` drew the names only into the tooltip
    let xs: Vec<f64> = (0..40).map(f64::from).collect();
    let ys: Vec<f64> = (0..40).map(|i| f64::from(i * 7 % 13)).collect();
    let names = |every: bool| -> Vec<Value> {
        (0..40)
            .map(|i| {
                if every || i < 3 {
                    Value::Str(format!("Point {i}"))
                } else {
                    Value::Na
                }
            })
            .collect()
    };
    let chart = |every: bool| {
        svg(vec![
            Column::new("x", Role::X, nums(&xs)),
            Column::new("y", Role::Value(Kind::Point), nums(&ys)),
            Column::new("l", Role::Label, names(every)),
        ])
    };
    let sparse = chart(false);
    for i in 0..3 {
        assert!(sparse.contains(&format!(">Point {i}<")), "{sparse}");
    }
    // a label on every row stays the tooltip's heading
    let every = chart(true);
    assert!(!every.contains(">Point 0<"), "{every}");
    assert!(every.contains("data-label=\"Point 0\""));
}

#[test]
fn each_xline_label_names_its_own_xline() {
    // 11-11 bench (dist-mean-median): a mean and a median ::XLINE, each with
    // its ::XLINE_LABEL — the second label was never read
    let v: Vec<f64> = (0..200).map(|i| f64::from(i % 50)).collect();
    let n = v.len();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::Histogram), nums(&v)),
        Column::new("m", Role::VLine, nums(&vec![2.0; n])),
        Column::new("ml", Role::VLineLabel, strs(&vec!["Median"; n])),
        Column::new("a", Role::VLine, nums(&vec![40.0; n])),
        Column::new("al", Role::VLineLabel, strs(&vec!["Mean"; n])),
    ]);
    assert!(s.contains("Median<") && s.contains("Mean<"), "{s}");
    let xs: Vec<f64> = (0..20).map(f64::from).collect();
    let ys: Vec<f64> = (0..20).map(|i| f64::from(i % 7)).collect();
    let s = svg(vec![
        Column::new("x", Role::X, nums(&xs)),
        Column::new("y", Role::Value(Kind::Line), nums(&ys)),
        Column::new("m", Role::VLine, nums(&[2.0; 20])),
        Column::new("ml", Role::VLineLabel, strs(&["Start"; 20])),
        Column::new("a", Role::VLine, nums(&[16.0; 20])),
        Column::new("al", Role::VLineLabel, strs(&["Launch"; 20])),
    ]);
    assert!(s.contains("Start<") && s.contains("Launch<"), "{s}");
}

#[test]
fn histogram_flip_lies_on_its_side() {
    let v: Vec<f64> = (0..60).map(|i| ((i * i) % 17) as f64).collect();
    let hist = || Column::new("v", Role::Value(Kind::Histogram), nums(&v));
    let up = svg(vec![hist()]);
    let side = svg(vec![hist(), Column::new("f", Role::Flip, nums(&[1.0]))]);
    // upright: every bar one bin wide, of varying height; on its side the
    // other way round
    assert_eq!(distinct_px(histogram_bar_widths(&up)), 1, "{up}");
    assert!(distinct_px(histogram_bar_heights(&up)) > 1);
    assert_eq!(distinct_px(histogram_bar_heights(&side)), 1, "{side}");
    assert!(distinct_px(histogram_bar_widths(&side)) > 1, "{side}");
    // binned here (::HIST_BINS) too
    let side = svg(vec![
        hist(),
        Column::new("f", Role::Flip, nums(&[1.0])),
        Column::new("b", Role::HistBins, strs(&["5"])),
    ]);
    assert_eq!(distinct_px(histogram_bar_heights(&side)), 1, "{side}");
    // with ::FACET panels too (#1135: ggplot-rs 0.45.1 swaps each panel's
    // axes under coord_flip)
    let g: Vec<&str> = (0..60).map(|i| if i < 30 { "a" } else { "b" }).collect();
    let faceted = svg(vec![
        hist(),
        Column::new("f", Role::Flip, nums(&[1.0])),
        Column::new("g", Role::Facet, strs(&g)),
    ]);
    assert_eq!(distinct_px(histogram_bar_heights(&faceted)), 1, "{faceted}");
    assert!(distinct_px(histogram_bar_widths(&faceted)) > 1, "{faceted}");
}

#[test]
fn flipped_faceted_bars_put_categories_on_the_left() {
    // #1135 (ggplot-rs#491): under ::FLIP + ::FACET every panel's axes swap
    // with its bars — categories down the left, counts along the bottom
    let s = svg(vec![
        Column::new(
            "k",
            Role::X,
            strs(&["Retail", "Online", "Retail", "Online"]),
        ),
        Column::new("v", Role::Value(Kind::Bar), nums(&[60.0, 20.0, 40.0, 30.0])),
        Column::new(
            "g",
            Role::Facet,
            strs(&["North", "North", "South", "South"]),
        ),
        Column::new("f", Role::Flip, nums(&[1.0])),
    ]);
    let at = |label: &str| -> Vec<(f64, f64)> {
        s.split("<text")
            .skip(1)
            .filter(|t| t[t.find('>').unwrap() + 1..].starts_with(&format!("{label}<")))
            .map(|t| {
                let num = |k: &str| {
                    let i = t.find(&format!(" {k}=\"")).unwrap() + k.len() + 3;
                    t[i..i + t[i..].find('"').unwrap()].parse::<f64>().unwrap()
                };
                (num("x"), num("y"))
            })
            .collect()
    };
    let (retail, online) = (at("Retail"), at("Online"));
    // one column of category labels (the first panel's), stacked
    assert_eq!(retail.len(), 1, "{s}");
    assert!(
        (retail[0].0 - online[0].0).abs() < 0.5,
        "{retail:?} {online:?}"
    );
    assert!(
        (retail[0].1 - online[0].1).abs() > 10.0,
        "{retail:?} {online:?}"
    );
    // a count axis under each panel
    assert_eq!(at("0").len(), 2, "{s}");
}

#[test]
fn histogram_yformat_and_yscale_set_the_count_axis() {
    let v: Vec<f64> = (0..400).map(|i| ((i % 37) * (i % 11)) as f64).collect();
    let hist = || Column::new("v", Role::Value(Kind::Histogram), nums(&v));
    let plain = svg(vec![hist()]);
    let money = svg(vec![hist(), Column::new("f", Role::YFormat, strs(&["€"]))]);
    assert!(!plain.contains('€'));
    assert!(money.contains('€'), "{money}");
    for bins in [None, Some("10")] {
        let mut cols = vec![hist(), Column::new("s", Role::YScale, strs(&["log10"]))];
        if let Some(b) = bins {
            cols.push(Column::new("b", Role::HistBins, strs(&[b])));
        }
        let log = svg(cols);
        assert_ne!(plain, log);
        // the ticks are counts (≤ 400 rows), not 10^count
        let ticks: Vec<f64> = log
            .split("</text>")
            .filter_map(|t| t.rsplit('>').next()?.replace(',', "").parse::<f64>().ok())
            .collect();
        assert!(ticks.contains(&10.0), "{bins:?}: {ticks:?}");
        assert!(ticks.iter().all(|t| *t <= 1e4), "{bins:?}: {ticks:?}");
    }
}

#[test]
fn histogram_datalabels_put_each_bins_count_on_it() {
    let hist = || Column::new("v", Role::Value(Kind::Histogram), nums(&hist_values()));
    let edges = || Column::new("b", Role::HistBins, strs(&["0,5,10"]));
    let plain = svg(vec![hist(), edges()]);
    assert!(!plain.contains(">33</text>"));
    for flip in [false, true] {
        let mut cols = vec![
            hist(),
            edges(),
            Column::new("d", Role::DataLabels, nums(&[1.0])),
        ];
        if flip {
            cols.push(Column::new("f", Role::Flip, nums(&[1.0])));
        }
        let s = svg(cols);
        assert!(s.contains(">13</text>"), "flip {flip}: {s}");
        assert!(s.contains(">33</text>"), "flip {flip}: {s}");
    }
    // without ::HIST_BINS too, and a share in percent
    let s = svg(vec![
        hist(),
        edges(),
        Column::new("n", Role::HistNorm, strs(&["share"])),
        Column::new("d", Role::DataLabels, strs(&["inside"])),
    ]);
    assert!(s.contains("%</text>"), "{s}");
    let s = svg(vec![
        hist(),
        Column::new("d", Role::DataLabels, nums(&[1.0])),
    ]);
    assert!(s.contains(">13</text>"), "{s}");
}

#[test]
fn histogram_draws_ablines() {
    let hist = || Column::new("v", Role::Value(Kind::Histogram), nums(&hist_values()));
    assert!(!svg(vec![hist()]).contains("data-geom=\"abline\""));
    let s = svg(vec![hist(), Column::new("a", Role::AbLine, strs(&["2,1"]))]);
    assert!(s.contains("data-geom=\"abline\""), "{s}");
    assert!(render(
        &[hist(), Column::new("a", Role::AbLine, strs(&["nope"]))],
        480,
        320
    )
    .is_err());
}

#[test]
fn qq_category_draws_one_series_per_group_with_its_own_line_and_band() {
    let n = 60;
    let y: Vec<f64> = (0..n)
        .map(|i| ((i as f64) * 0.37).sin() * 2.0 + if i < n / 2 { 0.0 } else { 10.0 })
        .collect();
    let g: Vec<&str> = (0..n)
        .map(|i| if i < n / 2 { "reference" } else { "current" })
        .collect();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::QQ), nums(&y)),
        Column::new("g", Role::Category, strs(&g)),
    ]);
    // One envelope + one dashed reference line per group.
    assert_eq!(s.matches("<polygon ").count(), 2, "one band per group: {s}");
    // the plotted points (the legend's point keys carry no mark class)
    let points = s
        .split("<circle ")
        .skip(1)
        .filter(|t| t[..t.find('>').unwrap()].contains("gg-mark"))
        .count();
    assert_eq!(points, n);
    // A legend names both groups.
    assert!(s.contains(">reference<") && s.contains(">current<"), "{s}");
}

#[test]
fn qq_facet_draws_one_panel_per_group() {
    let n = 60;
    let y: Vec<f64> = (0..n).map(|i| ((i as f64) * 0.37).sin() * 2.0).collect();
    let g: Vec<&str> = (0..n)
        .map(|i| if i < n / 2 { "reference" } else { "current" })
        .collect();
    let s = svg(vec![
        Column::new("v", Role::Value(Kind::QQ), nums(&y)),
        Column::new("g", Role::Facet, strs(&g)),
    ]);
    for strip in ["reference", "current"] {
        assert!(
            s.contains(&format!(">{strip}</text>")),
            "{strip} strip: {s}"
        );
    }
}

#[test]
fn qq_without_category_or_facet_is_unchanged() {
    let y: Vec<f64> = (0..30).map(|i| ((i as f64) * 0.37).sin() * 2.0).collect();
    let s = svg(vec![Column::new("r", Role::Value(Kind::QQ), nums(&y))]);
    assert_eq!(s.matches("<polygon ").count(), 1, "one envelope: {s}");
    assert_eq!(s.matches("<circle ").count(), 30);
}

// ── #424: HEATMAP honours FACET; IDENTITY/REFLINE warn instead of silently
// dropping ──────────────────────────────────────────────────────────────────

#[test]
fn heatmap_facet_draws_one_grid_per_group() {
    let cols = vec![
        Column::new(
            "x",
            Role::X,
            strs(&["0", "0", "1", "1", "0", "0", "1", "1"]),
        ),
        Column::new(
            "y",
            Role::Y,
            strs(&["0", "1", "0", "1", "0", "1", "0", "1"]),
        ),
        Column::new(
            "v",
            Role::Value(Kind::Heatmap),
            nums(&[50.0, 5.0, 7.0, 40.0, 45.0, 12.0, 15.0, 30.0]),
        ),
        Column::new(
            "p",
            Role::Facet,
            strs(&["ref", "ref", "ref", "ref", "cur", "cur", "cur", "cur"]),
        ),
        Column::new("l", Role::DataLabels, strs(&[""])),
    ];
    let s = svg(cols);
    for strip in ["ref", "cur"] {
        assert!(
            s.contains(&format!(">{strip}</text>")),
            "{strip} strip: {s}"
        );
    }
    // 8 tiles total, one per row — no two sharing the exact same (x, y) pixel
    // rect (the pre-#424 bug: both panels' tiles drawn on top of each
    // other).
    let mut rects: Vec<(String, String)> = Vec::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("<rect ") {
        let end = i + rest[i..].find('>').unwrap();
        let tag = &rest[i..end];
        if tag.contains("data-geom=\"tile\"") {
            let attr = |a: &str| -> String {
                let k = tag.find(&format!(" {a}=\"")).unwrap() + a.len() + 3;
                tag[k..k + tag[k..].find('"').unwrap()].to_string()
            };
            rects.push((attr("x"), attr("y")));
        }
        rest = &rest[end + 1..];
    }
    assert_eq!(rects.len(), 8, "{s}");
    let unique: std::collections::BTreeSet<_> = rects.iter().cloned().collect();
    assert_eq!(unique.len(), 8, "no two tiles share a position: {rects:?}");
    // 8 data labels too, each legible (one per cell, same split).
    assert_eq!(s.matches("data-geom=\"text\"").count(), 8, "{s}");
}

#[test]
fn heatmap_identity_and_refline_are_dropped_same_as_before_424() {
    // #424 chose to warn (lint::heatmap_line_diags) rather than draw a line
    // over a discrete tile grid — the render output itself is unchanged
    // (::IDENTITY/::REFLINE still don't appear in the SVG).
    let cols = vec![
        Column::new("x", Role::X, strs(&["a", "b"])),
        Column::new("y", Role::Y, strs(&["p", "q"])),
        Column::new("v", Role::Value(Kind::Heatmap), nums(&[1.0, 2.0])),
        Column::new("i", Role::Identity, nums(&[1.0])),
        Column::new("r", Role::RefLine, nums(&[1.5])),
    ];
    let s = svg(cols);
    assert!(!s.contains("data-geom=\"identity\""), "{s}");
    assert_eq!(
        s.matches("data-geom=\"tile\"").count(),
        2,
        "just the 2 tiles: {s}"
    );
}

// ── #426: ::HEXBIN on a planar ::SCATTER ────────────────────────────────
/// A quasi-uniform spread of `n` points over roughly [0, 97) × [0, 83) —
/// enough points, spread widely enough, that a hexbin lattice reliably
/// collapses them into fewer cells than points, and a finer lattice
/// reliably yields more (non-aliasing) cells than a coarser one.
fn hexbin_scatter_cols(n: usize, hexbin: &str) -> Vec<Column> {
    let xs: Vec<f64> = (0..n).map(|i| (i as f64 * 0.37) % 97.0).collect();
    let ys: Vec<f64> = (0..n).map(|i| (i as f64 * 0.53) % 83.0).collect();
    vec![
        Column::new("x", Role::X, nums(&xs)),
        Column::new("y", Role::Value(Kind::Point), nums(&ys)),
        Column::new("h", Role::Hexbin, strs(&[hexbin])),
    ]
}

#[test]
fn hexbin_on_a_scatter_bins_points_into_hexagons_not_circles() {
    let s = svg(hexbin_scatter_cols(400, "auto"));
    assert!(
        !s.contains("<circle"),
        "::HEXBIN should bin the points, not draw each one: {s}"
    );
    let hexes = polygons(&s);
    assert!(!hexes.is_empty(), "no hexagons drawn: {s}");
    assert!(
        hexes.len() < 400,
        "{} hexagons for 400 points — not binned",
        hexes.len()
    );
}

#[test]
fn hexbin_number_sets_the_bin_count_across_each_axis() {
    let coarse = polygons(&svg(hexbin_scatter_cols(400, "6"))).len();
    let fine = polygons(&svg(hexbin_scatter_cols(400, "30"))).len();
    assert!(
        fine > coarse,
        "30 bins ({fine} cells) should give more cells than 6 bins ({coarse} cells)"
    );
}

#[test]
fn hexbin_scatter_keeps_identity_and_abline_on_top() {
    let mut cols = hexbin_scatter_cols(400, "auto");
    cols.push(Column::new("i", Role::Identity, nums(&[1.0])));
    cols.push(Column::new("a", Role::AbLine, strs(&["0.5,2"])));
    let s = svg(cols);
    // `::HEXBIN`'s own fill legend draws its colourbar border/ticks as
    // plain polylines too (in the grid colour, but not quite — filter on
    // the abline/identity geom tag instead of `polylines`'s generic
    // grid-colour exclusion).
    let lines: Vec<&str> = s
        .split("<polyline ")
        .skip(1)
        .map(|t| &t[..t.find('>').unwrap()])
        .filter(|t| t.contains("data-geom=\"abline\""))
        .collect();
    assert_eq!(lines.len(), 2, "identity + abline: {lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("stroke-dasharray")),
        "identity dashed: {lines:?}"
    );
    // Later layers draw later in the markup — on top: the last hexagon's
    // markup must end before the first abline/identity line starts.
    let last_hex = s.rfind("<polygon ").expect("hex cells");
    let first_line = s.find("data-geom=\"abline\"").expect("abline/identity");
    assert!(
        last_hex < first_line,
        "::IDENTITY/::ABLINE must draw on top of the hexagons"
    );
}

#[test]
fn hexbin_scatter_has_a_count_fill_legend_and_hexagons_carry_their_count() {
    // #449: the native ggplot-rs fill legend is back on (ggplot-rs 0.28,
    // sipemu/ggplot-rs#201 — a layer-only Fill mapping now reserves its own
    // panel margin, including with a second layer like `::IDENTITY`/
    // `::ABLINE`). Each hexagon still also carries its count as a
    // `data-value`/`data-fvalue` attribute and an "n = …" tooltip
    // (`GeomHex`'s own default), so the value is there on hover too.
    let s = svg(hexbin_scatter_cols(400, "auto"));
    assert!(s.contains(">count<"), "no 'count' legend title: {s}");
    assert!(s.contains("data-value=\""), "no per-hexagon count: {s}");
    assert!(s.contains("<title>n = "), "no count tooltip: {s}");
}

#[test]
fn hexbin_scatter_bad_size_is_an_error() {
    let e = render(&hexbin_scatter_cols(20, "huge"), 480, 320).unwrap_err();
    assert!(e.contains("::HEXBIN"), "{e}");
}

#[test]
fn hexbin_scatter_category_is_dropped_not_faceted_or_errored() {
    let mut cols = hexbin_scatter_cols(400, "auto");
    let cat: Vec<&str> = ["a", "b"].iter().cycle().take(400).copied().collect();
    cols.push(Column::new("cat", Role::Category, strs(&cat)));
    // One density for the whole panel — no error, no per-category facets.
    let s = svg(cols);
    assert!(!polygons(&s).is_empty(), "{s}");
}

// ── #533: a VARCHAR ::XAXIS that merely *looks* like ISO dates stays
// discrete on violin/box/strip plots, whatever the strings look like ─────
//
// `sql::coerce_for_role`'s `maybe_datetime` reinterprets an all-ISO-date
// VARCHAR column as `Value::DateTime` so a *line/bar* chart over daily dates
// gets a sensible continuous datetime axis — but a violin/box/strip
// (`::JITTER`/`::STRIP`) plot's x is never a continuous position: every row
// at the same x already groups into one body/box/column, the same as any
// other VARCHAR level (#444 made that true for heatmaps' VARCHAR axis).
// Before the fix, every row collapsed into a single body labelled with the
// first date; `cartesian`'s `group_by_day` now keeps a DateTime x grouped
// on these chart kinds too, formatted with the same date text a reference
// line uses (`xline_date_text`), not `value_str`'s raw epoch number.
#[test]
fn violin_box_strip_group_by_day_on_iso_date_strings() {
    let dates = [
        "2024-01-01",
        "2024-01-02",
        "2024-01-03",
        "2024-01-04",
        "2024-01-05",
    ];
    for kind in [Kind::Violin, Kind::Boxplot, Kind::Jitter] {
        let x: Vec<Value> = (0..100)
            .map(|i| Value::Str(dates[i % 5].to_string()))
            .collect();
        let y: Vec<f64> = (0..100)
            .map(|i| (i % 5) as f64 + (i as f64 * 0.013).sin())
            .collect();
        let s = svg(vec![
            Column::new("x", Role::X, x),
            Column::new("y", Role::Value(kind), nums(&y)),
        ]);
        let labels: Vec<String> = x_tick_labels(&s).into_iter().map(|l| l.text).collect();
        for d in dates {
            assert!(
                labels.iter().any(|l| l == d),
                "{kind:?}: missing the {d} tick (collapsed into one group?) — got {labels:?}\n{s}"
            );
        }
        assert_eq!(
            labels.len(),
            5,
            "{kind:?}: 5 distinct day groups expected, not merged into one — got {labels:?}\n{s}"
        );
    }
}

/// Same as above, but a real DATE/TIMESTAMP `::XAXIS` (`Value::DateTime`
/// straight from DuckDB, not a VARCHAR that happened to parse as one): still
/// grouped by distinct day on these chart kinds, not drawn as one body on a
/// continuous datetime scale.
#[test]
fn violin_groups_by_day_on_a_real_date_column() {
    const DAY: i64 = 86_400;
    const T0: i64 = 1_704_067_200; // 2024-01-01 UTC
    let x: Vec<Value> = (0..100)
        .map(|i| Value::DateTime(T0 + (i % 5) as i64 * DAY))
        .collect();
    let y: Vec<f64> = (0..100).map(|i| (i % 5) as f64).collect();
    let s = svg(vec![
        Column::new("x", Role::X, x),
        Column::new("y", Role::Value(Kind::Violin), nums(&y)),
    ]);
    assert_eq!(
        s.matches("data-geom=\"violin\"").count(),
        5,
        "5 distinct day groups, not merged into one violin — {s}"
    );
    let labels: Vec<String> = x_tick_labels(&s).into_iter().map(|l| l.text).collect();
    assert!(
        labels.iter().any(|l| l == "2024-01-01") && labels.iter().any(|l| l == "2024-01-05"),
        "date-formatted group labels, not a raw epoch number — got {labels:?}\n{s}"
    );
}

/// `2024-01-01` + `n` days, as `YYYY-MM-DD` (2024 is a leap year, so this
/// stays correct through the end of February — as far as the test below
/// needs it).
fn iso_date_2024(n: u32) -> String {
    const MONTH_DAYS: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut day = n; // days after 2024-01-01, 0-based
    let mut month = 0usize;
    while day >= MONTH_DAYS[month] {
        day -= MONTH_DAYS[month];
        month += 1;
    }
    format!("2024-{:02}-{:02}", month + 1, day + 1)
}

/// A continuous x isn't touched by the #533 fix: a daily `::LINECHART` over
/// the same ISO date strings still gets a continuous datetime axis (sparse,
/// evenly spaced ticks), not one discrete level per row.
#[test]
fn line_chart_still_treats_iso_date_strings_as_a_continuous_axis() {
    let x: Vec<Value> = (0..60).map(|i| Value::Str(iso_date_2024(i))).collect();
    let y: Vec<f64> = (0..60).map(|i| i as f64).collect();
    let s = svg(vec![
        Column::new("x", Role::X, x),
        Column::new("y", Role::Value(Kind::Line), nums(&y)),
    ]);
    let labels = x_tick_labels(&s);
    assert!(
        labels.len() < 60,
        "a continuous date axis thins its ticks, not one per row — got {} labels\n{s}",
        labels.len()
    );
}

// #881: ::SANKEY — ::ORIGIN / ::DEST are its stages (not a flow map).
#[test]
fn sankey_draws_nodes_not_a_map() {
    let s = svg(vec![
        Column::new("a", Role::Origin, strs(&["Budget", "Budget", "IT"])),
        Column::new("b", Role::Dest, strs(&["Salaries", "IT", "Cloud"])),
        Column::new("n", Role::Value(Kind::Sankey), nums(&[60.0, 25.0, 15.0])),
    ]);
    for l in ["Budget", "Salaries", "IT", "Cloud"] {
        assert!(s.contains(&format!(">{l}<")), "node {l} labelled");
    }
    assert!(!s.contains("data-map"), "not drawn as a map");
}

// #880: ::TREEMAP — one tile per positive row, the group's theme colour.
#[test]
fn treemap_tiles_by_group() {
    let s = svg(vec![
        Column::new("x", Role::X, strs(&["A", "B", "C", "D"])),
        Column::new("g", Role::Category, strs(&["g1", "g1", "g2", "g2"])),
        Column::new("v", Role::Value(Kind::Treemap), nums(&[4.0, 2.0, 3.0, 0.0])),
    ]);
    for l in ["A", "B", "C"] {
        assert!(s.contains(&format!(">{l}<")), "tile {l} labelled");
    }
    assert!(!s.contains(">D<"), "a zero row draws no tile");
}

// #1002: a ::LABEL names the tiles; ::XAXIS stays each tile's key (data-x),
// what a click and ::DRILL read.
#[test]
fn treemap_label_shows_names_xaxis_keys_the_tile() {
    let s = svg(vec![
        Column::new("x", Role::X, strs(&["DE-BY", "DE-BE", "FR-IDF"])),
        Column::new("n", Role::Label, strs(&["Bavaria", "Berlin", ""])),
        Column::new("v", Role::Value(Kind::Treemap), nums(&[7.0, 2.0, 7.5])),
    ]);
    for k in ["DE-BY", "DE-BE", "FR-IDF"] {
        assert!(
            s.contains(&format!("data-x=\"{k}\"")),
            "tile {k} keyed: {s}"
        );
    }
    assert!(s.contains(">Bavaria<") && s.contains(">Berlin<"), "{s}");
    assert!(!s.contains(">DE-BY<"), "the code is not shown");
    assert!(
        s.contains(">FR-IDF<"),
        "a blank label falls back to the key"
    );
}

// #879: ::PARETO — bars plus a cumulative line on a right axis.
#[test]
fn pareto_has_a_cumulative_axis() {
    let s = svg(vec![
        Column::new("x", Role::X, strs(&["a", "b", "c"])),
        Column::new("n", Role::Value(Kind::Pareto), nums(&[5.0, 20.0, 10.0])),
    ]);
    assert!(s.contains("100%"), "the cumulative axis reaches 100 %");
    for l in ["a", "b", "c"] {
        assert!(s.contains(&format!(">{l}<")), "bar {l}");
    }
}

// #1027: ::PARETO wears the theme — the palette's first colour on the bars,
// the second on the cumulative line, not ggplot-rs's fixed blue / orange.
#[test]
fn pareto_follows_the_theme_palette() {
    let s = svg(vec![
        Column::new("x", Role::X, strs(&["a", "b", "c"])),
        Column::new("n", Role::Value(Kind::Pareto), nums(&[5.0, 20.0, 10.0])),
    ])
    .to_lowercase();
    let t = anofox_visualization::theme::ResolvedTheme::default();
    for (i, what) in [(0, "bars"), (1, "cumulative line")] {
        let (r, g, b) = t.color(i);
        let hex = format!("#{r:02x}{g:02x}{b:02x}");
        assert!(
            s.contains(&hex) || s.contains(&format!("rgb({r},{g},{b})")),
            "{what} in {hex}: {s}"
        );
    }
    assert!(
        !s.contains("#619cff") && !s.contains("#e8590c"),
        "no fixed default colours: {s}"
    );
}

// #882: ::GANTT — one bar per task on a date axis.
#[test]
fn gantt_bars_per_task() {
    let s = svg(vec![
        Column::new(
            "t",
            Role::Value(Kind::Gantt),
            strs(&["Plan", "Build", "Ship"]),
        ),
        Column::new(
            "s",
            Role::XMin,
            strs(&["2026-11-02", "2026-11-04", "2026-11-09"]),
        ),
        Column::new(
            "e",
            Role::XMax,
            strs(&["2026-11-04", "2026-11-09", "2026-11-10"]),
        ),
    ]);
    for l in ["Plan", "Build", "Ship"] {
        assert!(s.contains(&format!(">{l}<")), "task {l} on the axis");
    }
    assert!(!s.contains("No numeric values"), "{s}");
}

// #883: ::DUMBBELL — two dots per item.
#[test]
fn dumbbell_two_values_per_item() {
    let s = svg(vec![
        Column::new(
            "i",
            Role::Value(Kind::Dumbbell),
            strs(&["Berlin", "Munich"]),
        ),
        Column::new("a", Role::XMin, nums(&[420.0, 520.0])),
        Column::new("b", Role::XMax, nums(&[455.0, 548.0])),
    ]);
    for l in ["Berlin", "Munich"] {
        assert!(s.contains(&format!(">{l}<")), "item {l}");
    }
    assert!(s.matches("<circle").count() >= 4, "two dots per item");
}

// #1277: a dumbbell's legend names its two ends by their columns, a ::LABEL
// is written past each item's right-hand dot, ::YFORMAT formats the axis.
#[test]
fn dumbbell_names_its_ends_and_labels_items() {
    let s = svg(vec![
        Column::new(
            "i",
            Role::Value(Kind::Dumbbell),
            strs(&["contract = monthly", "usage = falling"]),
        ),
        Column::new("stayed", Role::XMin, nums(&[47.0, 17.0])),
        Column::new("churned", Role::XMax, nums(&[86.0, 58.0])),
        Column::new("lift", Role::Label, strs(&["×1.6", "×2.4"])),
        Column::new("f", Role::YFormat, strs(&["percent", "percent"])),
    ]);
    for l in ["stayed", "churned", "×1.6", "×2.4"] {
        assert!(s.contains(&format!(">{l}<")), "{l} drawn");
    }
    assert!(s.contains(">50%<") || s.contains(">60%<"), "a percent axis");
}

// #1277: a line over a scatter joins the rows that have a value — an
// efficiency frontier through some of the points.
#[test]
fn a_line_over_a_scatter_joins_its_rows_across_gaps() {
    let s = svg(vec![
        Column::new("cost", Role::X, nums(&[1.0, 2.0, 3.0, 4.0, 5.0])),
        Column::new(
            "question",
            Role::Value(Kind::Point),
            nums(&[1.0, 0.5, 2.0, 1.0, 3.0]),
        ),
        Column::new(
            "frontier",
            Role::Value(Kind::Line),
            vec![
                Value::Float(1.0),
                Value::Na,
                Value::Float(2.0),
                Value::Na,
                Value::Float(3.0),
            ],
        ),
    ]);
    let line = s
        .split("<polyline")
        .find(|p| p.contains("data-series=\"frontier\""))
        .expect("the frontier is drawn");
    let points = line.split('"').nth(1).unwrap_or("");
    assert_eq!(
        points.split_whitespace().count(),
        3,
        "one line through the three frontier points: {points}"
    );
}

// ── #970: grouped boxplots / violins dodge (ggplot-rs 0.40, position_dodge2) ──
#[test]
fn grouped_boxplots_stand_side_by_side_in_legend_order() {
    let mut x = Vec::new();
    let mut g = Vec::new();
    let mut y = Vec::new();
    for (i, slot) in ["compact", "suv"].iter().enumerate() {
        for (k, grp) in ["4", "f", "r"].iter().enumerate() {
            for j in 0..12 {
                x.push(*slot);
                g.push(*grp);
                y.push(20.0 + i as f64 * 2.0 + k as f64 * 4.0 + (j % 5) as f64);
            }
        }
    }
    let s = svg(vec![
        Column::new("class", Role::X, strs(&x)),
        Column::new("drv", Role::Category, strs(&g)),
        Column::new("hwy", Role::Value(Kind::Boxplot), nums(&y)),
    ]);
    let boxes: Vec<Vec<(f64, f64)>> = ["4", "f", "r"].iter().map(|grp| bars(&s, grp)).collect();
    assert!(
        boxes.iter().all(|b| b.len() == 2),
        "one box per group and slot: {boxes:?}"
    );
    for (slot, ((a, b), c)) in boxes[0].iter().zip(&boxes[1]).zip(&boxes[2]).enumerate() {
        // in the legend's order, and no two overlap
        assert!(
            a.0 + a.1 <= b.0 + 0.01 && b.0 + b.1 <= c.0 + 0.01,
            "slot {slot}: {a:?} {b:?} {c:?}"
        );
    }
    // a single group per slot stays one full-width box per slot
    let one = svg(vec![
        Column::new("class", Role::X, strs(&x)),
        Column::new("hwy", Role::Value(Kind::Boxplot), nums(&y)),
    ]);
    let widths: Vec<f64> = one
        .split("<rect ")
        .skip(1)
        .map(|t| &t[..t.find('>').unwrap()])
        .filter(|t| t.contains("data-geom=\"boxplot\""))
        .map(|t| {
            let k = t.find(" width=\"").unwrap() + 8;
            t[k..k + t[k..].find('"').unwrap()].parse().unwrap()
        })
        .collect();
    assert_eq!(widths.len(), 2, "{widths:?}");
    assert!(
        widths.iter().all(|w| *w > 2.0 * boxes[0][0].1),
        "{widths:?} vs dodged {:?}",
        boxes[0][0]
    );
}

// #970: boxes from statistics (one row per box) dodge in the legend's order
// whatever the row order (ggplot-rs 0.41.0, sipemu/ggplot-rs#428)
#[test]
fn grouped_boxes_from_statistics_dodge_in_legend_order() {
    // rows deliberately out of the legend's order, and differently per slot
    let rows = [
        ("compact", "r"),
        ("compact", "4"),
        ("compact", "f"),
        ("suv", "f"),
        ("suv", "r"),
        ("suv", "4"),
    ];
    let x: Vec<&str> = rows.iter().map(|r| r.0).collect();
    let g: Vec<&str> = rows.iter().map(|r| r.1).collect();
    let n = rows.len();
    let s = svg(vec![
        Column::new("class", Role::X, strs(&x)),
        Column::new("drv", Role::Category, strs(&g)),
        Column::new("q1", Role::Q1, nums(&vec![2.0; n])),
        Column::new("m", Role::Median, nums(&vec![4.0; n])),
        Column::new("q3", Role::Q3, nums(&vec![6.0; n])),
        Column::new("lo", Role::WhiskerLow, nums(&vec![0.0; n])),
        Column::new("hi", Role::WhiskerHigh, nums(&vec![8.0; n])),
    ]);
    // the legend's order is the rows' first appearance (#1515: r, 4, f)
    let boxes: Vec<Vec<(f64, f64)>> = ["r", "4", "f"].iter().map(|grp| bars(&s, grp)).collect();
    assert!(
        boxes.iter().all(|b| b.len() == 2),
        "one box per group and slot: {boxes:?}"
    );
    for (slot, ((a, b), c)) in boxes[0].iter().zip(&boxes[1]).zip(&boxes[2]).enumerate() {
        assert!(
            a.0 + a.1 <= b.0 + 0.01 && b.0 + b.1 <= c.0 + 0.01,
            "slot {slot}: {a:?} {b:?} {c:?}"
        );
    }
}

// #1033: ::DENSITY and ::HISTOGRAM draw ::XLINE (+ ::XLINE_LABEL) and take
// 'reverse'::XSCALE, like the role charts (they were dropped silently).
#[test]
fn density_and_histogram_draw_xlines_and_reverse() {
    let xs: Vec<f64> = (0..120)
        .map(|i| 7.5 + ((i * 37) % 200) as f64 / 100.0)
        .collect();
    for kind in [Kind::Density, Kind::Histogram] {
        let n = xs.len();
        let mut line = vec![f64::NAN; n];
        line[0] = 8.2;
        let mut label = vec![""; n];
        label[0] = "athlete: 8.2 s";
        let plain = svg(vec![Column::new("v", Role::Value(kind), nums(&xs))]);
        let s = svg(vec![
            Column::new("v", Role::Value(kind), nums(&xs)),
            Column::new("l", Role::VLine, nums(&line)),
            Column::new("t", Role::VLineLabel, strs(&label)),
            Column::new("s", Role::XScale, strs(&vec!["reverse"; n])),
        ]);
        assert!(s.contains("stroke-dasharray"), "{kind:?}: the ::XLINE");
        assert!(s.contains("athlete: 8.2 s"), "{kind:?}: its label");
        assert_ne!(plain, s, "{kind:?}: annotations change the picture");
    }
}

// ── #1100: a per-point ::LABEL is not the title; no chart role is an error ─
#[test]
fn varying_label_is_not_a_title_and_axes_need_a_mark() {
    let x = Column::new("x", Role::X, nums(&[1.0, 2.0, 3.0]));
    let label = |v: &[&str]| Column::new("l", Role::Label, strs(v));
    // a scatter's ::LABEL names its points (tooltips), not the chart
    let s = svg(vec![
        x.clone(),
        Column::new("y", Role::Value(Kind::Point), nums(&[2.0, 3.0, 1.0])),
        label(&["Kiel", "Lübeck", "Celle"]),
    ]);
    assert!(s.contains("data-label=\"Kiel\""));
    assert!(!s.contains(">Kiel</text>"), "titled with the first point");
    // a constant one still is the title
    let s = svg(vec![
        x.clone(),
        Column::new("y", Role::Value(Kind::Point), nums(&[2.0, 3.0, 1.0])),
        label(&["Districts", "Districts", "Districts"]),
    ]);
    assert!(s.contains(">Districts</text>"));
    // ::XAXIS / ::YAXIS without a chart role: an error naming the fix, not
    // the label drawn as a heading
    let e = render(
        &[
            x,
            Column::new("y", Role::Y, nums(&[2.0, 3.0, 1.0])),
            label(&["Kiel", "Lübeck", "Celle"]),
        ],
        480,
        320,
    )
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("no chart role") && e.contains("::SCATTER"),
        "{e}"
    );
}

// ── #1107: a map's digest names its regions; series keep display names ──
#[test]
fn map_digest_names_regions_by_their_code() {
    let t = anofox_visualization::summarize(
        &[
            Column::new("s", Role::Region, strs(&["DE-BY", "DE-BE", "DE-HH"])),
            Column::new(
                "Customers",
                Role::Value(Kind::Bar),
                nums(&[50.0, 104.0, 7.0]),
            ),
        ],
        460,
        300,
        &Default::default(),
    )
    .expect("a digest");
    assert!(
        t.starts_with("map: 3 of 3 regions matched (Customers); highest: Berlin (DE-BE) 104"),
        "{t}"
    );
}

#[test]
fn digest_compares_two_series() {
    let x = Column::new("m", Role::X, nums(&[1.0, 2.0, 3.0]));
    let t = anofox_visualization::summarize(
        &[
            x,
            Column::new("2024", Role::Value(Kind::Line), nums(&[100.0, 200.0, 50.0])),
            Column::new("2025", Role::Value(Kind::Line), nums(&[130.0, 220.0, 51.0])),
        ],
        460,
        300,
        &Default::default(),
    )
    .expect("a digest");
    assert!(
        t.contains("2025 — 3 marks") && t.contains("2025 − 2024: largest +30 (+30 %) at 1"),
        "{t}"
    );
}

#[test]
fn flow_digest_counts_links_per_origin() {
    let end = |n: &str, lon: f64| {
        Value::Str(format!(
            "{{\"lon\": {lon}, \"lat\": 51.5, \"name\": \"{n}\"}}"
        ))
    };
    let t = anofox_visualization::summarize(
        &[
            Column::new(
                "o",
                Role::Origin,
                vec![
                    end("Dortmund", 7.4),
                    end("Dortmund", 7.4),
                    end("Hamburg", 10.0),
                ],
            ),
            Column::new(
                "d",
                Role::Dest,
                vec![end("Essen", 7.0), end("Köln", 6.9), end("Kiel", 10.1)],
            ),
            Column::new("Deliveries", Role::Size, nums(&[600.0, 900.0, 300.0])),
        ],
        460,
        300,
        &Default::default(),
    )
    .expect("a digest");
    assert_eq!(
        t,
        "flows: 3 links from 2 origins (Deliveries); per origin: Dortmund 2 links, 1500; Hamburg 1 links, 300; largest: Dortmund → Köln 900, Dortmund → Essen 600, Hamburg → Kiel 300"
    );
}

/// #1121 sample 3: `y::LINECHART, y::SMOOTH` with a `::CATEGORY` draws one
/// trend per series, in that series' colour — it was one orange path
/// zigzagging from series to series (ggplot-rs 0.56.1 keeps a stat's group
/// columns; the trend is coloured by the category, not the measure's name).
#[test]
fn a_trend_per_category_series() {
    let x = [
        1.0, 2.0, 3.0, 4.0, 5.0, 1.0, 2.0, 3.0, 4.0, 5.0, 1.0, 2.0, 3.0, 4.0, 5.0,
    ];
    let y = [
        10., 12., 11., 14., 13., 100., 90., 95., 80., 85., 50., 52., 51., 55., 54.,
    ];
    let item = [
        "a", "a", "a", "a", "a", "b", "b", "b", "b", "b", "c", "c", "c", "c", "c",
    ];
    for m in ["lm", "loess"] {
        let s = svg(vec![
            Column::new("x", Role::X, nums(&x)),
            Column::new("item", Role::Category, strs(&item)),
            Column::new("y", Role::Value(Kind::Line), nums(&y)),
            Column::new("t", Role::Value(Kind::Smooth), nums(&y)),
            Column::new("m", Role::SmoothMethod, strs(&[m])),
        ]);
        let mut strokes: Vec<String> = s
            .split("<polyline")
            .skip(1)
            .filter(|p| p.contains("data-geom=\"smooth\""))
            .map(|p| p.split("stroke=\"").nth(1).unwrap_or("")[..7].to_string())
            .collect();
        assert_eq!(strokes.len(), 3, "{m}: one trend per series");
        strokes.sort();
        strokes.dedup();
        assert_eq!(strokes.len(), 3, "{m}: each in its series' colour");
    }
}

#[test]
fn crowded_xline_labels_stack_instead_of_dropping() {
    // #1140 (11-11 bench, ts-event-line): seven event lines in a narrow
    // panel — every label is drawn (stacked downwards), none past the right
    // edge.
    let names = [
        "Port strike",
        "Typhoon Haikui",
        "Canal closure",
        "Plant fire",
        "Rail outage",
        "Customs backlog",
        "Typhoon Koinu",
    ];
    let xs: Vec<f64> = (0..24).map(f64::from).collect();
    let ys: Vec<f64> = (0..24).map(|i| f64::from(10 + i % 5)).collect();
    let at = [3.0, 5.0, 8.0, 10.0, 13.0, 17.0, 22.0];
    let n = xs.len();
    let line: Vec<f64> = (0..n).map(|i| at[i % 7]).collect();
    let label: Vec<&str> = (0..n).map(|i| names[i % 7]).collect();
    let width = 260;
    let s = render(
        &[
            Column::new("x", Role::X, nums(&xs)),
            Column::new("y", Role::Value(Kind::Bar), nums(&ys)),
            Column::new("e", Role::VLine, nums(&line)),
            Column::new("n", Role::VLineLabel, strs(&label)),
        ],
        width,
        320,
    )
    .expect("renders");
    for name in names {
        let end = s
            .find(&format!("\u{a0}{name}<"))
            .unwrap_or_else(|| panic!("{name} drawn: {s}"));
        let tag = &s[s[..end].rfind("<text").unwrap()..end];
        let k = tag.find(" x=\"").unwrap() + 4;
        let x: f64 = tag[k..k + tag[k..].find('"').unwrap()].parse().unwrap();
        // the label's centre, half its estimated width (0.6 em per char) inside
        let half = (name.chars().count() + 1) as f64 * 9.5 * 0.3;
        assert!(
            x + half <= f64::from(width) + 1.0,
            "{name} at {x} clipped: {s}"
        );
    }
}

#[test]
fn landmark_points_are_not_buried_under_many_small_ones() {
    // #1202 (#1121 sample 3): 3 depots at ::SIZE 30 among 1,000 customers at
    // ::SIZE 1 — largest-first drew the depots at the bottom, buried. Now
    // they come after every customer, each over a halo.
    use anofox_visualization::parse_role;
    let n = 1000;
    let mut lat: Vec<f64> = (0..n).map(|i| 48.0 + f64::from(i % 50) * 0.12).collect();
    let mut lon: Vec<f64> = (0..n).map(|i| 7.0 + f64::from(i / 50) * 0.35).collect();
    let mut cat: Vec<&str> = vec!["N"; n as usize];
    let mut size: Vec<f64> = vec![1.0; n as usize];
    for (a, o) in [(53.5, 10.0), (51.5, 7.5), (49.0, 12.0)] {
        lat.push(a);
        lon.push(o);
        cat.push("DC");
        size.push(30.0);
    }
    let s = render(
        &[
            Column::new("lat", parse_role("LAT").unwrap(), nums(&lat)),
            Column::new("lon", parse_role("LON").unwrap(), nums(&lon)),
            Column::new("c", Role::Category, strs(&cat)),
            Column::new("s", parse_role("SIZE").unwrap(), nums(&size)),
        ],
        640,
        480,
    )
    .expect("renders");
    let r: Vec<f64> = s
        .split("<circle")
        .skip(1)
        .filter_map(|c| {
            let k = c.find(" r=\"")? + 4;
            c[k..k + c[k..].find('"')?].parse().ok()
        })
        .collect();
    let small = r.iter().cloned().fold(f64::INFINITY, f64::min);
    let last_small = r.iter().rposition(|x| *x == small).expect("customers");
    let halos: Vec<usize> = (0..r.len() - 1)
        .filter(|&i| r[i] > 2.0 * small && (r[i] - r[i + 1] - 1.5).abs() < 1e-6)
        .collect();
    assert!(
        halos.len() >= 3,
        "three depots, each with a halo: {:?}",
        &r[r.len().saturating_sub(12)..]
    );
    assert!(
        halos.iter().all(|&i| i > last_small),
        "depots after every customer"
    );
}

/// #1515: axes and a colour legend are titled by their columns' names,
/// tidied; an engine name (`c0`) gives none, an explicit title wins.
#[test]
fn titles_are_tidied_column_names() {
    let cols = |x: &str| {
        vec![
            Column::new(x, Role::X, strs(&["a", "b", "a", "b"])),
            Column::new("sales_region", Role::Category, strs(&["N", "N", "S", "S"])),
            Column::new(
                "units_sold",
                Role::Value(Kind::Bar),
                nums(&[1.0, 2.0, 3.0, 4.0]),
            ),
        ]
    };
    let s = svg(cols("product_line"));
    for want in [
        ">Product line</text>",
        ">Units sold</text>",
        ">Sales region</text>",
    ] {
        assert!(s.contains(want), "{want}: {s}");
    }
    let s = svg(cols("c0"));
    assert!(
        !s.contains(">c0</text>") && !s.contains(">C0</text>"),
        "{s}"
    );
    let mut c = cols("product_line");
    c.push(Column::new("t", Role::XTitle, strs(&["Line"; 4])));
    let s = svg(c);
    assert!(
        s.contains(">Line</text>") && !s.contains(">Product line</text>"),
        "{s}"
    );
}

/// #1515: a discrete axis keeps the SQL's row order (ggplot-rs sorts
/// levels as R's factors since 0.72; `ORDER BY` is ours).
#[test]
fn a_discrete_axis_keeps_the_row_order() {
    let s = svg(vec![
        Column::new("quarter", Role::X, strs(&["Q3 2025", "Q4 2025", "Q1 2026"])),
        Column::new("churn", Role::Value(Kind::Line), nums(&[6.9, 7.2, 7.6])),
    ]);
    let at = |t: &str| {
        s.find(&format!(">{t}</text>"))
            .unwrap_or_else(|| panic!("{t}: {s}"))
    };
    assert!(
        at("Q3 2025") < at("Q4 2025") && at("Q4 2025") < at("Q1 2026"),
        "{s}"
    );
}
