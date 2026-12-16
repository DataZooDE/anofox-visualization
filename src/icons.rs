//! Icons for slides (#1523): the outlined Material Symbols (Apache-2.0,
//! `duckext/icons/`, written by `scripts/gen-icons.mjs`), by name, as one
//! SVG path each on the `0 -960 960 960` grid. Native builds only (the
//! table is 1.7 MB; owner 2026-12-16): the browser build finds none, and
//! its renderers draw a placeholder.
//!
//! The paths use `M L H V Q T Z` (absolute and relative) and nothing else,
//! so [`segments`] turns one into absolute moves, lines and quadratic
//! curves — what PowerPoint's custom geometry (`a:quadBezTo`) takes.

/// The grid an icon is drawn on: `0 -960 960 960`.
pub const GRID: f64 = 960.0;

#[cfg(not(target_arch = "wasm32"))]
fn table() -> &'static std::collections::HashMap<&'static str, &'static str> {
    static T: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> =
        std::sync::OnceLock::new();
    T.get_or_init(|| {
        include_str!("../duckext/icons/material-symbols-outlined.tsv")
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .collect()
    })
}

/// An icon's SVG path, `None` for an unknown name (and in the browser
/// build).
pub fn path(name: &str) -> Option<&'static str> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        table().get(name.trim()).copied()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = name;
        None
    }
}

/// Whether this build has the icons (not the browser's).
pub fn available() -> bool {
    cfg!(not(target_arch = "wasm32"))
}

/// An icon as a standalone SVG in `fill` (`#RRGGBB`), `None` for an
/// unknown name.
pub fn svg(name: &str, fill: &str) -> Option<String> {
    path(name).map(|d| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 -960 960 960\"><path fill=\"{}\" d=\"{d}\"/></svg>",
            crate::format::escape_xml(fill)
        )
    })
}

/// One drawing step, absolute, y down from the grid's top (0–960).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Close,
}

/// A path's steps (see the module docs for the commands it reads); `None`
/// for anything else.
pub fn segments(d: &str) -> Option<Vec<Seg>> {
    let b = d.as_bytes();
    let mut i = 0;
    let num = |i: &mut usize| -> Option<f64> {
        while *i < b.len() && (b[*i] == b' ' || b[*i] == b',') {
            *i += 1;
        }
        let s = *i;
        if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
            *i += 1;
        }
        let mut dot = false;
        while *i < b.len() && (b[*i].is_ascii_digit() || (b[*i] == b'.' && !dot)) {
            dot |= b[*i] == b'.';
            *i += 1;
        }
        if *i < b.len() && (b[*i] == b'e' || b[*i] == b'E') {
            *i += 1;
            if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
                *i += 1;
            }
            while *i < b.len() && b[*i].is_ascii_digit() {
                *i += 1;
            }
        }
        d[s..*i].parse().ok()
    };
    let mut out = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    let (mut sx, mut sy) = (0.0, 0.0);
    // the last quadratic's control point, for T
    let mut ctrl: Option<(f64, f64)> = None;
    let mut cmd = b'M';
    while i < b.len() {
        if b[i] == b' ' || b[i] == b',' {
            i += 1;
            continue;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
        } else if cmd == b'M' {
            cmd = b'L'; // further pairs after a move are lines
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'Z' => {
                out.push(Seg::Close);
                (x, y) = (sx, sy);
                ctrl = None;
                continue;
            }
            b'M' => {
                let (a, c) = (num(&mut i)? + ox, num(&mut i)? + oy);
                out.push(Seg::Move(a, c));
                (x, y, sx, sy) = (a, c, a, c);
                ctrl = None;
            }
            b'L' => {
                let (a, c) = (num(&mut i)? + ox, num(&mut i)? + oy);
                out.push(Seg::Line(a, c));
                (x, y) = (a, c);
                ctrl = None;
            }
            b'H' => {
                x = num(&mut i)? + ox;
                out.push(Seg::Line(x, y));
                ctrl = None;
            }
            b'V' => {
                y = num(&mut i)? + if rel { y } else { 0.0 };
                out.push(Seg::Line(x, y));
                ctrl = None;
            }
            b'Q' => {
                let (cx, cy) = (num(&mut i)? + ox, num(&mut i)? + oy);
                let (a, c) = (num(&mut i)? + ox, num(&mut i)? + oy);
                out.push(Seg::Quad(cx, cy, a, c));
                (x, y) = (a, c);
                ctrl = Some((cx, cy));
            }
            b'T' => {
                let (cx, cy) = ctrl.map_or((x, y), |(px, py)| (2.0 * x - px, 2.0 * y - py));
                let (a, c) = (num(&mut i)? + ox, num(&mut i)? + oy);
                out.push(Seg::Quad(cx, cy, a, c));
                (x, y) = (a, c);
                ctrl = Some((cx, cy));
            }
            _ => return None,
        }
    }
    // the grid's top is -960: move it to 0
    Some(
        out.into_iter()
            .map(|s| match s {
                Seg::Move(a, c) => Seg::Move(a, c + GRID),
                Seg::Line(a, c) => Seg::Line(a, c + GRID),
                Seg::Quad(a, c, e, f) => Seg::Quad(a, c + GRID, e, f + GRID),
                Seg::Close => Seg::Close,
            })
            .collect(),
    )
}

/// An icon as DrawingML custom geometry (`a:custGeom`, a 960 × 960 path)
/// for a PowerPoint shape, `None` for an unknown name.
pub fn custom_geometry(name: &str) -> Option<String> {
    let segs = segments(path(name)?)?;
    let p = |x: f64, y: f64| {
        format!(
            "<a:pt x=\"{}\" y=\"{}\"/>",
            x.round() as i64,
            y.round() as i64
        )
    };
    let mut body = String::new();
    for s in segs {
        match s {
            Seg::Move(x, y) => body.push_str(&format!("<a:moveTo>{}</a:moveTo>", p(x, y))),
            Seg::Line(x, y) => body.push_str(&format!("<a:lnTo>{}</a:lnTo>", p(x, y))),
            Seg::Quad(a, b, x, y) => body.push_str(&format!(
                "<a:quadBezTo>{}{}</a:quadBezTo>",
                p(a, b),
                p(x, y)
            )),
            Seg::Close => body.push_str("<a:close/>"),
        }
    }
    Some(format!(
        "<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"0\" t=\"0\" r=\"r\" b=\"b\"/>\
<a:pathLst><a:path w=\"960\" h=\"960\">{body}</a:path></a:pathLst></a:custGeom>"
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn every_icon_reads() {
        // all 3,949: each path turns into steps on the grid (an "off"
        // slash reaches a little past it)
        let mut n = 0;
        for (name, d) in table() {
            let segs = segments(d).unwrap_or_else(|| panic!("{name}: {d}"));
            assert!(matches!(segs.first(), Some(Seg::Move(..))), "{name}");
            for s in segs {
                // the points the outline passes through (a control point
                // may lie outside)
                let pts: Vec<(f64, f64)> = match s {
                    Seg::Move(x, y) | Seg::Line(x, y) | Seg::Quad(_, _, x, y) => vec![(x, y)],
                    Seg::Close => vec![],
                };
                for (x, y) in pts {
                    assert!(
                        (-60.0..=1020.0).contains(&x) && (-60.0..=1020.0).contains(&y),
                        "{name}: {x},{y}"
                    );
                }
            }
            n += 1;
        }
        assert!(n > 3900, "{n}");
    }

    #[test]
    fn a_path_in_steps() {
        // show_chart: relative lines after a move
        let s = segments("m126-220-46-46 300-300 160 161Z").unwrap();
        assert_eq!(
            s,
            [
                Seg::Move(126.0, 740.0),
                Seg::Line(80.0, 694.0),
                Seg::Line(380.0, 394.0),
                Seg::Line(540.0, 555.0),
                Seg::Close
            ]
        );
        // T reflects the last control point
        let s = segments("M0-960Q100-960 100-860T200-760").unwrap();
        assert_eq!(s[2], Seg::Quad(100.0, 200.0, 200.0, 200.0));
        assert!(custom_geometry("show_chart")
            .unwrap()
            .contains("<a:moveTo><a:pt x=\"126\" y=\"740\"/></a:moveTo>"));
        assert!(svg("show_chart", "#1D4ED8")
            .unwrap()
            .contains("fill=\"#1D4ED8\""));
        assert!(path("no_such_icon").is_none());
    }
}
