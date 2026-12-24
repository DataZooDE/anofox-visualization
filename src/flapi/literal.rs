//! Rows of a constant statement, without a database.
//!
//! flAPI runs no query for a `::BUTTONS` list, a `::COL` or a `::TITLE` of its
//! own: the plan carries their rows. They are read here from the statement's
//! text: literals, `||` of strings, and columns of one `(VALUES …) t(a, b)`,
//! with an `ORDER BY` whose keys all differ. Everything else is "not constant"
//! (`None`); nothing is guessed. `tests/flapi_literal_1576.rs` compares every
//! accepted statement of the example dashboards with DuckDB.

use crate::sql::lex::{tokenize, TokKind, Token};
use serde_json::{Map, Number, Value as Json};
use std::cmp::Ordering;

/// What a column holds: two kinds in one `VALUES` column would be cast by
/// DuckDB to a common type, so such a list is refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Null,
    Number,
    Text,
    Bool,
    Date,
}

#[derive(Clone, Debug)]
struct Cell {
    kind: Kind,
    json: Json,
}

impl Cell {
    fn text(s: String) -> Cell {
        Cell {
            kind: Kind::Text,
            json: Json::String(s),
        }
    }
}

/// The rows of `sql` when they can be read from its text alone, else `None`.
pub fn rows(sql: &str) -> Option<Vec<Map<String, Json>>> {
    let mut p = Parser {
        sql,
        toks: tokenize(sql)
            .into_iter()
            .filter(|t| !t.is_trivia())
            .collect(),
        at: 0,
    };
    p.word("select").then_some(())?;
    let items = p.items()?;
    let table = if p.word("from") {
        p.table()?
    } else {
        Table {
            name: String::new(),
            cols: Vec::new(),
            rows: vec![Vec::new()],
        }
    };
    let mut out: Vec<Row> = Vec::new();
    for (n, row) in table.rows.iter().enumerate() {
        let cells: Option<Vec<Cell>> = items.iter().map(|i| table.eval(&i.expr, row)).collect();
        out.push((cells?, n));
    }
    if p.word("order") {
        p.word("by").then_some(())?;
        let keys = p.order_keys()?;
        sort(&mut out, &items, &table, &keys)?;
    }
    p.punct(';');
    if p.at != p.toks.len() {
        return None;
    }
    out.into_iter()
        .map(|(cells, _)| {
            let mut row = Map::new();
            for (item, cell) in items.iter().zip(cells) {
                row.insert(item.name.clone(), cell.json);
            }
            // two columns of one name (in any case) would be renamed
            let mut names: Vec<String> = row.keys().map(|k| k.to_lowercase()).collect();
            names.sort();
            names.dedup();
            (names.len() == items.len()).then_some(row)
        })
        .collect()
}

/// A result row: its cells and the `VALUES` row it comes from.
type Row = (Vec<Cell>, usize);

struct Item {
    expr: Expr,
    name: String,
}

enum Expr {
    Cell(Cell),
    /// A column of the `VALUES` list, optionally qualified by its table.
    Column(Option<String>, String),
}

struct Table {
    name: String,
    cols: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

impl Table {
    fn column(&self, table: &Option<String>, name: &str) -> Option<usize> {
        if table
            .as_ref()
            .is_some_and(|t| !t.eq_ignore_ascii_case(&self.name))
        {
            return None;
        }
        let mut hits = self
            .cols
            .iter()
            .enumerate()
            .filter(|(_, c)| c.to_lowercase() == name.to_lowercase());
        let (i, _) = hits.next()?;
        hits.next().is_none().then_some(i)
    }

    fn eval(&self, e: &Expr, row: &[Cell]) -> Option<Cell> {
        match e {
            Expr::Cell(c) => Some(c.clone()),
            Expr::Column(t, n) => row.get(self.column(t, n)?).cloned(),
        }
    }
}

enum Key {
    Position(usize),
    Column(Option<String>, String),
}

/// Sort by keys that order the rows completely; `None` when two rows tie or
/// a key is NULL (their order is DuckDB's own business).
fn sort(rows: &mut [Row], items: &[Item], table: &Table, keys: &[(Key, bool)]) -> Option<()> {
    let mut keyed: Vec<(Vec<Cell>, Row)> = Vec::new();
    for (cells, n) in rows.iter() {
        let mut k = Vec::new();
        for (key, _) in keys {
            let cell = match key {
                Key::Position(p) => cells.get(p.checked_sub(1)?)?.clone(),
                // a select-list alias comes before a source column
                Key::Column(t, name) => match items
                    .iter()
                    .position(|i| t.is_none() && i.name.to_lowercase() == name.to_lowercase())
                {
                    Some(i) => cells[i].clone(),
                    None => table.rows[*n].get(table.column(t, name)?)?.clone(),
                },
            };
            if cell.kind == Kind::Null {
                return None;
            }
            k.push(cell);
        }
        keyed.push((k, (cells.clone(), *n)));
    }
    let cmp = |a: &[Cell], b: &[Cell]| {
        keys.iter()
            .zip(a.iter().zip(b))
            .map(|((_, desc), (x, y))| {
                let o = match (&x.json, &y.json) {
                    (Json::Number(x), Json::Number(y)) => x
                        .as_f64()
                        .partial_cmp(&y.as_f64())
                        .unwrap_or(Ordering::Equal),
                    (Json::String(x), Json::String(y)) => x.cmp(y),
                    (Json::Bool(x), Json::Bool(y)) => x.cmp(y),
                    _ => Ordering::Equal,
                };
                if *desc {
                    o.reverse()
                } else {
                    o
                }
            })
            .find(|o| *o != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    };
    keyed.sort_by(|a, b| cmp(&a.0, &b.0));
    if keyed
        .windows(2)
        .any(|w| cmp(&w[0].0, &w[1].0) == Ordering::Equal)
    {
        return None;
    }
    for (slot, (_, row)) in rows.iter_mut().zip(keyed) {
        *slot = row;
    }
    Some(())
}

struct Parser<'a> {
    sql: &'a str,
    toks: Vec<Token>,
    at: usize,
}

impl Parser<'_> {
    fn peek_word(&self, w: &str) -> bool {
        self.toks
            .get(self.at)
            .is_some_and(|t| t.is_word(self.sql, w))
    }

    fn word(&mut self, w: &str) -> bool {
        let hit = self.peek_word(w);
        self.at += usize::from(hit);
        hit
    }

    fn punct(&mut self, c: char) -> bool {
        let hit = self
            .toks
            .get(self.at)
            .is_some_and(|t| t.is_punct(self.sql, c));
        self.at += usize::from(hit);
        hit
    }

    /// `a::b` or `a || b`: two characters written together.
    fn pair(&mut self, c: char) -> bool {
        let hit = match (self.toks.get(self.at), self.toks.get(self.at + 1)) {
            (Some(a), Some(b)) => {
                a.is_punct(self.sql, c) && b.is_punct(self.sql, c) && a.end == b.start
            }
            _ => false,
        };
        self.at += 2 * usize::from(hit);
        hit
    }

    fn ident(&mut self) -> Option<String> {
        let t = self.toks.get(self.at)?;
        let s = t.text(self.sql);
        let name = match t.kind {
            TokKind::Word if !RESERVED.contains(&s.to_ascii_lowercase().as_str()) => s.to_string(),
            TokKind::QuotedIdent if s.len() > 2 && s.ends_with('"') => {
                s[1..s.len() - 1].replace("\"\"", "\"")
            }
            _ => return None,
        };
        self.at += 1;
        Some(name)
    }

    fn items(&mut self) -> Option<Vec<Item>> {
        let mut out = Vec::new();
        loop {
            let expr = self.expr()?;
            let named = self.word("as");
            let name = match (self.ident(), &expr) {
                (Some(n), _) => n,
                (None, Expr::Column(_, n)) if !named => n.clone(),
                _ => return None,
            };
            out.push(Item { expr, name });
            if !self.punct(',') {
                return Some(out);
            }
        }
    }

    fn expr(&mut self) -> Option<Expr> {
        if let Some(cell) = self.cell() {
            return Some(Expr::Cell(cell));
        }
        let first = self.ident()?;
        if self.punct('.') {
            return Some(Expr::Column(Some(first), self.ident()?));
        }
        Some(Expr::Column(None, first))
    }

    /// A constant; the position is kept when there is none.
    fn cell(&mut self) -> Option<Cell> {
        let start = self.at;
        let cell = self.concat();
        if cell.is_none() {
            self.at = start;
        }
        cell
    }

    fn concat(&mut self) -> Option<Cell> {
        let mut cell = self.cast()?;
        while self.pair('|') {
            let right = self.cast()?;
            match (&cell.json, &right.json) {
                (Json::String(a), Json::String(b))
                    if cell.kind == Kind::Text && right.kind == Kind::Text =>
                {
                    cell = Cell::text(format!("{a}{b}"));
                }
                _ => return None,
            }
        }
        Some(cell)
    }

    /// A literal and the casts that leave it as it is.
    fn cast(&mut self) -> Option<Cell> {
        let cell = self.literal()?;
        while self.pair(':') {
            let text = self.word("varchar") || self.word("text");
            if !text || cell.kind != Kind::Text {
                return None;
            }
        }
        Some(cell)
    }

    fn literal(&mut self) -> Option<Cell> {
        if self.punct('(') {
            let cell = self.concat()?;
            return self.punct(')').then_some(cell);
        }
        if self.word("cast") {
            // the planner's own `CAST(x AS DOUBLE)` around a measure
            self.punct('(').then_some(())?;
            let cell = self.concat()?;
            let ok = self.word("as") && self.word("double") && self.punct(')');
            return (ok && matches!(cell.kind, Kind::Number | Kind::Null)).then_some(cell);
        }
        for (word, kind, json) in [
            ("null", Kind::Null, Json::Null),
            ("true", Kind::Bool, Json::Bool(true)),
            ("false", Kind::Bool, Json::Bool(false)),
        ] {
            if self.word(word) {
                return Some(Cell { kind, json });
            }
        }
        if self.word("date") {
            let day = self.string()?;
            return is_day(&day).then_some(Cell {
                kind: Kind::Date,
                json: Json::String(day),
            });
        }
        let negative = self.punct('-');
        let t = self.toks.get(self.at)?;
        if t.kind == TokKind::Number {
            let text = t.text(self.sql);
            self.at += 1;
            return number(text, negative).map(|n| Cell {
                kind: Kind::Number,
                json: Json::Number(n),
            });
        }
        if negative {
            return None;
        }
        self.string().map(Cell::text)
    }

    fn string(&mut self) -> Option<String> {
        let t = self.toks.get(self.at)?;
        let s = t.text(self.sql);
        let text = match t.kind {
            TokKind::String if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') => {
                s[1..s.len() - 1].replace("''", "'")
            }
            TokKind::DollarString => {
                let tag = &s[..s[1..].find('$')? + 2];
                s.strip_prefix(tag)?.strip_suffix(tag)?.to_string()
            }
            _ => return None,
        };
        self.at += 1;
        Some(text)
    }

    /// `(VALUES (…), …) [AS] t(a, b)`.
    fn table(&mut self) -> Option<Table> {
        let ok = self.punct('(') && self.word("values");
        ok.then_some(())?;
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        loop {
            self.punct('(').then_some(())?;
            let mut row = vec![self.cell()?];
            while self.punct(',') {
                row.push(self.cell()?);
            }
            self.punct(')').then_some(())?;
            rows.push(row);
            if !self.punct(',') {
                break;
            }
        }
        self.punct(')').then_some(())?;
        self.word("as");
        let name = self.ident()?;
        self.punct('(').then_some(())?;
        let mut cols = vec![self.ident()?];
        while self.punct(',') {
            cols.push(self.ident()?);
        }
        self.punct(')').then_some(())?;
        let one_type = (0..cols.len()).all(|c| {
            let mut kinds = rows
                .iter()
                .filter_map(|r| r.get(c))
                .map(|c| c.kind)
                .filter(|k| *k != Kind::Null);
            let first = kinds.next();
            kinds.all(|k| Some(k) == first)
        });
        (one_type && rows.iter().all(|r| r.len() == cols.len())).then_some(Table {
            name,
            cols,
            rows,
        })
    }

    fn order_keys(&mut self) -> Option<Vec<(Key, bool)>> {
        let mut out = Vec::new();
        loop {
            let t = *self.toks.get(self.at)?;
            let key = if t.kind == TokKind::Number {
                self.at += 1;
                Key::Position(t.text(self.sql).parse().ok()?)
            } else {
                match self.expr()? {
                    Expr::Column(t, n) => Key::Column(t, n),
                    Expr::Cell(_) => return None,
                }
            };
            let desc = self.word("desc");
            if !desc {
                self.word("asc");
            }
            out.push((key, desc));
            if !self.punct(',') {
                return Some(out);
            }
        }
    }
}

/// Words that are no column or alias here.
const RESERVED: &[&str] = &[
    "all", "as", "by", "case", "distinct", "from", "group", "having", "limit", "offset", "order",
    "qualify", "select", "union", "using", "values", "where", "window", "with",
];

fn number(text: &str, negative: bool) -> Option<Number> {
    let plain = text
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if !plain {
        return None;
    }
    let sign = if negative { "-" } else { "" };
    if text.bytes().all(|b| b.is_ascii_digit()) {
        // within what a JSON number keeps exactly
        let n: i64 = format!("{sign}{text}").parse().ok()?;
        return (n.unsigned_abs() <= 1 << 53).then(|| n.into());
    }
    Number::from_f64(format!("{sign}{text}").parse().ok()?)
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    let shape = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    if !shape {
        return false;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<u32>().unwrap_or(0);
    let (y, m, d) = (n(0..4), n(5..7), n(8..10));
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    y > 0 && (1..=days).contains(&d)
}
