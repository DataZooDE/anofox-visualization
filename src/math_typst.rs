//! LaTeX math as Typst math (#1551): the subset slides use — fractions,
//! sub- and superscripts, roots, Greek letters, big operators, relations,
//! `\mathcal` / `\mathbb` / `\text`, `\left` / `\right`, accents and spaces.
//! Anything else is an error, and the caller keeps its plain-text rendering.

/// A LaTeX command's Typst symbol.
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "alpha",
        "beta" => "beta",
        "gamma" => "gamma",
        "delta" => "delta",
        "epsilon" => "epsilon",
        "varepsilon" => "epsilon.alt",
        "zeta" => "zeta",
        "eta" => "eta",
        "theta" => "theta",
        "vartheta" => "theta.alt",
        "iota" => "iota",
        "kappa" => "kappa",
        "lambda" => "lambda",
        "mu" => "mu",
        "nu" => "nu",
        "xi" => "xi",
        "pi" => "pi",
        "varpi" => "pi.alt",
        "rho" => "rho",
        "varrho" => "rho.alt",
        "sigma" => "sigma",
        "varsigma" => "sigma.alt",
        "tau" => "tau",
        "upsilon" => "upsilon",
        "phi" => "phi.alt",
        "varphi" => "phi",
        "chi" => "chi",
        "psi" => "psi",
        "omega" => "omega",
        "Gamma" => "Gamma",
        "Delta" => "Delta",
        "Theta" => "Theta",
        "Lambda" => "Lambda",
        "Xi" => "Xi",
        "Pi" => "Pi",
        "Sigma" => "Sigma",
        "Upsilon" => "Upsilon",
        "Phi" => "Phi",
        "Psi" => "Psi",
        "Omega" => "Omega",
        "sum" => "sum",
        "prod" => "product",
        "int" => "integral",
        "oint" => "integral.cont",
        "infty" => "infinity",
        "partial" => "partial",
        "nabla" => "nabla",
        "sim" => "tilde.op",
        "approx" => "approx",
        "simeq" => "tilde.eq",
        "equiv" => "equiv",
        "propto" => "prop",
        "le" | "leq" => "<=",
        "ge" | "geq" => ">=",
        "ne" | "neq" => "!=",
        "ll" => "<<",
        "gg" => ">>",
        "cdot" => "dot.op",
        "times" => "times",
        "div" => "div",
        "pm" => "plus.minus",
        "mp" => "minus.plus",
        "to" | "rightarrow" => "->",
        "leftarrow" => "<-",
        "Rightarrow" => "=>",
        "Leftarrow" => "arrow.l.double",
        "leftrightarrow" => "<->",
        "Leftrightarrow" => "<=>",
        "mapsto" => "|->",
        "in" => "in",
        "notin" => "in.not",
        "subset" => "subset",
        "subseteq" => "subset.eq",
        "cup" => "union",
        "cap" => "sect",
        "forall" => "forall",
        "exists" => "exists",
        "neg" => "not",
        "land" | "wedge" => "and",
        "lor" | "vee" => "or",
        "ldots" | "dots" => "dots.h",
        "cdots" => "dots.c",
        "vdots" => "dots.v",
        "ddots" => "dots.down",
        "mid" => "divides",
        "perp" => "perp",
        "circ" => "circle.stroked.tiny",
        "star" => "star.op",
        "ast" => "ast",
        "prime" => "prime",
        "ell" => "ell",
        "hbar" => "planck.reduce",
        "emptyset" | "varnothing" => "emptyset",
        "Re" => "Re",
        "Im" => "Im",
        "langle" => "angle.l",
        "rangle" => "angle.r",
        "lfloor" => "floor.l",
        "rfloor" => "floor.r",
        "lceil" => "ceil.l",
        "rceil" => "ceil.r",
        "vert" | "lvert" | "rvert" => "|",
        "Vert" | "lVert" | "rVert" => "||",
        "quad" => "quad",
        "qquad" => "wide",
        "," => "thin",
        ":" | ">" => "med",
        ";" => "thick",
        " " => "space",
        "!" => "",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "max" => "max",
        "min" => "min",
        "arg" => "arg",
        "lim" => "lim",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "dim" => "dim",
        "ker" => "ker",
        "Pr" => "Pr",
        "deg" => "deg",
        "gcd" => "gcd",
        "{" | "lbrace" => "{",
        "}" | "rbrace" => "}",
        "%" => "%",
        "_" => "\\_",
        "&" => "&",
        "#" => "\\#",
        "$" => "\\$",
        _ => return None,
    })
}

/// One-argument commands: their Typst function.
fn wrapper(name: &str) -> Option<&'static str> {
    Some(match name {
        "mathcal" => "cal",
        "mathbb" => "bb",
        "mathbf" | "boldsymbol" | "bm" => "bold",
        "mathrm" => "upright",
        "mathit" => "italic",
        "mathsf" => "sans",
        "mathfrak" => "frak",
        "mathtt" => "mono",
        "hat" | "widehat" => "hat",
        "tilde" | "widetilde" => "tilde",
        "bar" | "overline" => "overline",
        "underline" => "underline",
        "vec" => "arrow",
        "dot" => "dot",
        "ddot" => "dot.double",
        "sqrt" => "sqrt",
        _ => return None,
    })
}

struct P<'a> {
    c: &'a [char],
    i: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }
    /// `\name` (letters, or one non-letter).
    fn command(&mut self) -> String {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.i += 1;
        }
        if self.i == start {
            if let Some(c) = self.peek() {
                self.i += 1;
                return c.to_string();
            }
        }
        self.c[start..self.i].iter().collect()
    }
    /// `{…}` as raw text (for `\text`), braces balanced.
    fn raw_group(&mut self) -> Result<String, String> {
        self.skip_space();
        if self.peek() != Some('{') {
            return Err("expected {".into());
        }
        self.i += 1;
        let (start, mut depth) = (self.i, 1);
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(self.c[start..self.i - 1].iter().collect());
                    }
                }
                _ => {}
            }
        }
        Err("unclosed {".into())
    }
    /// One argument: a `{group}` or a single token, as Typst math.
    fn arg(&mut self) -> Result<String, String> {
        self.skip_space();
        match self.peek() {
            Some('{') => {
                self.i += 1;
                let s = self.seq(Some('}'))?;
                self.i += 1;
                Ok(s)
            }
            Some(_) => self.atom(),
            None => Err("missing argument".into()),
        }
    }
    /// An argument inside a Typst call: commas and semicolons escaped.
    fn call_arg(&mut self) -> Result<String, String> {
        Ok(protect(self.arg()?.trim()))
    }
    /// One token.
    fn atom(&mut self) -> Result<String, String> {
        let c = self.peek().ok_or("unexpected end")?;
        self.i += 1;
        match c {
            '\\' => {
                let name = self.command();
                // upright letters (`\mathrm{HI}`, `\operatorname`-like) as one word
                if name == "mathrm" {
                    let save = self.i;
                    if let Ok(t) = self.raw_group() {
                        if !t.is_empty() && t.chars().all(|c| c.is_ascii_alphabetic()) {
                            return Ok(format!("upright(\"{t}\")"));
                        }
                    }
                    self.i = save;
                }
                if let Some(f) = wrapper(&name) {
                    if name == "sqrt" {
                        self.skip_space();
                        if self.peek() == Some('[') {
                            self.i += 1;
                            let close = self.c[self.i..]
                                .iter()
                                .position(|&c| c == ']')
                                .ok_or("unclosed [")?;
                            let idx: String = self.c[self.i..self.i + close].iter().collect();
                            self.i += close + 1;
                            let n = to_typst(&idx)?;
                            return Ok(format!("root({}, {})", protect(&n), self.call_arg()?));
                        }
                    }
                    return Ok(format!("{f}({})", self.call_arg()?));
                }
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let a = self.call_arg()?;
                        let b = self.call_arg()?;
                        Ok(format!("frac({a}, {b})"))
                    }
                    "binom" => {
                        let a = self.call_arg()?;
                        let b = self.call_arg()?;
                        Ok(format!("binom({a}, {b})"))
                    }
                    "text" | "textrm" | "textit" | "textbf" | "mbox" => {
                        let t = self.raw_group()?;
                        Ok(format!("\"{}\"", t.replace('\\', "").replace('"', "'")))
                    }
                    "operatorname" => {
                        let t = self.raw_group()?;
                        Ok(format!("op(\"{}\")", t.replace('"', "'")))
                    }
                    // sizes and \left / \right: Typst sizes delimiters itself
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr"
                    | "Bigl" | "Bigr" | "biggl" | "biggr" | "Biggl" | "Biggr" | "displaystyle"
                    | "textstyle" | "limits" | "nolimits" => {
                        self.skip_space();
                        // `\left.` is no delimiter
                        if self.peek() == Some('.') {
                            self.i += 1;
                        }
                        Ok(String::new())
                    }
                    n => symbol(n)
                        .map(|s| {
                            if s.is_empty() {
                                String::new()
                            } else {
                                format!("{s} ")
                            }
                        })
                        .ok_or_else(|| format!("\\{n} has no Typst form")),
                }
            }
            '{' => {
                let s = self.seq(Some('}'))?;
                self.i += 1;
                Ok(format!("({s})").replace("()", "\"\""))
            }
            '^' | '_' => {
                let a = self.arg()?;
                // a group in parentheses Typst drops; a single token as it is
                let single =
                    a.trim().chars().count() == 1 || a.trim().chars().all(|c| c.is_ascii_digit());
                Ok(if single {
                    format!("{c}{} ", a.trim())
                } else {
                    format!("{c}({}) ", a.trim())
                })
            }
            c if c.is_ascii_alphabetic() => Ok(format!("{c} ")),
            c if c.is_ascii_digit() || c == '.' => Ok(c.to_string()),
            '"' => Ok("\\\"".into()),
            '#' | '$' => Err(format!("{c} in math")),
            '&' => Err("alignment (&) is not supported".into()),
            '~' => Ok(" ".into()),
            // LaTeX's `a / b` is a slash; Typst's `/` would make a fraction
            '/' => Ok("\\/".into()),
            '\'' => Ok("'".into()),
            c => Ok(c.to_string()),
        }
    }
    /// Tokens up to `end` (not consumed) or the end.
    fn seq(&mut self, end: Option<char>) -> Result<String, String> {
        let mut out = String::new();
        loop {
            match self.peek() {
                None if end.is_none() => return Ok(out),
                None => return Err("unclosed {".into()),
                Some(c) if Some(c) == end => return Ok(out),
                Some('\\') if self.c.get(self.i + 1) == Some(&'\\') => {
                    return Err("line breaks (\\\\) are not supported".into())
                }
                Some(c) if c.is_whitespace() => {
                    self.i += 1;
                    out.push(' ');
                }
                Some(_) => {
                    let a = self.atom()?;
                    // an attachment binds to what is before it, without a space
                    if a.starts_with('^') || a.starts_with('_') {
                        let t = out.trim_end().len();
                        out.truncate(t);
                    }
                    out.push_str(&a);
                }
            }
        }
    }
}

/// Commas and semicolons at the top level of an argument escaped, so a
/// Typst call doesn't split there.
fn protect(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            '(' | '[' if !quoted => depth += 1,
            ')' | ']' if !quoted => depth -= 1,
            ',' | ';' if !quoted && depth == 0 => out.push('\\'),
            _ => {}
        }
        out.push(c);
    }
    out
}

/// `tex` (LaTeX math, without its `$` delimiters) as Typst math markup.
pub fn to_typst(tex: &str) -> Result<String, String> {
    let chars: Vec<char> = tex.chars().collect();
    let mut p = P { c: &chars, i: 0 };
    let out = p.seq(None)?;
    let out = out
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" )", ")")
        .replace("( ", "(")
        .replace(" ,", ",");
    if out.is_empty() {
        return Err("empty".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::to_typst;

    #[test]
    fn latex_math_as_typst() {
        assert_eq!(to_typst(r"\frac{a}{b}").unwrap(), "frac(a, b)");
        // a slash stays a slash (Typst's `/` would be a fraction)
        assert_eq!(to_typst(r"a / b").unwrap(), "a \\/ b");
        assert_eq!(to_typst(r"x_i^2").unwrap(), "x_i^2");
        assert_eq!(to_typst(r"\sum_{j=1}^{20} g").unwrap(), "sum_(j =1)^20 g");
        assert_eq!(to_typst(r"\mathcal{N}").unwrap(), "cal(N)");
        assert_eq!(to_typst(r"\sqrt[3]{x}").unwrap(), "root(3, x)");
        assert_eq!(to_typst(r"\text{range}(y)").unwrap(), "\"range\"(y)");
        assert!(to_typst(r"\frac{g(x;\, T)}{2}")
            .unwrap()
            .starts_with("frac(g"));
        assert!(to_typst(r"\begin{aligned} a & b \end{aligned}").is_err());
        assert!(to_typst(r"\unknowncommand").is_err());
    }
}
