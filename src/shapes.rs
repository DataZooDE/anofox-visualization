//! Boxes and arrows on slides (#1516): a report places a box with Quarto's
//! syntax and connects boxes with arrows —
//!
//! ~~~text
//! ::: {#call .box .absolute left=1in top=2in width=3in fill=accent}
//! Customers **call** us
//! :::
//! ::: {#fix .box left=6in top=2in}
//! We fix it
//! :::
//! []{.arrow from=call to=fix label="2 h"}
//! ~~~
//!
//! The report compiler turns a run of such boxes and arrows into one
//! ```` ```{=shapes} ```` block of JSON ([`Shapes::json`]) inside the
//! prose, carried as raw Typst is: hidden on every page, read by the
//! renderers that draw slides (PowerPoint as native shapes and connectors,
//! the PDF slides, the HTML deck).
//!
//! Places and sizes are fractions of the slide (0–1), so a 16:9 deck and a
//! 4:3 company template show the same layout. Lengths are read on a 16:9
//! slide of 13.333 × 7.5 in (1280 × 720 px): `in`, `cm`, `mm`, `pt`, `px`
//! (a bare number is px, as in reveal.js) and `%` of the slide. A box
//! without `left` / `top` goes in a row with the other unplaced boxes of
//! its block, below what is already on the slide.

use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The reference slide, inches.
pub const SLIDE_W: f64 = 13.333;
pub const SLIDE_H: f64 = 7.5;

/// A `{#id .class key=value key="a value"}` attribute list.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Attrs {
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub kv: BTreeMap<String, String>,
}

impl Attrs {
    pub fn has(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.kv.get(k).map(String::as_str)
    }
}

/// Parse `{#a .b c=d e="f g"}` (the braces optional).
pub fn attrs(s: &str) -> Attrs {
    let s = s.trim();
    let s = s.strip_prefix('{').unwrap_or(s);
    let s = s.strip_suffix('}').unwrap_or(s);
    let mut a = Attrs::default();
    let mut chars = s.chars().peekable();
    while chars.peek().is_some() {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut word = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == '=' {
                break;
            }
            word.push(c);
            chars.next();
        }
        if chars.peek() == Some(&'=') {
            chars.next();
            let mut val = String::new();
            match chars.peek() {
                Some(&q @ ('"' | '\'')) => {
                    chars.next();
                    for c in chars.by_ref() {
                        if c == q {
                            break;
                        }
                        val.push(c);
                    }
                }
                _ => {
                    while let Some(&c) = chars.peek() {
                        if c.is_whitespace() {
                            break;
                        }
                        val.push(c);
                        chars.next();
                    }
                }
            }
            if !word.is_empty() {
                a.kv.insert(word.to_ascii_lowercase(), val);
            }
        } else if let Some(id) = word.strip_prefix('#') {
            if !id.is_empty() {
                a.id = Some(id.to_string());
            }
        } else if let Some(c) = word.strip_prefix('.') {
            if !c.is_empty() {
                a.classes.push(c.to_string());
            }
        } else if !word.is_empty() {
            // `::: box` without the dot, as `::: notes`
            a.classes.push(word);
        }
    }
    a
}

/// A length as a fraction of the slide's width (`horizontal`) or height.
pub fn length(v: &str, horizontal: bool) -> Option<f64> {
    let v = v.trim();
    let full_in = if horizontal { SLIDE_W } else { SLIDE_H };
    let split = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let n: f64 = num.parse().ok()?;
    let inches = match unit.trim() {
        "%" => return Some(n / 100.0),
        "in" => n,
        "cm" => n / 2.54,
        "mm" => n / 25.4,
        "pt" => n / 72.0,
        "" | "px" => n / 96.0,
        _ => return None,
    };
    Some(inches / full_in)
}

/// A colour as the renderers take it: a theme name (`accent`, `ink`,
/// `muted`, `card`, `bg`, `line`, `heading`, `success`, `warning`) or
/// `RRGGBB`; `none` for no fill or line. `None` when it's neither.
pub fn colour(v: &str) -> Option<String> {
    let v = v.trim();
    let named = [
        "accent", "ink", "muted", "card", "bg", "line", "heading", "success", "warning", "none",
    ];
    if named.contains(&v) {
        return Some(v.to_string());
    }
    let hex = v.strip_prefix('#').unwrap_or(v);
    let hex = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => hex.to_string(),
        _ => return None,
    };
    hex.chars()
        .all(|c| c.is_ascii_hexdigit())
        .then(|| hex.to_ascii_uppercase())
}

/// A box: its id, place and size (fractions of the slide; `None` placed in
/// a row), its text (Markdown) and style.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shape {
    pub id: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub text: String,
    /// `rect` (default), `round`, `ellipse`, `diamond`
    pub kind: String,
    pub fill: Option<String>,
    pub line: Option<String>,
    pub color: Option<String>,
    /// text size, points
    pub size: Option<f64>,
    /// `left`, `center` (default), `right`
    pub align: Option<String>,
    /// #1523: a card (`.card`): a round box, its number in a badge, its
    /// first `###` line a bold title over a rule, its text, a picture at
    /// its foot (`picture=`, from the report's `assets/`, a `data:` URI
    /// once resolved)
    pub card: bool,
    pub number: Option<String>,
    pub picture: Option<String>,
    /// a card's title colour (`title-color=`: a theme name or RRGGBB)
    pub title_color: Option<String>,
}

/// An arrow from one box to another, with an optional label.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Arrow {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub color: Option<String>,
    pub dashed: bool,
}

/// The boxes and arrows of one ```` ```{=shapes} ```` block.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shapes {
    pub shapes: Vec<Shape>,
    pub arrows: Vec<Arrow>,
}

/// A box from its div's attributes and text; `n` numbers one without an
/// id. Bad values become warnings.
pub fn shape_of(a: &Attrs, text: &str, n: usize, warnings: &mut Vec<String>) -> Shape {
    let id = a.id.clone().unwrap_or_else(|| format!("box{n}"));
    let mut len = |k: &str, horizontal: bool| {
        a.get(k).and_then(|v| {
            let l = length(v, horizontal);
            if l.is_none() {
                warnings.push(format!(
                    "report/box: #{id} {k}={v} is not a length (in, cm, mm, pt, px, %)"
                ));
            }
            l
        })
    };
    let x = len("left", true);
    let y = len("top", false);
    let w = len("width", true);
    let h = len("height", false);
    let mut col = |k: &str| {
        a.get(k).and_then(|v| {
            let c = colour(v);
            if c.is_none() {
                warnings.push(format!(
                    "report/box: #{id} {k}={v} is not a colour (accent, ink, muted, card, bg, line, success, warning, none or #RRGGBB)"
                ));
            }
            c
        })
    };
    let fill = col("fill");
    let line = col("line");
    let color = col("color");
    let title_color = col("title-color");
    let card = a.has("card");
    let kind = match a
        .get("shape")
        .unwrap_or(if card { "round" } else { "rect" })
    {
        k @ ("rect" | "round" | "ellipse" | "diamond") => k.to_string(),
        other => {
            warnings.push(format!(
                "report/box: #{id} shape={other} (rect, round, ellipse or diamond)"
            ));
            "rect".into()
        }
    };
    Shape {
        id,
        x,
        y,
        w,
        h,
        text: text.trim().to_string(),
        kind,
        fill,
        line,
        color,
        size: a
            .get("size")
            .and_then(|s| s.trim_end_matches("pt").parse().ok()),
        align: a
            .get("align")
            .filter(|v| matches!(*v, "left" | "center" | "right"))
            .map(str::to_string),
        card,
        number: a
            .get("number")
            .map(str::to_string)
            .filter(|n| !n.is_empty()),
        picture: a
            .get("picture")
            .map(str::to_string)
            .filter(|p| !p.is_empty()),
        title_color,
    }
}

/// A card's text (#1523): its title (a first `#`… line) and the rest.
pub fn card_parts(text: &str) -> (Option<String>, String) {
    let t = text.trim_start();
    match t.split_once('\n').unwrap_or((t, "")) {
        (first, rest) if first.starts_with('#') => (
            Some(first.trim_start_matches('#').trim().to_string()),
            rest.trim().to_string(),
        ),
        _ => (None, t.trim().to_string()),
    }
}

/// An arrow from `[]{.arrow from=a to=b label="…"}`; `None` without both
/// ends.
pub fn arrow_of(a: &Attrs) -> Option<Arrow> {
    Some(Arrow {
        from: a.get("from")?.trim().to_string(),
        to: a.get("to")?.trim().to_string(),
        label: a.get("label").map(str::to_string).filter(|l| !l.is_empty()),
        color: a.get("color").and_then(colour),
        dashed: a.has("dashed") || a.get("style") == Some("dashed"),
    })
}

/// A line that is only an arrow: `[]{.arrow …}` (or `[text]{.arrow …}`,
/// the text then its label).
pub fn arrow_line(line: &str) -> Option<Arrow> {
    let t = line.trim();
    let rest = t.strip_prefix('[')?;
    let close = rest.find("]{")?;
    let label = &rest[..close];
    let a = attrs(rest[close + 1..].strip_suffix('}').map(|s| &s[1..])?);
    if !a.has("arrow") {
        return None;
    }
    let mut ar = arrow_of(&a)?;
    if ar.label.is_none() && !label.trim().is_empty() {
        ar.label = Some(label.trim().to_string());
    }
    Some(ar)
}

fn opt_str(v: &Option<String>) -> Value {
    v.as_ref().map_or(Value::Null, |s| Value::String(s.clone()))
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

impl Shapes {
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty() && self.arrows.is_empty()
    }

    /// The block's JSON (what ```` ```{=shapes} ```` holds).
    pub fn json(&self) -> Value {
        let f = |v: Option<f64>| v.map_or(Value::Null, |v| json!(round4(v)));
        json!({
            "shapes": self.shapes.iter().map(|s| json!({
                "id": s.id, "x": f(s.x), "y": f(s.y), "w": f(s.w), "h": f(s.h),
                "text": s.text, "kind": s.kind, "fill": opt_str(&s.fill), "line": opt_str(&s.line),
                "color": opt_str(&s.color), "size": s.size, "align": opt_str(&s.align),
                "card": s.card, "number": opt_str(&s.number), "picture": opt_str(&s.picture),
                "title_color": opt_str(&s.title_color),
            })).collect::<Vec<_>>(),
            "arrows": self.arrows.iter().map(|a| json!({
                "from": a.from, "to": a.to, "label": opt_str(&a.label), "color": opt_str(&a.color), "dashed": a.dashed,
            })).collect::<Vec<_>>(),
        })
    }

    /// Read a block back (the renderers); bad parts left out.
    pub fn from_json(v: &Value) -> Shapes {
        let s = |v: &Value, k: &str| v[k].as_str().map(str::to_string);
        let n = |v: &Value, k: &str| v[k].as_f64();
        Shapes {
            shapes: v["shapes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some(Shape {
                                id: s(x, "id")?,
                                x: n(x, "x"),
                                y: n(x, "y"),
                                w: n(x, "w"),
                                h: n(x, "h"),
                                text: s(x, "text").unwrap_or_default(),
                                kind: s(x, "kind")
                                    .filter(|k| !k.is_empty())
                                    .unwrap_or_else(|| "rect".into()),
                                fill: s(x, "fill"),
                                line: s(x, "line"),
                                color: s(x, "color"),
                                size: n(x, "size"),
                                align: s(x, "align"),
                                card: x["card"].as_bool().unwrap_or(false),
                                number: s(x, "number"),
                                picture: s(x, "picture"),
                                title_color: s(x, "title_color"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            arrows: v["arrows"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some(Arrow {
                                from: s(x, "from")?,
                                to: s(x, "to")?,
                                label: s(x, "label"),
                                color: s(x, "color"),
                                dashed: x["dashed"].as_bool().unwrap_or(false),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Every box placed (fractions of the slide): the placed ones as they
    /// are, the others in a row from `top` down (the space left on the
    /// slide), evenly spread between the margins `mx`, `bottom` the
    /// content area's foot. Returns (id, x, y, w, h) in block order.
    pub fn placed(&self, mx: f64, top: f64, bottom: f64) -> Vec<(String, f64, f64, f64, f64)> {
        let free: Vec<&Shape> = self
            .shapes
            .iter()
            .filter(|s| s.x.is_none() || s.y.is_none())
            .collect();
        // cards sit closer together, as in a slide deck, four to a row
        // (#1523)
        let cards = !free.is_empty() && free.iter().all(|s| s.card);
        let gap = if cards { 0.021 } else { 0.04 };
        let per_row = if cards { free.len().min(4) } else { free.len() }.max(1);
        let rows = free.len().div_ceil(per_row).max(1) as f64;
        let gap_v = gap * SLIDE_W / SLIDE_H;
        let n = per_row as f64;
        let row_w = (1.0 - 2.0 * mx - gap * (n - 1.0)) / n;
        let card_h = ((bottom - top - gap_v * (rows - 1.0)) / rows).max(0.05);
        let row_h = free
            .iter()
            .filter_map(|s| s.h)
            .fold(0.16_f64, f64::max)
            .min((bottom - top).max(0.05));
        let mut k = 0.0;
        self.shapes
            .iter()
            .map(|s| match (s.x, s.y) {
                (Some(x), Some(y)) => (
                    s.id.clone(),
                    x,
                    y,
                    s.w.unwrap_or(3.0 / SLIDE_W),
                    s.h.unwrap_or(1.0 / SLIDE_H),
                ),
                _ => {
                    let w = s.w.unwrap_or(row_w).min(row_w);
                    let (col, row) = (k % n, (k / n).floor());
                    let x = mx + col * (row_w + gap) + (row_w - w) / 2.0;
                    k += 1.0;
                    // cards in rows fill the rest of the slide (#1523)
                    let pitch = if s.card { card_h } else { row_h };
                    let h = s.h.unwrap_or(pitch);
                    (s.id.clone(), x, top + row * (pitch + gap_v), w, h)
                }
            })
            .collect()
    }

    /// The bottom of the lowest box placed in a row (what the slide's flow
    /// continues under), 0 when none is.
    pub fn row_bottom(&self, mx: f64, top: f64, bottom: f64) -> f64 {
        let placed = self.placed(mx, top, bottom);
        self.shapes
            .iter()
            .zip(&placed)
            .filter(|(s, _)| s.x.is_none() || s.y.is_none())
            .map(|(_, p)| p.2 + p.4)
            .fold(0.0, f64::max)
    }
}

/// Where an arrow between two rectangles starts and ends: the points on
/// their borders facing each other (the line between their centres, cut
/// at each border). Rectangles as (x, y, w, h).
pub fn arrow_ends(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> ((f64, f64), (f64, f64)) {
    let ca = (a.0 + a.2 / 2.0, a.1 + a.3 / 2.0);
    let cb = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
    let cut = |c: (f64, f64), w: f64, h: f64, dx: f64, dy: f64| {
        // how far along (dx, dy) the centre's ray leaves the rectangle
        let tx = if dx.abs() > 1e-9 {
            (w / 2.0) / dx.abs()
        } else {
            f64::INFINITY
        };
        let ty = if dy.abs() > 1e-9 {
            (h / 2.0) / dy.abs()
        } else {
            f64::INFINITY
        };
        let t = tx.min(ty);
        (c.0 + dx * t, c.1 + dy * t)
    };
    let (dx, dy) = (cb.0 - ca.0, cb.1 - ca.1);
    (cut(ca, a.2, a.3, dx, dy), cut(cb, b.2, b.3, -dx, -dy))
}

/// Which side of a box a point on its border is on, as PowerPoint numbers
/// a rectangle's connection sites: 0 top, 1 left, 2 bottom, 3 right.
pub fn side(r: (f64, f64, f64, f64), p: (f64, f64)) -> u32 {
    let d = [
        (p.1 - r.1).abs(),
        (p.0 - r.0).abs(),
        (p.1 - (r.1 + r.3)).abs(),
        (p.0 - (r.0 + r.2)).abs(),
    ];
    let mut best = 0;
    for (i, v) in d.iter().enumerate() {
        if *v < d[best] {
            best = i;
        }
    }
    best as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_and_lengths() {
        let a =
            attrs("{#call .box .absolute left=1in top=50% width=\"3 in\" fill=accent label='a b'}");
        assert_eq!(a.id.as_deref(), Some("call"));
        assert!(a.has("box") && a.has("absolute"));
        assert_eq!(a.get("label"), Some("a b"));
        assert!((length("1in", true).unwrap() - 1.0 / SLIDE_W).abs() < 1e-9);
        assert_eq!(length("50%", false), Some(0.5));
        assert!(
            (length("640", true).unwrap() - 0.5).abs() < 1e-3,
            "640 px is half of 1280"
        );
        assert!((length("2.54cm", false).unwrap() - 1.0 / SLIDE_H).abs() < 1e-9);
        assert_eq!(length("3 parsecs", true), None);
        assert_eq!(colour("#1d4ed8").as_deref(), Some("1D4ED8"));
        assert_eq!(colour("f00").as_deref(), Some("FF0000"));
        assert_eq!(colour("accent").as_deref(), Some("accent"));
        assert_eq!(colour("blurple"), None);
    }

    #[test]
    fn boxes_arrows_and_json() {
        let mut w = Vec::new();
        let s = shape_of(
            &attrs("#a .box left=1in top=1in fill=nope shape=star"),
            " **Hi** ",
            1,
            &mut w,
        );
        assert_eq!(
            (s.id.as_str(), s.text.as_str(), s.kind.as_str()),
            ("a", "**Hi**", "rect")
        );
        assert_eq!(w.len(), 2, "{w:?}");
        let ar = arrow_line("[2 h]{.arrow from=a to=b .dashed}").unwrap();
        assert_eq!(
            (
                ar.from.as_str(),
                ar.to.as_str(),
                ar.label.as_deref(),
                ar.dashed
            ),
            ("a", "b", Some("2 h"), true)
        );
        assert!(arrow_line("[x]{.note}").is_none() && arrow_line("text").is_none());
        let block = Shapes {
            shapes: vec![
                s.clone(),
                Shape {
                    id: "b".into(),
                    kind: "rect".into(),
                    ..Default::default()
                },
            ],
            arrows: vec![ar],
        };
        // the JSON reads back to the same JSON (places rounded to 4 places)
        let back = Shapes::from_json(&block.json());
        assert_eq!(back.json(), block.json());
        assert_eq!(
            (back.shapes[1].kind.as_str(), back.arrows.len()),
            ("rect", 1)
        );
        // the unplaced box goes in a row below `top`
        let p = block.placed(0.05, 0.3, 0.9);
        assert!((p[1].2 - 0.3).abs() < 1e-9 && p[1].1 >= 0.05);
        assert!(block.row_bottom(0.05, 0.3, 0.9) > 0.3);
    }

    #[test]
    fn arrows_leave_the_facing_sides() {
        let a = (0.0, 0.0, 2.0, 1.0);
        let b = (4.0, 0.0, 2.0, 1.0);
        let (p, q) = arrow_ends(a, b);
        assert_eq!((p, q), ((2.0, 0.5), (4.0, 0.5)));
        assert_eq!((side(a, p), side(b, q)), (3, 1));
        let c = (0.0, 3.0, 2.0, 1.0);
        let (p, q) = arrow_ends(a, c);
        assert_eq!((side(a, p), side(c, q)), (2, 0));
    }
}
