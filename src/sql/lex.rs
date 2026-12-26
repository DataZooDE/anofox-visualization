//! A small, total (never-panicking) SQL lexer shared by every piece of SQL
//! surgery in the crate: statement splitting, select-list item splitting,
//! top-level keyword detection, comment stripping and `::ROLE` detection.
//!
//! It understands DuckDB/Postgres lexical structure well enough that `;`,
//! `,`, `--`, `/*`, `::` and keywords inside literals or comments are never
//! mistaken for structure:
//!
//! - `'single quoted'` strings with `''` escapes (spanning lines),
//! - `E'…'` strings with backslash escapes,
//! - `"double quoted"` identifiers with `""` escapes,
//! - `$$ … $$` and `$tag$ … $tag$` dollar-quoted strings,
//! - `-- line` comments and nested `/* block */` comments.
//!
//! Unterminated literals/comments simply run to the end of the input.

/// Token category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokKind {
    /// Identifier or keyword (`select`, `my_col`, `É`).
    Word,
    /// Numeric literal (`1`, `2.5e3`, `.5`).
    Number,
    /// `"quoted identifier"`.
    QuotedIdent,
    /// `'string'` or `E'string'`.
    String,
    /// `$$…$$` / `$tag$…$tag$`.
    DollarString,
    /// `-- …` up to (not including) the newline.
    LineComment,
    /// `/* … */` (nesting supported).
    BlockComment,
    /// Spaces, tabs, newlines.
    Whitespace,
    /// Any other single character (`(`, `)`, `,`, `;`, `:`, `*`, …).
    Punct,
}

/// A token: its kind and byte range in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The token's source text.
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
    /// Comment or whitespace (no syntactic meaning).
    pub fn is_trivia(&self) -> bool {
        matches!(
            self.kind,
            TokKind::Whitespace | TokKind::LineComment | TokKind::BlockComment
        )
    }
    /// A `Punct` token equal to `c`.
    pub fn is_punct(&self, src: &str, c: char) -> bool {
        self.kind == TokKind::Punct && self.text(src).starts_with(c)
    }
    /// A `Word` token equal (case-insensitively) to `kw`.
    pub fn is_word(&self, src: &str, kw: &str) -> bool {
        self.kind == TokKind::Word && self.text(src).eq_ignore_ascii_case(kw)
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}
fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Tokenize `src` completely. Concatenating every token's text reproduces the
/// input exactly.
pub fn tokenize(src: &str) -> Vec<Token> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let n = chars.len();
    let pos = |i: usize| if i < n { chars[i].0 } else { src.len() };
    let at = |i: usize| chars.get(i).map(|c| c.1);
    let mut out = Vec::new();
    let mut i = 0usize;
    // Scan a quoted run starting after the opening quote at `i`; `q` is the
    // quote char, doubled to escape; `backslash` enables `\x` escapes.
    let quoted = |mut i: usize, q: char, backslash: bool| -> usize {
        while i < n {
            let c = chars[i].1;
            if backslash && c == '\\' {
                i += 2;
                continue;
            }
            if c == q {
                if at(i + 1) == Some(q) {
                    i += 2;
                    continue;
                }
                return i + 1;
            }
            i += 1;
        }
        n
    };
    while i < n {
        let c = chars[i].1;
        let start = i;
        let kind;
        if c.is_whitespace() {
            while i < n && chars[i].1.is_whitespace() {
                i += 1;
            }
            kind = TokKind::Whitespace;
        } else if c == '-' && at(i + 1) == Some('-') {
            // DuckDB also ends a `--` comment at a lone CR, not only LF
            // (`SELECT 1 --c\r, 2 AS after` has `after` as a real column).
            while i < n && chars[i].1 != '\n' && chars[i].1 != '\r' {
                i += 1;
            }
            kind = TokKind::LineComment;
        } else if c == '/' && at(i + 1) == Some('*') {
            i += 2;
            let mut depth = 1;
            while i < n && depth > 0 {
                if chars[i].1 == '/' && at(i + 1) == Some('*') {
                    depth += 1;
                    i += 2;
                } else if chars[i].1 == '*' && at(i + 1) == Some('/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            i = i.min(n);
            kind = TokKind::BlockComment;
        } else if c == '\'' {
            i = quoted(i + 1, '\'', false);
            kind = TokKind::String;
        } else if (c == 'E' || c == 'e') && at(i + 1) == Some('\'') {
            i = quoted(i + 2, '\'', true);
            kind = TokKind::String;
        } else if c == '"' {
            i = quoted(i + 1, '"', false);
            kind = TokKind::QuotedIdent;
        } else if c == '$' && dollar_tag_end(&chars, i).is_some() {
            let tag_end = dollar_tag_end(&chars, i).unwrap_or(i + 1);
            let tag: String = chars[i..=tag_end].iter().map(|c| c.1).collect();
            let tag_len = tag_end + 1 - i;
            i = tag_end + 1;
            // Find the closing tag.
            let mut found = n;
            let mut j = i;
            while j + tag_len <= n {
                if chars[j].1 == '$' && chars[j..j + tag_len].iter().map(|c| c.1).eq(tag.chars()) {
                    found = j + tag_len;
                    break;
                }
                j += 1;
            }
            i = found;
            kind = TokKind::DollarString;
        } else if is_ident_start(c) {
            while i < n && is_ident_char(chars[i].1) {
                i += 1;
            }
            kind = TokKind::Word;
        } else if c.is_ascii_digit() || (c == '.' && at(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            while i < n {
                let d = chars[i].1;
                if d.is_ascii_digit() || d == '.' || d == '_' {
                    i += 1;
                } else if (d == 'e' || d == 'E')
                    && at(i + 1).is_some_and(|x| x.is_ascii_digit() || x == '+' || x == '-')
                {
                    i += 2;
                } else {
                    break;
                }
            }
            i = i.min(n);
            kind = TokKind::Number;
        } else {
            i += 1;
            kind = TokKind::Punct;
        }
        out.push(Token {
            kind,
            start: pos(start),
            end: pos(i),
        });
    }
    out
}

/// The literal or comment `src` ends inside, if any: what it is and the
/// byte offset it starts at. [`tokenize`] lets an unterminated one run to the
/// end of the input, so only the last token can be one. Sent as is, such a
/// statement leaves the DuckDB CLI waiting for the closing quote (#857).
pub fn unterminated(src: &str) -> Option<(&'static str, usize)> {
    let t = *tokenize(src).last()?;
    let text = t.text(src);
    // A quoted run (after its opening quote) ends at an undoubled `q`.
    let closes = |body: &str, q: char, backslash: bool| {
        let mut it = body.chars().peekable();
        while let Some(c) = it.next() {
            if backslash && c == '\\' {
                it.next();
            } else if c == q {
                if it.peek() != Some(&q) {
                    return true;
                }
                it.next();
            }
        }
        false
    };
    let open = match t.kind {
        TokKind::String if text.starts_with('\'') => !closes(&text[1..], '\'', false),
        TokKind::String => !closes(&text[2..], '\'', true),
        TokKind::QuotedIdent => !closes(&text[1..], '"', false),
        TokKind::DollarString => {
            let tag = &text[..=text[1..].find('$').map_or(0, |j| j + 1)];
            text.len() < 2 * tag.len() || !text.ends_with(tag)
        }
        TokKind::BlockComment => {
            let (b, mut depth, mut i) = (text.as_bytes(), 0i32, 0usize);
            while i + 1 < b.len() {
                match (b[i], b[i + 1]) {
                    (b'/', b'*') => depth += 1,
                    (b'*', b'/') => depth -= 1,
                    _ => {
                        i += 1;
                        continue;
                    }
                }
                i += 2;
            }
            depth > 0
        }
        _ => false,
    };
    let what = match t.kind {
        TokKind::QuotedIdent => "quoted identifier",
        TokKind::BlockComment => "block comment",
        _ => "string",
    };
    open.then_some((what, t.start))
}

/// If `chars[i]` opens a dollar quote (`$$` or `$tag$`), the index of the
/// closing `$` of the opening delimiter.
fn dollar_tag_end(chars: &[(usize, char)], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if chars.get(j).is_some_and(|c| c.1.is_ascii_digit()) {
        return None; // `$1` is a parameter
    }
    while let Some(&(_, c)) = chars.get(j) {
        if c == '$' {
            return Some(j);
        }
        if !(c.is_alphanumeric() || c == '_') {
            return None;
        }
        j += 1;
    }
    None
}

/// Remove `--` and `/* */` comments (outside literals). Line comments are
/// dropped up to the newline (kept); block comments become one space.
pub fn strip_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for t in tokenize(sql) {
        match t.kind {
            TokKind::LineComment => {}
            TokKind::BlockComment => out.push(' '),
            _ => out.push_str(t.text(sql)),
        }
    }
    out
}

/// Split `sql` on a top-level separator character (outside literals and
/// comments, at bracket depth 0 for `,`; `;` splits at any depth).
fn split_on(sql: &str, sep: char, depth_aware: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut last = 0usize;
    for t in tokenize(sql) {
        if t.kind != TokKind::Punct {
            continue;
        }
        let c = t.text(sql).chars().next().unwrap_or(' ');
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == sep && (!depth_aware || depth == 0) {
            out.push(sql[last..t.start].to_string());
            last = t.end;
        }
    }
    let tail = &sql[last..];
    if !tail.trim().is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// Split a script into statements on `;` outside literals and comments.
pub fn split_statements(sql: &str) -> Vec<String> {
    split_on(sql, ';', false)
}

/// Byte spans `(start, end)` in `sql` of the statements
/// `split_statements(strip_comments(sql))` yields, empty ones left out (so
/// the n-th span is statement n of [`crate::sql::plan`]): from the first to
/// the end of the last token that is not a comment or whitespace.
pub fn statement_spans(sql: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut span: Option<(usize, usize)> = None;
    for t in tokenize(sql) {
        if t.is_punct(sql, ';') {
            out.extend(span.take());
        } else if !t.is_trivia() {
            span = Some((span.map_or(t.start, |s| s.0), t.end));
        }
    }
    out.extend(span);
    out
}

/// Split a select list (or any comma list) on top-level commas — outside
/// literals/comments and `()`/`[]`/`{}` nesting.
pub fn split_top_commas(s: &str) -> Vec<String> {
    split_on(s, ',', true)
}

/// Byte offset of the first `kw` keyword (a whole `Word`, case-insensitive) at
/// bracket depth 0 and outside literals/comments, at or after byte `from`.
pub fn find_top_level_keyword(s: &str, kw: &str, from: usize) -> Option<usize> {
    find_top_level_any(s, &[kw], from).map(|(p, _)| p)
}

/// Like [`find_top_level_keyword`] for several keywords: the first match and
/// which keyword it was.
pub fn find_top_level_any<'k>(s: &str, kws: &[&'k str], from: usize) -> Option<(usize, &'k str)> {
    let mut depth = 0i32;
    // The two previous significant tokens: a word right after `::` is a cast
    // type / role (`'x'::GROUP`), never a clause keyword.
    let mut prev: [Option<Token>; 2] = [None, None];
    for t in tokenize(s) {
        if t.is_trivia() {
            continue;
        }
        let after_cast = matches!(prev, [Some(a), Some(b)]
            if a.is_punct(s, ':') && b.is_punct(s, ':') && a.end == b.start);
        // `a IS [NOT] DISTINCT FROM b` is an operator
        let distinct = matches!(prev, [Some(a), Some(b)]
            if (a.is_word(s, "IS") || a.is_word(s, "NOT")) && b.is_word(s, "DISTINCT"));
        let operator = distinct && t.is_word(s, "FROM");
        match t.kind {
            TokKind::Punct => match t.text(s) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                _ => {}
            },
            TokKind::Word if depth == 0 && t.start >= from && !after_cast && !operator => {
                if let Some(k) = kws.iter().find(|k| t.is_word(s, k)) {
                    return Some((t.start, k));
                }
            }
            _ => {}
        }
        prev = [prev[1], Some(t)];
    }
    None
}

/// The first keyword of a statement (uppercased), skipping comments,
/// whitespace and opening parentheses — e.g. `SELECT`, `WITH`, `CREATE`.
pub fn first_keyword(sql: &str) -> Option<String> {
    tokenize(sql)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .find(|t| !t.is_punct(sql, '('))
        .filter(|t| t.kind == TokKind::Word)
        .map(|t| t.text(sql).to_ascii_uppercase())
}

/// If `item` ends in a `::TOKEN` cast (a bare word; whitespace allowed around
/// `::`), return `(expression before the cast, token)`. `x::DECIMAL(10,2)`
/// or `x::INT[]` end in punctuation and return `None`.
pub fn trailing_cast(item: &str) -> Option<(&str, &str)> {
    let toks: Vec<Token> = tokenize(item)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    let k = toks.len();
    if k < 4 {
        return None; // need at least `expr : : WORD`
    }
    let (w, c2, c1) = (toks[k - 1], toks[k - 2], toks[k - 3]);
    if w.kind == TokKind::Word
        && c2.is_punct(item, ':')
        && c1.is_punct(item, ':')
        && c1.end == c2.start
    {
        Some((item[..c1.start].trim(), w.text(item)))
    } else {
        None
    }
}

/// Split a trailing top-level `AS alias` (bare or `"quoted"`) off an
/// expression: `(core, Some(alias))`. `CAST(x AS INT)` keeps its inner `AS`.
pub fn trailing_alias(expr: &str) -> (&str, Option<String>) {
    let toks: Vec<Token> = tokenize(expr)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    let k = toks.len();
    if k < 3 {
        return (expr, None);
    }
    let (alias, as_kw) = (toks[k - 1], toks[k - 2]);
    if !as_kw.is_word(expr, "AS") {
        return (expr, None);
    }
    let name = match alias.kind {
        TokKind::Word => alias.text(expr).to_string(),
        TokKind::QuotedIdent => {
            let t = alias.text(expr);
            let inner = t.strip_prefix('"').unwrap_or(t);
            let inner = inner.strip_suffix('"').unwrap_or(inner);
            inner.replace("\"\"", "\"")
        }
        _ => return (expr, None),
    };
    // `AS` must sit at bracket depth 0 (it always does when the alias is the
    // final token of a balanced item, but stay defensive).
    let mut depth = 0i32;
    for t in &toks[..k - 2] {
        if t.kind == TokKind::Punct {
            match t.text(expr) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                _ => {}
            }
        }
    }
    let core = expr[..as_kw.start].trim_end();
    if depth != 0 || core.is_empty() || name.is_empty() {
        return (expr, None);
    }
    (core, Some(name))
}

/// The tokens of `sql` without whitespace and comments.
pub(crate) fn code_tokens(sql: &str) -> Vec<Token> {
    tokenize(sql)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect()
}

/// The name DuckDB gives a column selected as `expr`: that of the column it
/// names (`margin`, `s.margin`, `(margin)`), or an alias without an `AS name`
/// (`cost margin`, `margin: cost`, `cost AS 'margin'`). `None`: its text, as
/// for `margin + 1`.
pub(crate) fn column_name(expr: &str) -> Option<String> {
    /// What stands before an operand, and what ends an expression: no aliases.
    const BEFORE: &[&str] = &[
        "and", "or", "not", "in", "is", "like", "ilike", "glob", "to", "when", "then", "else",
        "from", "collate",
    ];
    const ENDS: &[&str] = &[
        "end",
        "null",
        "true",
        "false",
        "isnull",
        "notnull",
        "precision",
    ];
    /// `INTERVAL 1 day`, `… 2 weeks`
    const UNITS: &[&str] = &[
        "microsecond",
        "millisecond",
        "second",
        "minute",
        "hour",
        "day",
        "week",
        "month",
        "quarter",
        "year",
        "decade",
        "century",
        "centurie",
        "millennium",
        "millennia",
    ];
    let toks = code_tokens(expr);
    let punct = |t: &Token, c: char| t.is_punct(expr, c);
    let any = |t: &Token, words: &[&str]| words.iter().any(|w| t.is_word(expr, w));
    let ident = |t: &Token| simple_ident(t.text(expr));
    let open = toks.iter().take_while(|t| punct(t, '(')).count();
    let path = toks.get(open..toks.len().saturating_sub(open))?;
    let closed = toks[open + path.len()..].iter().all(|t| punct(t, ')'));
    let dotted = path
        .chunks(2)
        .all(|c| ident(&c[0]).is_some() && c.get(1).is_none_or(|t| punct(t, '.')));
    if closed && dotted && path.len() % 2 == 1 {
        return ident(path.last()?);
    }
    if let [name, colon, next, ..] = toks.as_slice() {
        if punct(colon, ':') && !punct(next, ':') {
            return ident(name);
        }
    }
    let [.., before, last] = toks.as_slice() else {
        return None;
    };
    if before.is_word(expr, "as") {
        return string_text(expr, last);
    }
    // `TIMESTAMP WITH TIME ZONE`
    let zone = before.is_word(expr, "time") && last.is_word(expr, "zone");
    // `sum(x) OVER w` names a window, `ts AT TIME ZONE tz` a zone
    let two_before = toks.len().checked_sub(3).map(|i| &toks[i]);
    let operand = two_before.is_some_and(|t| {
        (punct(t, ')') && before.is_word(expr, "over"))
            || (t.is_word(expr, "time") && before.is_word(expr, "zone"))
    });
    let value = match before.kind {
        TokKind::Punct => [')', ']', '}'].iter().any(|c| punct(before, *c)),
        _ => !zone && !any(before, BEFORE),
    };
    let name = ident(last).filter(|_| value && !operand && !any(last, ENDS))?;
    let unit = name.to_lowercase();
    let unit = last.kind == TokKind::Word && UNITS.contains(&unit.trim_end_matches('s'));
    (!unit).then_some(name)
}

/// The text of a string literal: `'…'`, `E'…'`, `$$…$$`. `None` when it has
/// `\` escapes.
pub(crate) fn string_text(sql: &str, t: &Token) -> Option<String> {
    let s = t.text(sql);
    match t.kind {
        TokKind::String => {
            let plain = match s.strip_prefix(['e', 'E']) {
                Some(rest) if rest.contains('\\') => return None,
                Some(rest) => rest,
                None => s,
            };
            let inner = plain.strip_prefix('\'')?.strip_suffix('\'')?;
            Some(inner.replace("''", "'"))
        }
        TokKind::DollarString => {
            let tag = &s[..s[1..].find('$')? + 2];
            Some(s.strip_prefix(tag)?.strip_suffix(tag)?.to_string())
        }
        _ => None,
    }
}

/// `Some(name)` if `s` is exactly one bare or quoted identifier.
pub fn simple_ident(s: &str) -> Option<String> {
    let toks: Vec<Token> = tokenize(s).into_iter().filter(|t| !t.is_trivia()).collect();
    match toks.as_slice() {
        [t] if t.kind == TokKind::Word => Some(t.text(s).to_string()),
        [t] if t.kind == TokKind::QuotedIdent => {
            let x = t.text(s);
            let x = x.strip_prefix('"').unwrap_or(x);
            Some(x.strip_suffix('"').unwrap_or(x).replace("\"\"", "\""))
        }
        _ => None,
    }
}

/// A select-list item that expands to several columns (`*`, `t.*`,
/// `* EXCLUDE (…)`, `COLUMNS(…)`) — passed through unaliased.
pub fn is_star_item(item: &str) -> bool {
    let toks: Vec<Token> = tokenize(item)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    match toks.first() {
        Some(t) if t.is_punct(item, '*') => true,
        Some(t) if t.is_word(item, "COLUMNS") => toks.get(1).is_some_and(|p| p.is_punct(item, '(')),
        Some(_) => {
            // qualifier.* (optionally followed by EXCLUDE/REPLACE …)
            toks.windows(2)
                .any(|w| w[0].is_punct(item, '.') && w[1].is_punct(item, '*'))
                && toks.iter().take_while(|t| !t.is_punct(item, '*')).all(|t| {
                    matches!(t.kind, TokKind::Word | TokKind::QuotedIdent) || t.is_punct(item, '.')
                })
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_unterminated_literal_or_comment() {
        for ok in [
            "SELECT 'a';",
            "SELECT 'it''s';",
            "SELECT '';",
            "SELECT E'a\\'b';",
            "SELECT \"x\"\"y\";",
            "SELECT $$a$$, $t$b$t$;",
            "SELECT 1 /* a /* b */ c */;",
            "SELECT 1 -- 'no",
            "",
        ] {
            assert_eq!(unterminated(ok), None, "{ok}");
        }
        // #857: an unescaped apostrophe flips quote parity to the end.
        let s = "SELECT 'the quarter's orders'::INFO;\nSELECT 1;";
        assert_eq!(
            unterminated(s),
            Some(("string", s.find("'::INFO").unwrap()))
        );
        assert_eq!(unterminated("SELECT 'it''"), Some(("string", 7)));
        assert_eq!(unterminated("SELECT E'a\\'"), Some(("string", 7)));
        assert_eq!(unterminated("SELECT \"x"), Some(("quoted identifier", 7)));
        assert_eq!(unterminated("SELECT $t$b$"), Some(("string", 7)));
        assert_eq!(
            unterminated("SELECT 1 /* a /* b */"),
            Some(("block comment", 9))
        );
    }

    #[test]
    fn distinct_from_is_an_operator_and_distinct_a_name() {
        for (sql, clause) in [
            ("SELECT a IS DISTINCT FROM b FROM t", "FROM t"),
            ("SELECT a IS NOT DISTINCT FROM b FROM t", "FROM t"),
            ("SELECT count(DISTINCT a) AS distinct FROM t", "FROM t"),
            ("SELECT s.distinct FROM t s", "FROM t s"),
        ] {
            let at = find_top_level_keyword(sql, "FROM", 0).unwrap();
            assert_eq!(&sql[at..], clause, "{sql}");
        }
    }

    #[test]
    fn a_window_or_time_zone_is_no_column_name() {
        for (expr, name) in [
            ("sum(x) OVER w", None),
            ("sum(x) FILTER (x > 0) OVER w", None),
            ("ts AT TIME ZONE tz", None),
            ("sum(x) OVER w total", Some("total")),
            ("ts AT TIME ZONE tz local_ts", Some("local_ts")),
            ("over w", Some("w")),
            ("zone z", Some("z")),
        ] {
            assert_eq!(column_name(expr).as_deref(), name, "{expr}");
        }
    }

    #[test]
    fn round_trips_and_never_panics() {
        for s in [
            "",
            "'",
            "\"",
            "$$",
            "$a$",
            "/*",
            "--",
            "E'\\",
            "é'ü",
            "a::",
            "::",
            "1e",
            ".5",
            "$1",
            "SELECT 'a''b' -- c\n/* d /* e */ f */ ;",
        ] {
            let toks = tokenize(s);
            let joined: String = toks.iter().map(|t| t.text(s)).collect();
            assert_eq!(joined, s);
        }
    }

    /// DuckDB ends a `--` comment at a lone CR too, not only LF: `SELECT 1
    /// --c\r, 2 AS after` has `after` as a real column. The lexer must agree,
    /// so `deps` (and `strip_comments`) never hide code DuckDB actually runs
    /// (security review of #210/#222).
    #[test]
    fn a_line_comment_ends_at_a_lone_cr_too() {
        let s = "SELECT 1 --c\r, 2 AS after_cr";
        let toks = tokenize(s);
        let joined: String = toks.iter().map(|t| t.text(s)).collect();
        assert_eq!(joined, s, "round-trips");
        let kinds: Vec<(TokKind, &str)> = toks
            .iter()
            .filter(|t| !matches!(t.kind, TokKind::Whitespace))
            .map(|t| (t.kind, t.text(s)))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (TokKind::Word, "SELECT"),
                (TokKind::Number, "1"),
                (TokKind::LineComment, "--c"),
                (TokKind::Punct, ","),
                (TokKind::Number, "2"),
                (TokKind::Word, "AS"),
                (TokKind::Word, "after_cr"),
            ]
        );
        // CRLF still works as one comment ending at the CR (the LF is
        // ordinary trailing whitespace, same as today).
        let crlf = "SELECT 1 --c\r\n, 2";
        assert_eq!(
            tokenize(crlf)
                .into_iter()
                .find(|t| t.kind == TokKind::LineComment)
                .map(|t| t.text(crlf)),
            Some("--c")
        );
    }
}
