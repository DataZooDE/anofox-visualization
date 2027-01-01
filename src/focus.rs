//! `::FOCUS` (#1638): many lines, a few of them named. A series with a true
//! value in the column keeps a palette colour and its legend entry; the
//! others are drawn in grey behind them, all of them (the category cap does
//! not apply) and named on hover.

use crate::{Column, Kind, Role, Value};

/// Chart kinds that read `::FOCUS`.
pub(crate) fn reads(kind: Kind) -> bool {
    matches!(kind, Kind::Line | Kind::LinePercent | Kind::Step)
}

/// The focused series, sorted. `None` when the chart has no focus: no such
/// column (or only NULLs, a `highlight` not given), no series, another kind
/// of chart. Empty when no row is marked: every line is grey.
pub(crate) fn levels(cols: &[Column]) -> Option<Vec<String>> {
    let kind = cols.iter().find_map(|c| match c.role {
        Role::Value(k) => Some(k),
        _ => None,
    })?;
    let find = |r: Role| cols.iter().find(|c| c.role == r);
    let (mark, cat) = (find(Role::Focus)?, find(Role::Category)?);
    if !reads(kind) || mark.values.iter().all(|v| *v == Value::Na) {
        return None;
    }
    let mut on: Vec<String> = mark
        .values
        .iter()
        .zip(&cat.values)
        .filter(|(m, _)| crate::figure::truthy(m))
        .map(|(_, c)| crate::value_str(c))
        .collect();
    on.sort_unstable();
    on.dedup();
    Some(on)
}

/// The rows with the focused series last: lines are drawn in row order, so
/// these lie on top.
pub(crate) fn on_top(mut cols: Vec<Column>, on: &[String]) -> Vec<Column> {
    let Some(cat) = cols.iter().find(|c| c.role == Role::Category) else {
        return cols;
    };
    let (top, mut order): (Vec<usize>, Vec<usize>) =
        (0..cat.values.len()).partition(|&i| on.contains(&crate::value_str(&cat.values[i])));
    order.extend(top);
    for c in &mut cols {
        if c.values.len() == order.len() {
            c.values = order.iter().map(|&i| c.values[i].clone()).collect();
        }
    }
    cols
}

#[cfg(test)]
mod tests {
    use crate::theme::{default_set, Variant};

    /// As drawn: the dark variant rewrites greys it doesn't know.
    #[test]
    fn the_grey_is_nearer_the_card_than_the_text() {
        let lum = |c: (u8, u8, u8)| (c.0 as i32 + c.1 as i32 + c.2 as i32) / 3;
        for v in [Variant::Light, Variant::Dark] {
            let t = default_set().pick(v);
            let g = t.focus_grey();
            let (card, ink) = (lum(g) - lum(t.colors.card), lum(g) - lum(t.colors.ink));
            assert!(
                card.abs() >= 25 && 2 * card.abs() < ink.abs(),
                "{v:?}: {g:?}"
            );
            let svg = format!("<path stroke=\"#{:02X}{:02X}{:02X}\"/>", g.0, g.1, g.2);
            assert_eq!(t.finish_svg(svg.clone()), svg, "{v:?}");
        }
    }
}
