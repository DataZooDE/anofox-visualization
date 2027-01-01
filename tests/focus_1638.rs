//! `::FOCUS` (#1638): a few lines in colour among many in grey.

fn spec(kind: &str, n: usize, focus: impl Fn(usize) -> &'static str) -> String {
    let rows: Vec<String> = (0..n)
        .flat_map(|s| {
            let f = focus(s);
            (0..3).map(move |x| {
                format!(
                    r#"{{"c0":{x},"c1":{},"c2":"s{s:02}","c3":{f}}}"#,
                    5 + (s + x) % 7
                )
            })
        })
        .collect();
    format!(
        r#"{{"rows":[{}],"roles":[[0,"XAXIS"],[1,"{kind}"],[2,"CATEGORY"],[3,"FOCUS"]]}}"#,
        rows.join(",")
    )
}

/// The series in drawing order, each with its line's colour.
fn lines(svg: &str) -> Vec<(String, String)> {
    let attr = |tag: &str, k: &str| {
        let i = tag.find(&format!(" {k}=\""))? + k.len() + 3;
        Some(tag[i..i + tag[i..].find('"')?].to_string())
    };
    svg.split('<')
        .filter(|t| t.starts_with("polyline") || t.starts_with("path"))
        .filter_map(|t| Some((attr(t, "data-series")?, attr(t, "stroke")?)))
        .collect()
}

fn listed(svg: &str) -> Vec<String> {
    (0..40)
        .map(|s| format!("s{s:02}"))
        .filter(|l| svg.contains(&format!(">{l}</text>")))
        .collect()
}

#[test]
fn focused_lines_keep_colour_and_legend_the_others_are_grey_behind() {
    for kind in ["LINECHART", "STEP"] {
        let svg = anofox_visualization::render_spec(&spec(kind, 40, |s| {
            if s == 3 || s == 17 {
                "true"
            } else {
                "false"
            }
        }));
        assert_eq!(listed(&svg), ["s03", "s17"], "{kind}: {svg}");
        // every line is there, no cap and no note
        let l = lines(&svg);
        assert_eq!(l.len(), 40, "{kind}: {l:?}");
        assert!(!svg.contains("series drawn"), "{svg}");
        // the two on top, in two colours; the rest in one other
        assert_eq!(
            (l[38].0.as_str(), l[39].0.as_str()),
            ("s03", "s17"),
            "{l:?}"
        );
        let grey = &l[0].1;
        assert!(l[..38].iter().all(|x| x.1 == *grey), "{l:?}");
        assert!(l[38].1 != *grey && l[39].1 != *grey && l[38].1 != l[39].1);
    }
}

#[test]
fn nothing_marked_is_all_grey_and_null_is_no_focus() {
    let svg = anofox_visualization::render_spec(&spec("LINECHART", 5, |_| "false"));
    let l = lines(&svg);
    assert!(listed(&svg).is_empty(), "{svg}");
    assert!(l.len() == 5 && l.iter().all(|x| x.1 == l[0].1), "{l:?}");
    // `highlight` not given: the chart as it was
    let svg = anofox_visualization::render_spec(&spec("LINECHART", 5, |_| "null"));
    assert_eq!(listed(&svg).len(), 5, "{svg}");
    // other charts are left alone
    let svg = anofox_visualization::render_spec(&spec("BARCHART_STACKED", 5, |_| "true"));
    assert_eq!(listed(&svg).len(), 5, "{svg}");
}
