//! Access control phase 2 (issue #49): row and column policies enforced by the
//! locked dashboard server. DuckDB has no users, GRANT or row-level security,
//! so the server rewrites the dashboards' SQL itself.
//!
//! * A [`Policy`] (a JSON file next to the dashboards) names every table a
//!   viewer may read, with a row filter (a SQL condition that reads the
//!   viewer's claims only through `getvariable('__claim_…')`) and column rules
//!   (`deny`, `null`, `mask` or `hash`, unless the viewer is in an allowed
//!   group or is an allowed user).
//! * [`Enforcer::compile`] checks the policy against a snapshot.
//!   [`Enforcer::rewrite_script`] then rewrites every statement of a dashboard
//!   once: DuckDB parses it (`json_serialize_sql`), every table reference is
//!   replaced by a per-request view `temp.main.__anofox_rls_<i>`, and DuckDB
//!   prints the result (`json_deserialize_sql`). The output is parsed again
//!   and verified: only those views, the dashboard's own temp objects and
//!   renamed CTEs may remain.
//! * Per request, [`Enforcer::view_statements`] creates the views for the
//!   viewer: `SELECT * EXCLUDE (…) REPLACE (…) FROM (SELECT * FROM <snapshot
//!   table> WHERE <rows>)`. The column decision uses the viewer's claims; the
//!   row filter reads them from the session variables at query time. A claim
//!   is never spliced into SQL text.
//!
//! **Fail closed.** A statement is refused, and the server does not start, if
//! it uses a table without a policy, a name qualified with a database, a table
//! function outside a short allowlist (`query()`, `query_table()`, the
//! `duckdb_*()` catalog functions, file readers unless the policy allows
//! them), a macro whose body reads tables, `SHOW`/`DESCRIBE` of a bare name,
//! time travel (`AT (…)`), or a statement other than a query, `CREATE TEMP
//! TABLE|VIEW … AS <query>` or `SET VARIABLE`. CTE names (which DuckDB parses
//! as table references) are renamed to `__anofox_cte_<n>`, so a reference
//! that this module takes for a CTE can only bind to that CTE: if DuckDB
//! disagrees the statement fails, it never reaches a table.
//!
//! Pure apart from the [`Duck`] callback that runs DuckDB's parser and catalog
//! queries, so the extension, the `dashboard --check` lint and the tests share
//! it.

use crate::host::serving::{quote_ident, sql_string_literal, valid_ident};
use crate::sql::lex::{self, TokKind};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

pub use crate::host::access::CLAIM_PREFIX;
/// Names starting with this are reserved for the server (views, CTEs).
pub const RESERVED_PREFIX: &str = "__anofox";
/// The per-request view of policy table `i` is `temp.main.__anofox_rls_<i>`.
pub const VIEW_PREFIX: &str = "__anofox_rls_";
/// A CTE is renamed to `__anofox_cte_<n>`.
pub const CTE_PREFIX: &str = "__anofox_cte_";

/// Every function of the pinned DuckDB (+ json), classified: under a policy
/// a dashboard may call an `allow` function only — an **allowlist**, so a
/// function this list doesn't know (a new DuckDB, an extension) is refused
/// until it is reviewed. `deny` = it reads the catalog, statistics, settings,
/// files or a SQL text of its own outside the policy's views
/// (`json_serialize_plan`, `stats`, `current_setting`, `query`, …, #105).
/// `tests/policy_duckdb.rs` fails when the pinned DuckDB has a function the
/// list doesn't classify. Reclassified against DuckDB 2.0's function list too
/// (#357): each function 2.0 added gets its own reviewed `allow`/`deny` line
/// below, including every `collate_<locale>` name individually (only
/// `icu_collate_*` stays a wildcard, pre-dating #357), so a genuinely new
/// function still has to be reviewed by name (sec-review-362.md L-1).
pub const FUNCTION_LIST: &str = include_str!("policy_functions.txt");

/// The DuckDB version [`FUNCTION_LIST`] was first reviewed against (and the
/// release CI pins). Also reclassified against v2.0.0 (#357); see the
/// comment on [`FUNCTION_LIST`].
pub const PINNED_DUCKDB: &str = "v1.5.6";

/// The keyed hash behind the `hash` mask: `__anofox_policy_hash(<column id>,
/// <value>)`, registered by the server with its secret key (HMAC-SHA256), so
/// the key never appears in SQL, plans, errors or logs.
pub const HASH_FUNCTION: &str = "__anofox_policy_hash";

/// The classified functions: `(kind, name) → (allowed, reason)`.
pub struct FunctionList {
    entries: std::collections::HashMap<(bool, String), (bool, String)>,
}

impl FunctionList {
    /// `(is_table_function, name)` → `Some((allowed, reason))`, `None` if
    /// not classified.
    pub fn get(&self, table: bool, name: &str) -> Option<(bool, &str)> {
        self.entries
            .get(&(table, name.to_ascii_lowercase()))
            .map(|(a, r)| (*a, r.as_str()))
    }

    pub fn names(&self) -> impl Iterator<Item = (bool, &str)> {
        self.entries.keys().map(|(t, n)| (*t, n.as_str()))
    }
}

/// [`FUNCTION_LIST`], parsed once.
pub fn functions() -> &'static FunctionList {
    static LIST: std::sync::OnceLock<FunctionList> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        let mut entries = std::collections::HashMap::new();
        for line in FUNCTION_LIST.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (spec, reason) = line.split_once('#').unwrap_or((line, ""));
            let mut w = spec.split_whitespace();
            let (Some(kind), Some(verdict)) = (w.next(), w.next()) else {
                continue;
            };
            // Usually one word, but DuckDB 2.0 exposes a few comparison
            // operators as named, space-containing functions ("is distinct
            // from", #357): join the rest of the line (before any `#`).
            let name = w.collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                continue;
            }
            entries.insert(
                (kind == "table", name.to_ascii_lowercase()),
                (verdict == "allow", reason.trim().to_string()),
            );
        }
        FunctionList { entries }
    })
}

/// File readers a policy may allow (`"table_functions"`). Files have no row
/// or column policy; DuckDB still confines them to the server's data folder.
const FILE_READERS: [&str; 16] = [
    "read_csv",
    "read_csv_auto",
    "read_parquet",
    "parquet_scan",
    "read_json",
    "read_json_auto",
    "read_ndjson",
    "read_ndjson_auto",
    "read_json_objects",
    "read_text",
    "read_blob",
    "read_xlsx",
    "glob",
    // DuckDB 2.0's single-file variants (#357).
    "read_single_csv_file",
    "read_single_json_file",
    "read_single_parquet_file",
];

/// What a viewer outside a column's allow list gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mask {
    /// The column is not in the view: a panel that names it fails.
    Deny,
    /// NULL (of the column's type).
    Null,
    /// `'****'` (NULL stays NULL).
    Mask,
    /// A keyed hash (16 hex digits): equal values stay equal, so grouping and
    /// counting distinct still work, but the value can't be looked up.
    Hash,
}

impl Mask {
    fn parse(s: &str) -> Option<Mask> {
        match s {
            "deny" => Some(Mask::Deny),
            "null" => Some(Mask::Null),
            "mask" => Some(Mask::Mask),
            "hash" => Some(Mask::Hash),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mask::Deny => "deny",
            Mask::Null => "null",
            Mask::Mask => "mask",
            Mask::Hash => "hash",
        }
    }
}

/// A column rule: viewers in `groups` or `users` see the value, everyone else
/// gets `otherwise`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnRule {
    pub column: String,
    pub groups: Vec<String>,
    pub users: Vec<String>,
    pub otherwise: Mask,
}

impl ColumnRule {
    pub fn allows(&self, v: &Viewer) -> bool {
        v.user.as_ref().is_some_and(|u| self.users.contains(u))
            || v.groups.iter().any(|g| self.groups.contains(g))
    }

    /// Who sees the value, for messages ("groups hr" / "nobody").
    pub fn audience(&self) -> String {
        let mut who = Vec::new();
        if !self.groups.is_empty() {
            who.push(format!("groups {}", self.groups.join(", ")));
        }
        if !self.users.is_empty() {
            who.push(format!("users {}", self.users.join(", ")));
        }
        if who.is_empty() {
            "nobody".into()
        } else {
            who.join("; ")
        }
    }
}

/// The policy of one table (or view) of the snapshot's default database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TablePolicy {
    pub schema: String,
    pub table: String,
    /// A SQL condition over the table's columns; `None` = every row.
    pub rows: Option<String>,
    pub columns: Vec<ColumnRule>,
}

impl TablePolicy {
    /// `table`, or `schema.table` outside `main` (for messages and keys).
    pub fn name(&self) -> String {
        if self.schema.eq_ignore_ascii_case("main") {
            self.table.clone()
        } else {
            format!("{}.{}", self.schema, self.table)
        }
    }

    pub fn rule(&self, column: &str) -> Option<&ColumnRule> {
        self.columns
            .iter()
            .find(|c| c.column.eq_ignore_ascii_case(column))
    }
}

/// A parsed policy file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub tables: Vec<TablePolicy>,
    /// Extra table functions allowed (file readers only).
    pub table_functions: Vec<String>,
    /// Extra scalar functions allowed (an extension's, reviewed by the
    /// operator); never one the function list denies.
    pub functions: Vec<String>,
}

/// The viewer a request runs for (the claims of issue #48). Without a login
/// every viewer is anonymous: no user, no groups.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Viewer {
    pub user: Option<String>,
    pub groups: Vec<String>,
}

fn str_list(v: &Value, what: &str) -> Result<Vec<String>, String> {
    v.as_array()
        .ok_or_else(|| format!("{what} must be a list of strings"))?
        .iter()
        .map(|x| {
            x.as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("{what} must be a list of non-empty strings"))
        })
        .collect()
}

impl Policy {
    /// Parse a policy file:
    ///
    /// ```json
    /// {"tables": {
    ///    "sales": {"rows": "region IN (SELECT unnest(getvariable('__claim_regions')))",
    ///              "columns": {"margin": {"allow_groups": ["finance"], "else": "null"},
    ///                          "email": "hash"}},
    ///    "regions": {"rows": true}},
    ///  "table_functions": ["read_parquet"]}
    /// ```
    ///
    /// Unknown keys are errors, so a typo never silently drops a rule.
    pub fn parse(json: &str) -> Result<Policy, String> {
        let v: Value = serde_json::from_str(json).map_err(|e| format!("policy: bad JSON: {e}"))?;
        let o = v.as_object().ok_or("policy must be a JSON object")?;
        let mut tables = Vec::new();
        let mut table_functions = Vec::new();
        let mut functions = Vec::new();
        for (k, val) in o {
            match k.as_str() {
                "tables" => {
                    let t = val
                        .as_object()
                        .ok_or("policy.tables must map table names to rules")?;
                    for (name, rule) in t {
                        tables.push(parse_table(name, rule)?);
                    }
                }
                "table_functions" => {
                    for f in str_list(val, "policy.table_functions")? {
                        let f = f.to_ascii_lowercase();
                        if !FILE_READERS.contains(&f.as_str()) {
                            return Err(format!(
                                "policy.table_functions: '{f}' can't be allowed (only file readers: {})",
                                FILE_READERS.join(", ")
                            ));
                        }
                        table_functions.push(f);
                    }
                }
                "functions" => {
                    for f in str_list(val, "policy.functions")? {
                        let f = f.to_ascii_lowercase();
                        if self::functions().get(false, &f).is_some_and(|(ok, _)| !ok)
                            || f.starts_with(RESERVED_PREFIX)
                        {
                            return Err(format!("policy.functions: '{f}' can't be allowed"));
                        }
                        functions.push(f);
                    }
                }
                other => {
                    return Err(format!(
                        "policy: unknown key '{other}' (tables, table_functions, functions)"
                    ))
                }
            }
        }
        let mut seen = HashSet::new();
        for t in &tables {
            let key = (t.schema.to_ascii_lowercase(), t.table.to_ascii_lowercase());
            if !seen.insert(key) {
                return Err(format!("policy: table '{}' is listed twice", t.name()));
            }
        }
        Ok(Policy {
            tables,
            table_functions,
            functions,
        })
    }

    /// The policy of `schema.table` (`schema` empty = `main`), any case.
    pub fn find(&self, schema: &str, table: &str) -> Option<usize> {
        let schema = if schema.is_empty() { "main" } else { schema };
        self.tables.iter().position(|t| {
            t.schema.eq_ignore_ascii_case(schema) && t.table.eq_ignore_ascii_case(table)
        })
    }
}

fn parse_table(name: &str, rule: &Value) -> Result<TablePolicy, String> {
    let (schema, table) = match name.split_once('.') {
        Some((s, t)) => (s, t),
        None => ("main", name),
    };
    if !valid_ident(schema) || !valid_ident(table) {
        return Err(format!(
            "policy.tables: '{name}' must be a table name or schema.table ([A-Za-z_][A-Za-z0-9_]*)"
        ));
    }
    if table.to_ascii_lowercase().starts_with(RESERVED_PREFIX) {
        return Err(format!("policy.tables: '{name}' is a reserved name"));
    }
    let o = rule
        .as_object()
        .ok_or_else(|| format!("policy.tables.{name} must be an object"))?;
    let mut rows = None;
    let mut columns = Vec::new();
    let mut have_rows = false;
    for (k, v) in o {
        match k.as_str() {
            "rows" => {
                have_rows = true;
                rows = match v {
                    Value::Bool(true) => None,
                    Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                    _ => {
                        return Err(format!(
                            "policy.tables.{name}.rows must be a SQL condition or true (every row)"
                        ))
                    }
                }
            }
            "columns" => {
                let c = v.as_object().ok_or_else(|| {
                    format!("policy.tables.{name}.columns must map column names to rules")
                })?;
                for (col, r) in c {
                    columns.push(parse_column(name, col, r)?);
                }
            }
            other => {
                return Err(format!(
                    "policy.tables.{name}: unknown key '{other}' (rows, columns)"
                ))
            }
        }
    }
    // Explicit, so "I forgot the row filter" can't look like "every row".
    if !have_rows {
        return Err(format!(
            "policy.tables.{name}.rows is required (a SQL condition, or true for every row)"
        ));
    }
    Ok(TablePolicy {
        schema: schema.to_string(),
        table: table.to_string(),
        rows,
        columns,
    })
}

fn parse_column(table: &str, col: &str, r: &Value) -> Result<ColumnRule, String> {
    let at = format!("policy.tables.{table}.columns.{col}");
    if col.is_empty() || col.len() > 128 || col.chars().any(char::is_control) {
        return Err(format!("{at}: invalid column name"));
    }
    let bad_mask = || format!("{at}: must be deny, null, mask or hash");
    let mut rule = ColumnRule {
        column: col.to_string(),
        groups: Vec::new(),
        users: Vec::new(),
        otherwise: Mask::Null,
    };
    match r {
        Value::String(s) => rule.otherwise = Mask::parse(s).ok_or_else(bad_mask)?,
        Value::Object(o) => {
            for (k, v) in o {
                match k.as_str() {
                    "allow_groups" => rule.groups = str_list(v, &format!("{at}.allow_groups"))?,
                    "allow_users" => rule.users = str_list(v, &format!("{at}.allow_users"))?,
                    "else" => {
                        rule.otherwise = v.as_str().and_then(Mask::parse).ok_or_else(bad_mask)?
                    }
                    other => {
                        return Err(format!(
                            "{at}: unknown key '{other}' (allow_groups, allow_users, else)"
                        ))
                    }
                }
            }
        }
        _ => return Err(bad_mask()),
    }
    Ok(rule)
}

/// Runs DuckDB for the policy engine: `sql` is one statement whose columns
/// are all VARCHAR; the rows come back as text.
pub trait Duck {
    fn rows(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>, String>;
}

impl<F: FnMut(&str) -> Result<Vec<Vec<Option<String>>>, String>> Duck for F {
    fn rows(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>, String> {
        self(sql)
    }
}

fn first_value(duck: &mut dyn Duck, sql: &str) -> Result<String, String> {
    duck.rows(sql)?
        .into_iter()
        .next()
        .and_then(|r| r.into_iter().next().flatten())
        .ok_or_else(|| "no result".to_string())
}

/// Parse one SELECT statement with DuckDB. Anything else (several statements,
/// DDL, `PIVOT …` statements, syntax errors) is an error.
fn serialize(duck: &mut dyn Duck, sql: &str) -> Result<Value, String> {
    let q = format!(
        "SELECT json_serialize_sql({})::VARCHAR",
        sql_string_literal(sql)
    );
    let text = first_value(duck, &q)?;
    let v: Value =
        serde_json::from_str(&text).map_err(|e| format!("unreadable parse tree: {e}"))?;
    if v.get("error").and_then(Value::as_bool) != Some(false) {
        let msg = v
            .get("error_message")
            .and_then(Value::as_str)
            .unwrap_or("parse error");
        return Err(if msg.contains("Only SELECT") {
            "only queries can be checked against the policy (PIVOT statements, too, are not supported: aggregate with FILTER or CASE instead)".into()
        } else {
            msg.to_string()
        });
    }
    match v.get("statements").and_then(Value::as_array) {
        Some(s) if s.len() == 1 => Ok(v),
        _ => Err("expected exactly one statement".into()),
    }
}

fn deserialize(duck: &mut dyn Duck, ast: &Value) -> Result<String, String> {
    let q = format!(
        "SELECT json_deserialize_sql({}::JSON)::VARCHAR",
        sql_string_literal(&ast.to_string())
    );
    first_value(duck, &q)
}

/// How a walk treats table references.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A dashboard statement: tables → per-request views.
    Rewrite,
    /// The output of `Rewrite`, parsed again: only views, temp objects of the
    /// dashboard and renamed CTEs may be referenced.
    Verify,
    /// A policy's row filter: tables → the snapshot's own tables; it may only
    /// read claim variables.
    Rows,
    /// A customer mapping's view (#194 A3, plan §4, H1/R6): it reads only
    /// `source.*` (and its own CTEs), no variables, and of the table
    /// functions only `range` / `generate_series` / `unnest`.
    Mapping,
    /// An agent's dashboard without an access policy (#982, plan §4 R6:
    /// `"policy": "none"` never turns off this implicit classifier): no
    /// database-qualified name, a two-part name only for a schema of the
    /// default database, the reviewed function list, no macros; with a
    /// contract, only its tables, the dashboard's TEMP objects and CTEs
    /// (`agent/non-canonical-read`).
    Panel,
    /// A scalar macro's body (#1216): it runs as written, outside the
    /// policy's views, so it may read no table and call no table function;
    /// its functions are checked as a dashboard's are.
    Macro,
}

/// The table functions a mapping view may call (plan §4).
const MAPPING_TABLE_FUNCTIONS: [&str; 3] = ["range", "generate_series", "unnest"];
/// The only database a mapping view may name.
pub const MAPPING_SOURCE: &str = "source";

struct Walker<'a> {
    mode: Mode,
    enf: &'a Enforcer,
    /// Temp tables / views the dashboard's setup creates (lower case).
    temps: &'a HashSet<String>,
    /// Visible CTEs, innermost last: (lower-case name, new name).
    scopes: Vec<Vec<(String, String)>>,
    next_cte: usize,
    /// Policy tables used.
    used: BTreeSet<usize>,
    /// Column names referenced (lower case, last part) — for the lint.
    columns: BTreeSet<String>,
    /// `Mode::Panel`: the default database's schemas, and the contract's
    /// tables when the dashboard reads only those (lower case).
    panel: Option<(&'a HashSet<String>, Option<&'a HashSet<String>>)>,
    /// `Mode::Rows` (#1220): policy tables whose rows the server builds per
    /// connection (lower-case `schema.table` → the TEMP table, base ⊕ saved
    /// rows) — a row filter reading one reads that TEMP table instead of
    /// the snapshot's, so a save reaches every filter that reads it.
    rows_redirect: Option<&'a HashMap<String, String>>,
}

fn s<'v>(o: &'v Map<String, Value>, k: &str) -> &'v str {
    o.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A `FUNCTION` call's single string-literal argument, if it has exactly one
/// argument and that argument is a string constant — across both
/// `json_serialize_sql` shapes:
/// * DuckDB ≤1.x: `"children": [{"value": {"type": {"id": "VARCHAR"},
///   "value": "<s>"}}]`;
/// * DuckDB 2.0: `"arguments": [{"expression": {"literal": {"kind":
///   "STRING", "text": "<s>"}}}]` (#357).
///
/// `None` for anything else (no argument, more than one, a non-string, or a
/// shape from neither version), so a caller using this fails closed.
fn single_string_argument(o: &Map<String, Value>) -> Option<&str> {
    if let Some(c) = o.get("children").and_then(Value::as_array) {
        let [one] = c.as_slice() else { return None };
        let v = one.get("value")?;
        return (v.pointer("/type/id").and_then(Value::as_str) == Some("VARCHAR"))
            .then(|| v.get("value").and_then(Value::as_str))
            .flatten();
    }
    if let Some(a) = o.get("arguments").and_then(Value::as_array) {
        let [one] = a.as_slice() else { return None };
        let lit = one.get("expression")?.get("literal")?;
        return (lit.get("kind").and_then(Value::as_str) == Some("STRING"))
            .then(|| lit.get("text").and_then(Value::as_str))
            .flatten();
    }
    None
}

impl Walker<'_> {
    fn new<'a>(mode: Mode, enf: &'a Enforcer, temps: &'a HashSet<String>) -> Walker<'a> {
        Walker {
            mode,
            enf,
            temps,
            scopes: Vec::new(),
            next_cte: 0,
            used: BTreeSet::new(),
            columns: BTreeSet::new(),
            panel: None,
            rows_redirect: None,
        }
    }

    fn walk(&mut self, v: &mut Value) -> Result<(), String> {
        match v {
            Value::Array(a) => a.iter_mut().try_for_each(|x| self.walk(x)),
            Value::Object(o) => self.object(o),
            _ => Ok(()),
        }
    }

    fn object(&mut self, o: &mut Map<String, Value>) -> Result<(), String> {
        let ty = s(o, "type").to_string();
        if let Some(f) = o.get("function_name").and_then(Value::as_str) {
            self.function(f, o)?;
        }
        // DuckDB 2.0's `$name` (#1404) reads the variable as getvariable('name')
        // does, but serializes as a parameter, not a function call: the same
        // rules hold for it
        if ty == "VALUE_PARAMETER" {
            self.variable_ref(s(o, "identifier"))?;
        }
        if ty == "COLUMN_REF" {
            if let Some(Value::String(c)) = o
                .get("column_names")
                .and_then(Value::as_array)
                .and_then(|a| a.last())
            {
                self.columns.insert(c.to_ascii_lowercase());
            }
        }
        // A table reference: BASE_TABLE, JOIN, SUBQUERY, … (expressions have
        // a "class"; query nodes have no "alias"). Recognised by its type as
        // well as its shape, so a serializer that leaves out default-valued
        // keys can't hide one.
        let is_ref = !o.contains_key("class")
            && (o.contains_key("table_name")
                || (o.contains_key("alias") && o.contains_key("sample"))
                || matches!(ty.as_str(), "BASE_TABLE" | "TABLE_FUNCTION" | "SHOW_REF"));
        if o.contains_key("table_name") && !matches!(ty.as_str(), "BASE_TABLE" | "SHOW_REF") {
            return Err(format!("unsupported table reference ({ty})"));
        }
        if is_ref {
            match ty.as_str() {
                "BASE_TABLE" => return self.table(o),
                "TABLE_FUNCTION" => {
                    self.table_function(o)?;
                    // The arguments, not the name: it is a table function,
                    // not a scalar one.
                    if let Some(Value::Object(f)) = o.get_mut("function") {
                        for (k, x) in f.iter_mut() {
                            if k != "function_name" {
                                self.walk(x)?;
                            }
                        }
                    }
                    for (k, x) in o.iter_mut() {
                        if k != "function" {
                            self.walk(x)?;
                        }
                    }
                    return Ok(());
                }
                "SHOW_REF" => {
                    if o.get("query").is_none_or(Value::is_null) {
                        return Err(
                            "SHOW / DESCRIBE / SUMMARIZE of a bare name is not allowed (use DESCRIBE SELECT * FROM t)"
                                .into(),
                        );
                    }
                }
                "JOIN" | "SUBQUERY" | "EXPRESSION_LIST" | "EMPTY" | "PIVOT" => {}
                other => return Err(format!("unsupported table reference ({other})")),
            }
        }
        if (o.contains_key("cte_map") || o.contains_key("modifiers") || ty.ends_with("_NODE"))
            && !matches!(
                ty.as_str(),
                "SELECT_NODE" | "SET_OPERATION_NODE" | "RECURSIVE_CTE_NODE"
            )
        {
            return Err(format!("unsupported query ({ty})"));
        }
        // CTEs: visible in the whole node (its other CTEs, and in its own body
        // when it is recursive). Generous on purpose: a renamed reference can
        // only ever bind to that CTE.
        let mut pushed = false;
        if let Some(cte) = o.get_mut("cte_map") {
            let mut cte = cte.take();
            let r = self.ctes(&mut cte);
            o.insert("cte_map".into(), cte);
            pushed = r?;
        }
        if ty == "RECURSIVE_CTE_NODE" {
            let name = s(o, "cte_name").to_string();
            let new = self
                .cte(&name)
                .ok_or_else(|| format!("recursive CTE '{name}' outside its WITH"))?;
            o.insert("cte_name".into(), Value::String(new));
        }
        let mut r = Ok(());
        for (k, x) in o.iter_mut() {
            if k != "cte_map" {
                r = self.walk(x);
                if r.is_err() {
                    break;
                }
            }
        }
        if pushed {
            self.scopes.pop();
        }
        r
    }

    /// Enter a `cte_map`: rename its CTEs and walk their bodies. Returns
    /// whether a scope was pushed.
    fn ctes(&mut self, cte: &mut Value) -> Result<bool, String> {
        let Some(map) = cte.get_mut("map").and_then(Value::as_array_mut) else {
            return Ok(false);
        };
        if map.is_empty() {
            return Ok(false);
        }
        let mut frame = Vec::new();
        for e in map.iter() {
            let key = e.get("key").and_then(Value::as_str).unwrap_or("");
            let new = match self.mode {
                Mode::Verify => {
                    if !key.starts_with(CTE_PREFIX) {
                        return Err(format!("CTE '{key}' was not renamed"));
                    }
                    key.to_string()
                }
                _ => {
                    self.next_cte += 1;
                    format!("{CTE_PREFIX}{}", self.next_cte)
                }
            };
            frame.push((key.to_ascii_lowercase(), new));
        }
        for (i, e) in map.iter_mut().enumerate() {
            if let Some(o) = e.as_object_mut() {
                o.insert("key".into(), Value::String(frame[i].1.clone()));
            }
            // In its own body a CTE is itself only when it is recursive;
            // otherwise its name is the table (`WITH sales AS (FROM sales)`).
            // DuckDB ≤1.x nests the bound query as `value.query.node`; 2.0
            // flattened that to `value.query_node` directly (#357).
            let recursive = [
                e.pointer("/value/query/node/type"),
                e.pointer("/value/query_node/type"),
            ]
            .into_iter()
            .any(|t| t.and_then(Value::as_str) == Some("RECURSIVE_CTE_NODE"));
            let mut visible = frame.clone();
            if matches!(self.mode, Mode::Mapping | Mode::Panel) {
                // #984: a mapping's original text is what runs, and DuckDB
                // binds a name in a CTE body only to the CTEs before it (or
                // itself when recursive) — a later sibling's name is a table
                visible.truncate(if recursive { i + 1 } else { i });
            } else if !recursive {
                visible.remove(i);
            }
            self.scopes.push(visible);
            let r = e.get_mut("value").map_or(Ok(()), |body| self.walk(body));
            self.scopes.pop();
            r?;
        }
        self.scopes.push(frame);
        Ok(true)
    }

    fn cte(&self, name: &str) -> Option<String> {
        let lower = name.to_ascii_lowercase();
        self.scopes
            .iter()
            .rev()
            .flat_map(|f| f.iter())
            .find(|(n, _)| *n == lower)
            .map(|(_, new)| new.clone())
    }

    fn table(&mut self, o: &mut Map<String, Value>) -> Result<(), String> {
        let (catalog, schema, name) = (
            s(o, "catalog_name").to_string(),
            s(o, "schema_name").to_string(),
            s(o, "table_name").to_string(),
        );
        if o.get("at_clause").is_some_and(|a| !a.is_null()) {
            return Err(format!("'{name}': time travel (AT …) is not allowed"));
        }
        let shown = [catalog.as_str(), schema.as_str(), name.as_str()]
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(".");
        let lower = name.to_ascii_lowercase();
        let set = |o: &mut Map<String, Value>, catalog: &str, schema: &str, table: &str| {
            if s(o, "alias").is_empty() {
                // Keep `name.col` working after the rename.
                o.insert("alias".into(), Value::String(name.clone()));
            }
            o.insert("catalog_name".into(), Value::String(catalog.into()));
            o.insert("schema_name".into(), Value::String(schema.into()));
            o.insert("table_name".into(), Value::String(table.into()));
            // DuckDB 2.0's `json_deserialize_sql` builds the printed table
            // reference from `qualified_name.path` when present, and ignores
            // `catalog_name`/`schema_name`/`table_name` — which are the only
            // fields this rewrite updates. Left in place, a stale
            // `qualified_name` makes 2.0 print the *original* table name
            // instead of the view we just renamed to, so the reparsed,
            // unrewritten reference then fails `Mode::Verify` ("internal:
            // rewrite left table", #357). Dropping it makes 2.0 fall back to
            // the three fields above; on 1.x the key doesn't exist and this
            // is a no-op.
            o.remove("qualified_name");
        };
        match self.mode {
            Mode::Macro => {
                return Err(format!("it reads table '{shown}'"));
            }
            Mode::Panel => {
                let none = HashSet::new();
                let (schemas, contract) = self.panel.unwrap_or((&none, None));
                if !catalog.is_empty()
                    || (!schema.is_empty() && !schemas.contains(&schema.to_ascii_lowercase()))
                {
                    return Err(format!(
                        "'{shown}': an agent's dashboard reads only names of its own database, never one qualified with another database"
                    ));
                }
                if let Some(tables) = contract {
                    let cte = schema.is_empty() && self.cte(&name).is_some();
                    let temp = schema.is_empty() && self.temps.contains(&lower);
                    if !cte && !temp && !tables.contains(&lower) {
                        return Err(format!(
                            "agent/non-canonical-read: '{shown}' is not a table of the dashboard's contract (-- @schema)"
                        ));
                    }
                }
            }
            Mode::Mapping => {
                if catalog.is_empty() && schema.is_empty() && self.cte(&name).is_some() {
                    return Ok(());
                }
                let from_source = catalog.eq_ignore_ascii_case(MAPPING_SOURCE)
                    || (catalog.is_empty() && schema.eq_ignore_ascii_case(MAPPING_SOURCE));
                if !from_source {
                    return Err(format!(
                        "'{shown}': a mapping reads only {MAPPING_SOURCE}.<table> (the customer's source database)"
                    ));
                }
            }
            Mode::Verify => {
                let ok = if catalog.is_empty() && schema.is_empty() {
                    lower.starts_with(CTE_PREFIX) && self.cte(&name).is_some()
                } else {
                    catalog == "temp"
                        && schema == "main"
                        && (self.temps.contains(&lower)
                            || lower
                                .strip_prefix(VIEW_PREFIX)
                                .and_then(|i| i.parse::<usize>().ok())
                                .is_some_and(|i| i < self.enf.policy.tables.len()))
                };
                if !ok {
                    return Err(format!("internal: rewrite left table '{shown}'"));
                }
            }
            Mode::Rows => {
                if catalog.is_empty() && schema.is_empty() {
                    if let Some(new) = self.cte(&name) {
                        set(o, "", "", &new);
                        return Ok(());
                    }
                }
                let in_snapshot =
                    catalog.is_empty() || catalog.eq_ignore_ascii_case(&self.enf.default_db);
                let schema = if schema.is_empty() { "main" } else { &schema };
                let internal = self
                    .rows_redirect
                    .filter(|_| in_snapshot)
                    .and_then(|r| r.get(&format!("{schema}.{name}").to_ascii_lowercase()));
                if let Some(n) = internal {
                    set(o, "temp", "main", n);
                } else if catalog.is_empty() {
                    set(o, &self.enf.default_db, schema, &name);
                }
            }
            Mode::Rewrite => {
                if !catalog.is_empty() {
                    return Err(format!(
                        "'{shown}': names qualified with a database are not allowed under the access policy"
                    ));
                }
                if schema.is_empty() {
                    if let Some(new) = self.cte(&name) {
                        set(o, "", "", &new);
                        return Ok(());
                    }
                    if self.temps.contains(&lower) {
                        set(o, "temp", "main", &name);
                        return Ok(());
                    }
                }
                let Some(i) = self.enf.policy.find(&schema, &name) else {
                    return Err(format!("table '{shown}' has no access policy"));
                };
                self.used.insert(i);
                set(o, "temp", "main", &format!("{VIEW_PREFIX}{i}"));
            }
        }
        Ok(())
    }

    fn table_function(&mut self, o: &Map<String, Value>) -> Result<(), String> {
        let f = o.get("function").and_then(Value::as_object);
        let name = f
            .map(|f| s(f, "function_name"))
            .unwrap_or("")
            .to_ascii_lowercase();
        let qualified =
            f.is_some_and(|f| !s(f, "schema").is_empty() || !s(f, "catalog").is_empty());
        if self.mode == Mode::Macro {
            return Err(format!("it calls table function '{name}()'"));
        }
        if self.mode == Mode::Mapping {
            return if !qualified && MAPPING_TABLE_FUNCTIONS.contains(&name.as_str()) {
                Ok(())
            } else {
                Err(format!(
                    "table function '{name}()' is not allowed in a mapping (only {})",
                    MAPPING_TABLE_FUNCTIONS.join(", ")
                ))
            };
        }
        let ok = !qualified
            && (functions().get(true, &name).is_some_and(|(ok, _)| ok)
                || self.enf.policy.table_functions.contains(&name));
        if ok {
            Ok(())
        } else {
            Err(format!(
                "table function '{name}()' is not allowed under the access policy"
            ))
        }
    }

    /// A `$name` parameter: a mapping reads no variables, a row filter only
    /// claims — as for getvariable() in [`Walker::function`].
    fn variable_ref(&self, name: &str) -> Result<(), String> {
        match self.mode {
            Mode::Mapping => Err(format!("a mapping can't read session variables (${name})")),
            Mode::Rows if !name.to_ascii_lowercase().starts_with(CLAIM_PREFIX) => Err(format!(
                "a row filter may only read claims: ${name} is not a __claim_… variable"
            )),
            _ => Ok(()),
        }
    }

    fn function(&mut self, name: &str, o: &Map<String, Value>) -> Result<(), String> {
        let lower = name.to_ascii_lowercase();
        if self.enf.denied_functions.contains(&lower) {
            return Err(format!(
                "'{name}()' is a macro: its body would run outside the access policy"
            ));
        }
        // #1216: a scalar macro whose body reads no table runs as written —
        // in a dashboard's statements only, and with every argument passed:
        // a parameter's default isn't in the catalog, so it can't be checked.
        if let Some(&params) = self.enf.user_macros.get(&lower) {
            if !matches!(self.mode, Mode::Rewrite | Mode::Verify | Mode::Macro) {
                return Err(format!("'{name}()' is a macro: not allowed here"));
            }
            let given = ["children", "arguments"]
                .iter()
                .find_map(|k| o.get(*k).and_then(Value::as_array))
                .map_or(0, Vec::len);
            if given < params {
                return Err(format!(
                    "'{name}()' is a macro: pass all {params} of its arguments under the access policy (a parameter's default value can't be checked)"
                ));
            }
            return Ok(());
        }
        match functions().get(false, &lower) {
            Some((true, _)) => {}
            Some((false, why)) => {
                return Err(format!(
                    "'{name}()' is not allowed under the access policy ({why})"
                ))
            }
            // ICU's per-locale collations differ between builds. DuckDB 2.0
            // added a second, unprefixed name (`collate_de`, …) for the same
            // functions alongside the original `icu_collate_de`, … (#357);
            // all 141 are listed explicitly in policy_functions.txt, so
            // there is no wildcard for the unprefixed form — an unlisted
            // `collate_<x>` (a future locale, or anything else) still fails
            // closed through the `None` arm below (sec-review-362.md L-1).
            None if lower.starts_with("icu_collate_") => {}
            None if self.enf.policy.functions.contains(&lower) => {}
            None => {
                return Err(format!(
                    "'{name}()' is not allowed under the access policy: it is not on the reviewed function list (an extension's function can be allowed with the policy's \"functions\")"
                ))
            }
        }
        if self.mode == Mode::Mapping && lower == "getvariable" {
            return Err("a mapping can't read session variables (getvariable)".into());
        }
        if self.mode == Mode::Rows && lower == "getvariable" {
            let arg = single_string_argument(o).unwrap_or("");
            if !arg.to_ascii_lowercase().starts_with(CLAIM_PREFIX) {
                return Err(
                    "a row filter may only read claims: getvariable('__claim_…') with a literal name"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

/// A policy checked against one snapshot.
#[derive(Debug, Clone)]
pub struct Enforcer {
    pub policy: Policy,
    default_db: String,
    /// Per policy table: the view body before masking (`SELECT * FROM
    /// "db"."schema"."t" WHERE …`, every name qualified).
    bodies: Vec<String>,
    /// Lower-case names of macros whose body reads tables.
    denied_functions: HashSet<String>,
    /// Scalar macros of the snapshot a dashboard statement may call (#1216):
    /// lower-case name → the most parameters of its overloads.
    user_macros: HashMap<String, usize>,
}

/// One dashboard, rewritten.
#[derive(Debug, Clone, Default)]
pub struct Script {
    /// `(is_setup, sql)` like the input, rewritten.
    pub stmts: Vec<(bool, String)>,
    /// Policy tables any statement uses (their views are created per request).
    pub tables: Vec<usize>,
    /// Per statement: (policy tables, column names referenced) — for the lint.
    pub uses: Vec<(BTreeSet<usize>, BTreeSet<String>)>,
}

/// The dashboard statements a locked server accepts under a policy or with a
/// data folder: queries, `CREATE [OR REPLACE] TEMP TABLE|VIEW <name> AS
/// <query>` and `SET VARIABLE <name> = <expr>`.
enum Setup<'a> {
    Query,
    Create {
        head: String,
        name: String,
        body: &'a str,
    },
    SetVariable {
        name: String,
        expr: &'a str,
    },
    /// `CREATE [OR REPLACE] TEMP MACRO <name>(<params>) AS <expr>`, or
    /// `… AS TABLE <query>` (#1249): only where no access policy runs.
    Macro {
        name: String,
        body: &'a str,
        table: bool,
    },
}

fn ident_text(src: &str, t: &lex::Token) -> Option<String> {
    match t.kind {
        TokKind::Word => Some(t.text(src).to_string()),
        TokKind::QuotedIdent => {
            let q = t.text(src);
            Some(q[1..q.len().saturating_sub(1)].replace("\"\"", "\""))
        }
        _ => None,
    }
}

fn classify(sql: &str) -> Result<Setup<'_>, String> {
    if crate::sql::is_query_statement(sql)
        || matches!(
            lex::first_keyword(sql).as_deref(),
            Some("DESCRIBE" | "SUMMARIZE" | "SHOW" | "VALUES")
        )
    {
        return Ok(Setup::Query);
    }
    let toks: Vec<lex::Token> = lex::tokenize(sql)
        .into_iter()
        .filter(|t| !t.is_trivia())
        .collect();
    let word = |i: usize, kw: &str| toks.get(i).is_some_and(|t| t.is_word(sql, kw));
    let refuse = || {
        format!(
            "{} statements are not allowed (only queries, CREATE TEMP TABLE/VIEW … AS <query>, CREATE TEMP MACRO and SET VARIABLE)",
            lex::first_keyword(sql).unwrap_or_else(|| "this".into())
        )
    };
    if word(0, "SET") && word(1, "VARIABLE") {
        let name = toks
            .get(2)
            .and_then(|t| ident_text(sql, t))
            .ok_or_else(refuse)?;
        let eq = toks.get(3).ok_or_else(refuse)?;
        if !(eq.is_punct(sql, '=') || eq.is_word(sql, "TO")) {
            return Err(refuse());
        }
        let expr = &sql[eq.end..];
        return Ok(Setup::SetVariable { name, expr });
    }
    if word(0, "CREATE") {
        let mut i = 1;
        let mut head = String::from("CREATE");
        if word(i, "OR") && word(i + 1, "REPLACE") {
            head.push_str(" OR REPLACE");
            i += 2;
        }
        if !(word(i, "TEMP") || word(i, "TEMPORARY")) {
            return Err("only TEMP tables, views and macros can be created".into());
        }
        i += 1;
        if word(i, "MACRO") || word(i, "FUNCTION") {
            return classify_macro(sql, &toks, i + 1).ok_or_else(|| {
                "CREATE TEMP MACRO: only the form `<name>(<params>) AS <expr>` or `… AS TABLE <query>` is allowed".into()
            });
        }
        let kind = if word(i, "TABLE") {
            "TABLE"
        } else if word(i, "VIEW") {
            "VIEW"
        } else {
            return Err(refuse());
        };
        head.push_str(" TEMP ");
        head.push_str(kind);
        i += 1;
        if word(i, "IF") && word(i + 1, "NOT") && word(i + 2, "EXISTS") {
            head.push_str(" IF NOT EXISTS");
            i += 3;
        }
        let name = toks
            .get(i)
            .and_then(|t| ident_text(sql, t))
            .ok_or_else(refuse)?;
        let as_ = toks
            .get(i + 1)
            .filter(|t| t.is_word(sql, "AS"))
            .ok_or_else(|| {
                format!("CREATE TEMP {kind} {name}: only the form `… AS <query>` is allowed")
            })?;
        return Ok(Setup::Create {
            head,
            name,
            body: &sql[as_.end..],
        });
    }
    Err(refuse())
}

/// `CREATE TEMP MACRO` after its `MACRO` keyword (token `i`): one name,
/// one parameter list, `AS`, then an expression or `TABLE <query>` — one
/// overload only (DuckDB's `name(a) AS …, (a, b) AS …` form is refused).
fn classify_macro<'a>(sql: &'a str, toks: &[lex::Token], i: usize) -> Option<Setup<'a>> {
    let name = ident_text(sql, toks.get(i)?)?;
    if !toks.get(i + 1)?.is_punct(sql, '(') {
        return None;
    }
    // the parameters: up to the matching ')'
    let mut depth = 0usize;
    let mut j = i + 1;
    loop {
        let t = toks.get(j)?;
        if t.is_punct(sql, '(') {
            depth += 1;
        } else if t.is_punct(sql, ')') {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        j += 1;
    }
    if !params_ok(sql, &toks[i + 2..j]) || !toks.get(j + 1)?.is_word(sql, "AS") {
        return None;
    }
    let table = toks.get(j + 2)?.is_word(sql, "TABLE");
    let start = if table {
        toks[j + 2].end
    } else {
        toks[j + 1].end
    };
    let body = &sql[start..];
    // a second overload follows a top-level ','
    if !table && lex::split_top_commas(body).len() > 1 {
        return None;
    }
    Some(Setup::Macro { name, body, table })
}

/// A TEMP macro's parameters (the tokens between its parentheses): plain
/// names, each with at most a literal default (`n := 3`, `s := 'x'`,
/// `d := NULL`) — a default is never checked as a query, so it may not be
/// an expression.
fn params_ok(sql: &str, toks: &[lex::Token]) -> bool {
    toks.is_empty()
        || toks.split(|t| t.is_punct(sql, ',')).all(|g| match g {
            [name] => ident_text(sql, name).is_some(),
            [name, op @ .., lit] if !op.is_empty() => {
                let op: String = op.iter().map(|t| t.text(sql)).collect();
                let literal = matches!(lit.kind, TokKind::Number | TokKind::String)
                    || ["NULL", "TRUE", "FALSE"]
                        .iter()
                        .any(|k| lit.is_word(sql, k));
                ident_text(sql, name).is_some()
                    && literal
                    && (op == ":=" || (op == ":=-" && lit.kind == TokKind::Number))
            }
            _ => false,
        })
}

/// The name a dashboard's `CREATE TEMP MACRO` statement defines, if `sql`
/// is one (#1249): a server must refuse one that shadows a function.
pub fn created_macro(sql: &str) -> Option<String> {
    match classify(sql.trim().trim_end_matches(';')) {
        Ok(Setup::Macro { name, .. }) => Some(name),
        _ => None,
    }
}

/// May a dashboard's `CREATE TEMP MACRO` use `name` (#1249)? A TEMP macro
/// comes first in DuckDB's lookup, so one named like a function shadows it
/// for every later statement of the session — `getvariable` would answer
/// for the server's own claim checks. Refused: any name a function already
/// has (`duck`'s catalog), and the server's own prefixes.
pub fn check_macro_name(duck: &mut dyn Duck, name: &str) -> Result<(), String> {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("__") || lower.starts_with("anofox") {
        return Err(format!("CREATE TEMP MACRO {name}: a reserved name"));
    }
    let n = first_value(
        duck,
        &format!(
            "SELECT count(*)::VARCHAR FROM duckdb_functions() WHERE lower(function_name) = {}",
            sql_string_literal(&lower)
        ),
    )?;
    if n != "0" {
        return Err(format!(
            "CREATE TEMP MACRO {name}: a function of that name exists, and the macro would replace it"
        ));
    }
    Ok(())
}

/// The query DuckDB must accept for dashboard statement `sql`: the statement
/// itself, the query of `CREATE TEMP … AS <query>`, or `SELECT <expr>` for
/// `SET VARIABLE`. Any other statement is an error.
pub fn statement_query(sql: &str) -> Result<String, String> {
    let sql = sql.trim().trim_end_matches(';');
    Ok(match classify(sql)? {
        Setup::Query => sql.to_string(),
        Setup::Create { body, .. } => body.to_string(),
        Setup::SetVariable { expr, .. } => format!("SELECT {expr}"),
        // a body with its parameters as plain names: parsed, never bound
        Setup::Macro { body, table, .. } => {
            if table {
                body.to_string()
            } else {
                format!("SELECT {body}")
            }
        }
    })
}

/// #194 A3: is `query` (a mapping view's body) admissible — the mapping
/// variant of the classifier (plan §4): the reviewed function list, no
/// macros, no `getvariable`, tables only from `source`, table functions
/// only `range` / `generate_series` / `unnest`. `--conform` and the agent
/// start both call this, so they agree.
/// Returns the query's parse tree, as DuckDB gave it (the scope check
/// reads it too).
pub fn check_mapping(duck: &mut dyn Duck, query: &str) -> Result<Value, String> {
    let enf = Enforcer {
        policy: Policy {
            tables: Vec::new(),
            table_functions: Vec::new(),
            functions: Vec::new(),
        },
        default_db: String::new(),
        bodies: Vec::new(),
        denied_functions: denied_macros(duck)?,
        user_macros: HashMap::new(),
    };
    let tree = serialize(duck, query)?;
    let mut ast = tree.clone();
    let none = HashSet::new();
    Walker::new(Mode::Mapping, &enf, &none).walk(&mut ast["statements"])?;
    Ok(tree)
}

/// #982 (plan §4 R6): an agent's dashboard statements (`stmts` as a
/// [`crate::sql::Panel`] plan gives them) through the panel variant of the
/// implicit classifier — what agent mode runs when no access policy does
/// (`"policy": "none"`). The statements a locked server accepts under a
/// policy only; `default_db`'s schemas are the only qualifiers allowed.
/// The first refusal, with its statement's index.
pub fn check_panels(
    duck: &mut dyn Duck,
    stmts: &[(bool, String)],
    default_db: &str,
    contract: Option<&HashSet<String>>,
) -> Result<(), (usize, String)> {
    let enf = Enforcer {
        policy: Policy {
            tables: Vec::new(),
            table_functions: Vec::new(),
            functions: Vec::new(),
        },
        default_db: default_db.to_string(),
        bodies: Vec::new(),
        denied_functions: denied_macros(duck).map_err(|e| (0, e))?,
        user_macros: HashMap::new(),
    };
    let schemas: HashSet<String> = duck
        .rows(&format!(
            "SELECT lower(schema_name)::VARCHAR FROM duckdb_schemas() WHERE database_name = {}",
            sql_string_literal(default_db)
        ))
        .map_err(|e| (0, e))?
        .into_iter()
        .filter_map(|r| r.into_iter().next().flatten())
        .collect();
    // the TEMP objects the statements before create
    let mut temps: HashSet<String> = HashSet::new();
    for (i, (_, sql)) in stmts.iter().enumerate() {
        let sql = sql.trim().trim_end_matches(';');
        let mut created = None;
        let query = match classify(sql).map_err(|e| (i, e))? {
            Setup::Query => sql.to_string(),
            Setup::Create { name, body, .. } => {
                let lower = name.to_ascii_lowercase();
                if lower.starts_with(RESERVED_PREFIX) {
                    return Err((i, format!("'{name}' is a reserved name")));
                }
                created = Some(lower);
                body.to_string()
            }
            Setup::SetVariable { name, expr } => {
                let lower = name.to_ascii_lowercase();
                if lower.starts_with(CLAIM_PREFIX) || lower.starts_with(RESERVED_PREFIX) {
                    return Err((i, format!("variable '{name}' is set by the server")));
                }
                format!("SELECT {expr}")
            }
            Setup::Macro { name, .. } => {
                return Err((
                    i,
                    format!("CREATE TEMP MACRO {name}: an agent's dashboard can't define macros"),
                ));
            }
        };
        let mut ast = serialize(duck, &query).map_err(|e| (i, e))?;
        let mut w = Walker::new(Mode::Panel, &enf, &temps);
        w.panel = Some((&schemas, contract));
        w.walk(&mut ast["statements"]).map_err(|e| (i, e))?;
        temps.extend(created);
    }
    Ok(())
}

/// DuckDB's parse tree of one query (`json_serialize_sql`), for checks on
/// its shape (#194 A3's scope-column check).
pub fn parse_tree(duck: &mut dyn Duck, query: &str) -> Result<Value, String> {
    serialize(duck, query)
}

/// Is `sql` exactly one query, by DuckDB's parser (`json_serialize_sql`
/// parses without binding or running, and serialises only SELECT
/// statements: `EXPLAIN`, `PREPARE`, `COPY`, `PRAGMA`, `CALL`, … fail)?
pub fn check_query(duck: &mut dyn Duck, sql: &str) -> Result<(), String> {
    serialize(duck, sql).map(|_| ())
}

const MACROS_SQL: &str = "SELECT DISTINCT lower(function_name)::VARCHAR, internal::VARCHAR, \
     coalesce(macro_definition, '')::VARCHAR FROM duckdb_functions() \
     WHERE function_type IN ('macro', 'table_macro')";

impl Enforcer {
    /// Check `policy` against the snapshot whose default database is
    /// `default_db`: every table and column it names exists, no relation uses
    /// a reserved name, and each row filter parses, reads only claims and
    /// binds. The row filters are qualified with the snapshot's names.
    pub fn compile(
        policy: &Policy,
        duck: &mut dyn Duck,
        default_db: &str,
    ) -> Result<Enforcer, String> {
        Self::compile_with(policy, duck, default_db, &HashMap::new())
    }

    /// [`compile`](Self::compile), with policy tables whose rows the server
    /// builds per connection (#736, write-back): `redirect` maps a policy
    /// table (lower-case `schema.table`) to the TEMP table its view reads
    /// instead of the snapshot's (`temp.main.<name>`, base ⊕ saved rows),
    /// so its row filter and column rules apply to those rows. The filter is
    /// checked against the snapshot's table (the TEMP one has its columns).
    /// Any row filter that reads a redirected table reads its TEMP table
    /// too (#1220): the server must build it wherever such a view is made.
    pub fn compile_with(
        policy: &Policy,
        duck: &mut dyn Duck,
        default_db: &str,
        redirect: &HashMap<String, String>,
    ) -> Result<Enforcer, String> {
        let mut enf = Enforcer {
            policy: policy.clone(),
            default_db: default_db.to_string(),
            bodies: Vec::new(),
            denied_functions: HashSet::new(),
            user_macros: HashMap::new(),
        };
        (enf.denied_functions, enf.user_macros) = classify_macros(duck, &enf)?;
        let reserved = duck.rows(&format!(
            "SELECT (database_name || '.' || schema_name || '.' || table_name)::VARCHAR FROM duckdb_tables() \
             WHERE lower(table_name) LIKE '{RESERVED_PREFIX}%' UNION ALL \
             SELECT (database_name || '.' || schema_name || '.' || view_name)::VARCHAR FROM duckdb_views() \
             WHERE NOT internal AND lower(view_name) LIKE '{RESERVED_PREFIX}%'"
        ))?;
        if let Some(r) = reserved.first().and_then(|r| r[0].clone()) {
            return Err(format!(
                "the snapshot has a table or view with a reserved name ({r}): rename it"
            ));
        }
        for t in &policy.tables {
            let cols: Vec<String> = duck
                .rows(&format!(
                    "SELECT column_name::VARCHAR FROM duckdb_columns() \
                     WHERE database_name = {} AND lower(schema_name) = lower({}) AND lower(table_name) = lower({})",
                    sql_string_literal(default_db),
                    sql_string_literal(&t.schema),
                    sql_string_literal(&t.table)
                ))?
                .into_iter()
                .filter_map(|r| r.into_iter().next().flatten())
                .collect();
            if cols.is_empty() {
                return Err(format!(
                    "policy: table '{}' does not exist in database '{default_db}'",
                    t.name()
                ));
            }
            for c in &t.columns {
                if !cols.iter().any(|x| x.eq_ignore_ascii_case(&c.column)) {
                    return Err(format!(
                        "policy: table '{}' has no column '{}'",
                        t.name(),
                        c.column
                    ));
                }
            }
            let base = format!(
                "{}.{}.{}",
                quote_ident(default_db),
                quote_ident(&t.schema),
                quote_ident(&t.table)
            );
            let key = format!("{}.{}", t.schema, t.table).to_ascii_lowercase();
            let internal = redirect.get(&key);
            if let Some(n) = internal {
                if !n.starts_with(RESERVED_PREFIX) {
                    return Err(format!("policy: '{n}' is not a server name"));
                }
            }
            // `redirected`: the condition's own reads of redirected tables
            // go to their TEMP tables too (#1220) — not for the bind check,
            // which runs before any TEMP table exists.
            let body_for = |duck: &mut dyn Duck,
                            target: &str,
                            redirected: bool|
             -> Result<String, String> {
                Ok(match &t.rows {
                    None => format!("SELECT * FROM {target}"),
                    Some(cond) => {
                        let sql = format!("SELECT * FROM {target} WHERE ({cond})");
                        let none = HashSet::new();
                        let mut ast = serialize(duck, &sql)
                            .map_err(|e| format!("policy: rows of '{}': {e}", t.name()))?;
                        if !only_a_filter(&ast["statements"][0]["node"]) {
                            return Err(format!(
                                "policy: rows of '{}' must be one condition (it ends the WHERE clause)",
                                t.name()
                            ));
                        }
                        // The target is already qualified, so only the
                        // condition can change.
                        let mut w = Walker::new(Mode::Rows, &enf, &none);
                        if redirected {
                            w.rows_redirect = Some(redirect);
                        }
                        w.walk(&mut ast["statements"])
                            .map_err(|e| format!("policy: rows of '{}': {e}", t.name()))?;
                        deserialize(duck, &ast)?
                    }
                })
            };
            // Binds? Against the snapshot's table (claims are unset here:
            // getvariable() is NULL); a redirected table has its columns.
            let checked = body_for(duck, &base, false)?;
            duck.rows(&format!(
                "SELECT count(*)::VARCHAR FROM ({checked}) AS {} LIMIT 0",
                quote_ident(&t.table)
            ))
            .map_err(|e| format!("policy: rows of '{}': {e}", t.name()))?;
            let body = match internal {
                Some(n) => body_for(duck, &format!("temp.main.{}", quote_ident(n)), true)?,
                None if redirect.is_empty() => checked,
                None => body_for(duck, &base, true)?,
            };
            enf.bodies.push(body);
        }
        Ok(enf)
    }

    /// Rewrite one dashboard (`(is_setup, sql)` statements, as planned).
    /// `Err((statement index, reason))` for the first statement the policy
    /// refuses. `server_temps` (#517 S3, plan §5): names the server itself
    /// provides before any dashboard statement runs (`viewer_state`,
    /// `viewer_state_latest`, for a state-enabled dashboard) — references
    /// to them are accepted the same way a dashboard's own `CREATE TEMP`
    /// would make a later reference accepted, but no `CREATE` for one of
    /// these names ever reaches here (the server creates them in Rust, not
    /// SQL); empty for every dashboard that isn't state-enabled.
    pub fn rewrite_script(
        &self,
        duck: &mut dyn Duck,
        stmts: &[(bool, String)],
        server_temps: &[&str],
    ) -> Result<Script, (usize, String)> {
        let mut out = Script::default();
        let mut all = BTreeSet::new();
        for (i, r) in self
            .rewrite_each(duck, stmts, server_temps)
            .into_iter()
            .enumerate()
        {
            let (text, used, cols) = r.map_err(|e| (i, e))?;
            all.extend(used.iter().copied());
            out.stmts.push((stmts[i].0, text));
            out.uses.push((used, cols));
        }
        out.tables = all.into_iter().collect();
        Ok(out)
    }

    /// Rewrite every statement, carrying on after a refusal (for the lint):
    /// the rewritten SQL, the policy tables and the column names it uses.
    /// `server_temps`: see [`Self::rewrite_script`].
    #[allow(clippy::type_complexity)]
    pub fn rewrite_each(
        &self,
        duck: &mut dyn Duck,
        stmts: &[(bool, String)],
        server_temps: &[&str],
    ) -> Vec<Result<(String, BTreeSet<usize>, BTreeSet<String>), String>> {
        let mut temps: HashSet<String> = server_temps
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        stmts
            .iter()
            .map(|(_, sql)| {
                let sql = sql.trim().trim_end_matches(';');
                match classify(sql)? {
                    Setup::Query => self.rewrite_query(duck, sql, &temps),
                    Setup::Create { head, name, body } => {
                        let lower = name.to_ascii_lowercase();
                        if lower.starts_with(RESERVED_PREFIX) {
                            return Err(format!("'{name}' is a reserved name"));
                        }
                        let r = self.rewrite_query(duck, body, &temps);
                        // Later statements mean the temp object, even if this
                        // one was refused.
                        temps.insert(lower);
                        let (q, used, cols) = r?;
                        Ok((format!("{head} {} AS {q}", quote_ident(&name)), used, cols))
                    }
                    Setup::SetVariable { name, expr } => {
                        let lower = name.to_ascii_lowercase();
                        if lower.starts_with(CLAIM_PREFIX) || lower.starts_with(RESERVED_PREFIX) {
                            return Err(format!("variable '{name}' is set by the server"));
                        }
                        if !valid_ident(&name) {
                            return Err(format!("invalid variable name '{name}'"));
                        }
                        let (q, used, cols) =
                            self.rewrite_query(duck, &format!("SELECT {expr}"), &temps)?;
                        Ok((crate::host::serving::set_variable(&name, &format!("({q})")), used, cols))
                    }
                    // a body would run outside the per-request views
                    Setup::Macro { name, .. } => Err(format!(
                        "CREATE TEMP MACRO {name} is not allowed under an access policy: define it in the init script (a scalar macro whose body reads no table can be called there)"
                    )),
                }
            })
            .collect()
    }

    /// Rewrite one query, then parse the result again and verify it.
    fn rewrite_query(
        &self,
        duck: &mut dyn Duck,
        sql: &str,
        temps: &HashSet<String>,
    ) -> Result<(String, BTreeSet<usize>, BTreeSet<String>), String> {
        let mut ast = serialize(duck, sql)?;
        let mut w = Walker::new(Mode::Rewrite, self, temps);
        w.walk(&mut ast["statements"])?;
        let text = deserialize(duck, &ast)?;
        let mut again = serialize(duck, &text)
            .map_err(|e| format!("internal: the rewritten query does not parse: {e}"))?;
        Walker::new(Mode::Verify, self, temps).walk(&mut again["statements"])?;
        Ok((text, w.used, w.columns))
    }

    /// The statements that create the views of `tables` for `viewer`. Run
    /// them per request, after the claim variables are set and before the
    /// dashboard's (rewritten) statements.
    pub fn view_statements(&self, tables: &[usize], viewer: &Viewer) -> Vec<String> {
        tables
            .iter()
            .filter_map(|&i| Some((i, self.policy.tables.get(i)?, self.bodies.get(i)?)))
            .map(|(i, t, body)| {
                let (mut exclude, mut replace) = (Vec::new(), Vec::new());
                for c in &t.columns {
                    if c.allows(viewer) {
                        continue;
                    }
                    let q = quote_ident(&c.column);
                    match c.otherwise {
                        Mask::Deny => exclude.push(q),
                        Mask::Null => replace.push(format!("(CASE WHEN false THEN {q} END) AS {q}")),
                        Mask::Mask => replace.push(format!(
                            "(CASE WHEN {q} IS NULL THEN NULL ELSE '****' END) AS {q}"
                        )),
                        // A keyed HMAC, separated by column (the same value
                        // hashes differently in another column); the key
                        // lives in the server, not in this SQL.
                        Mask::Hash => replace.push(format!(
                            "{HASH_FUNCTION}({}, CAST({q} AS VARCHAR)) AS {q}",
                            sql_string_literal(&hash_domain(t, &c.column))
                        )),
                    }
                }
                let mut proj = String::from("*");
                if !exclude.is_empty() {
                    proj.push_str(&format!(" EXCLUDE ({})", exclude.join(", ")));
                }
                if !replace.is_empty() {
                    proj.push_str(&format!(" REPLACE ({})", replace.join(", ")));
                }
                format!(
                    "CREATE OR REPLACE TEMP VIEW {VIEW_PREFIX}{i} AS SELECT {proj} FROM ({body}) AS {}",
                    quote_ident(&t.table)
                )
            })
            .collect()
    }

    /// Lint: the columns statement `uses` references that `viewer`s outside
    /// an allow list can't see — `(table, rule)`.
    pub fn restricted_columns<'a>(
        &'a self,
        uses: &(BTreeSet<usize>, BTreeSet<String>),
    ) -> Vec<(&'a TablePolicy, &'a ColumnRule)> {
        let (tables, cols) = uses;
        tables
            .iter()
            .filter_map(|&i| self.policy.tables.get(i))
            .flat_map(|t| {
                t.columns
                    .iter()
                    .filter(|c| cols.contains(&c.column.to_ascii_lowercase()))
                    .map(move |c| (t, c))
            })
            .collect()
    }
}

/// The column id that separates the `hash` mask's inputs:
/// `["schema","table","column"]` (lower case, JSON — unambiguous).
pub fn hash_domain(t: &TablePolicy, column: &str) -> String {
    serde_json::json!([
        t.schema.to_ascii_lowercase(),
        t.table.to_ascii_lowercase(),
        column.to_ascii_lowercase()
    ])
    .to_string()
}

/// Is `node` still `SELECT * FROM <target> WHERE <condition>` — nothing
/// the condition text could have added (a UNION, GROUP BY, LIMIT, …)?
fn only_a_filter(node: &Value) -> bool {
    let empty = |k: &str| match node.get(k) {
        None | Some(Value::Null) => true,
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    };
    node.get("type").and_then(Value::as_str) == Some("SELECT_NODE")
        && node.pointer("/from_table/type").and_then(Value::as_str) == Some("BASE_TABLE")
        && node
            .pointer("/cte_map/map")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        && node
            .get("select_list")
            .and_then(Value::as_array)
            .is_some_and(|l| {
                l.len() == 1 && l[0].get("class").and_then(Value::as_str) == Some("STAR")
            })
        && [
            "modifiers",
            "group_expressions",
            "group_sets",
            "having",
            "qualify",
            "sample",
        ]
        .iter()
        .all(|k| empty(k))
        && node.get("where_clause").is_some_and(|w| !w.is_null())
}

/// Macros a dashboard may not call: every user macro, and the built-in ones
/// whose body reads tables (`pg_get_viewdef`, …) or calls such a macro.
fn denied_macros(duck: &mut dyn Duck) -> Result<HashSet<String>, String> {
    let rows = duck.rows(MACROS_SQL)?;
    let mut denied = HashSet::new();
    let mut builtin = Vec::new();
    for r in rows {
        let name = r.first().cloned().flatten().unwrap_or_default();
        let internal = r.get(1).cloned().flatten().as_deref() == Some("true");
        let def = r.get(2).cloned().flatten().unwrap_or_default();
        if internal {
            builtin.push((name, def));
        } else {
            denied.insert(name);
        }
    }
    let words = |def: &str| -> HashSet<String> {
        lex::tokenize(def)
            .into_iter()
            .filter(|t| t.kind == TokKind::Word || t.kind == TokKind::QuotedIdent)
            .filter_map(|t| ident_text(def, &t))
            .map(|w| w.to_ascii_lowercase())
            .collect()
    };
    let builtin: Vec<(String, HashSet<String>)> =
        builtin.into_iter().map(|(n, d)| (n, words(&d))).collect();
    loop {
        let before = denied.len();
        for (name, w) in &builtin {
            if ["select", "from", "table", "query", "query_table"]
                .iter()
                .any(|k| w.contains(*k))
                || w.iter().any(|x| denied.contains(x))
            {
                denied.insert(name.clone());
            }
        }
        if denied.len() == before {
            return Ok(denied);
        }
    }
}

const USER_MACROS_SQL: &str = "SELECT lower(function_name)::VARCHAR, function_type::VARCHAR, \
     len(parameters)::VARCHAR, coalesce(macro_definition, '')::VARCHAR FROM duckdb_functions() \
     WHERE NOT internal AND function_type IN ('macro', 'table_macro')";

/// #1216: which of the snapshot's own macros a dashboard statement may call,
/// and the rest of [`denied_macros`]. A macro is allowed when it is a scalar
/// macro, its name is no built-in function's or internal macro's, and every
/// overload's body passes [`Mode::Macro`]: no table, no table function, only
/// allowed functions and allowed macros (found by a fixpoint, so a macro may
/// call another). Returns (denied, allowed name → most parameters).
fn classify_macros(
    duck: &mut dyn Duck,
    enf: &Enforcer,
) -> Result<(HashSet<String>, HashMap<String, usize>), String> {
    let denied_all = denied_macros(duck)?;
    let internal: HashSet<String> = duck
        .rows(&format!("{MACROS_SQL} AND internal"))?
        .into_iter()
        .filter_map(|r| r.into_iter().next().flatten())
        .collect();
    // name → (a table macro among its overloads, most parameters, bodies)
    let mut groups: HashMap<String, (bool, usize, Vec<String>)> = HashMap::new();
    for r in duck.rows(USER_MACROS_SQL)? {
        let col = |k: usize| r.get(k).cloned().flatten().unwrap_or_default();
        let g = groups.entry(col(0)).or_default();
        g.0 |= col(1) != "macro";
        g.1 = g.1.max(col(2).parse().unwrap_or(usize::MAX));
        g.2.push(col(3));
    }
    let mut allowed: HashMap<String, usize> = HashMap::new();
    loop {
        let mut changed = false;
        for (name, (table_macro, params, bodies)) in &groups {
            if *table_macro
                || allowed.contains_key(name)
                || internal.contains(name)
                || functions().get(false, name).is_some()
                || functions().get(true, name).is_some()
            {
                continue;
            }
            let mut probe = enf.clone();
            probe.denied_functions = denied_all
                .iter()
                .filter(|d| !allowed.contains_key(*d) && *d != name)
                .cloned()
                .collect();
            // itself: allowed while its own body is checked (DuckDB refuses
            // a recursive macro at bind time anyway)
            probe.user_macros = allowed.clone();
            probe.user_macros.insert(name.clone(), 0);
            if bodies
                .iter()
                .all(|b| macro_body_ok(duck, &probe, b).is_ok())
            {
                allowed.insert(name.clone(), *params);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let denied = denied_all
        .into_iter()
        .filter(|d| !allowed.contains_key(d))
        .collect();
    Ok((denied, allowed))
}

/// A scalar macro's body (as the catalog prints it) through [`Mode::Macro`].
fn macro_body_ok(duck: &mut dyn Duck, enf: &Enforcer, body: &str) -> Result<(), String> {
    if body.trim().is_empty() {
        return Err("no body".into());
    }
    let mut ast = serialize(duck, &format!("SELECT {body}"))?;
    if ast["statements"].as_array().map_or(0, Vec::len) != 1 {
        return Err("not one expression".into());
    }
    let temps = HashSet::new();
    Walker::new(Mode::Macro, enf, &temps).walk(&mut ast["statements"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_policy() {
        let p = Policy::parse(
            r#"{"tables": {
                "sales": {"rows": "region = getvariable('__claim_region')",
                          "columns": {"margin": {"allow_groups": ["finance"], "else": "null"},
                                      "email": "hash", "ssn": "deny"}},
                "ref.regions": {"rows": true}},
              "table_functions": ["read_parquet"]}"#,
        )
        .unwrap();
        assert_eq!(p.tables.len(), 2);
        let s = &p.tables[p.find("", "SALES").unwrap()];
        assert_eq!(s.schema, "main");
        assert!(s.rows.is_some());
        let m = s.rule("Margin").unwrap();
        assert_eq!(
            (m.otherwise, m.groups.clone()),
            (Mask::Null, vec!["finance".to_string()])
        );
        assert_eq!(s.rule("email").unwrap().otherwise, Mask::Hash);
        assert_eq!(s.rule("ssn").unwrap().otherwise, Mask::Deny);
        let r = &p.tables[p.find("ref", "regions").unwrap()];
        assert_eq!(
            (r.rows.as_deref(), r.name()),
            (None, "ref.regions".to_string())
        );
        assert!(p.find("", "regions").is_none(), "schema matters");
        assert_eq!(p.table_functions, vec!["read_parquet".to_string()]);
    }

    #[test]
    fn policy_mistakes_are_errors() {
        for bad in [
            r#"[]"#,
            r#"{"tables": {"t": {}}}"#,
            r#"{"tables": {"t": {"rows": false}}}"#,
            r#"{"tables": {"t": {"rows": ""}}}"#,
            r#"{"tables": {"t": {"rows": true, "colums": {}}}}"#,
            r#"{"tables": {"t": {"rows": true, "columns": {"c": "hide"}}}}"#,
            r#"{"tables": {"t": {"rows": true, "columns": {"c": {"allow_group": ["x"]}}}}}"#,
            r#"{"tables": {"t": {"rows": true, "columns": {"c": {"allow_groups": "x"}}}}}"#,
            r#"{"tables": {"a.b.c": {"rows": true}}}"#,
            r#"{"tables": {"t; DROP": {"rows": true}}}"#,
            r#"{"tables": {"__anofox_rls_0": {"rows": true}}}"#,
            r#"{"tables": {"t": {"rows": true}, "T": {"rows": true}}}"#,
            r#"{"table_functions": ["query"]}"#,
            r#"{"table_functions": ["duckdb_tables"]}"#,
            r#"{"tabels": {}}"#,
        ] {
            assert!(Policy::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn column_rules_follow_the_viewer() {
        let rule = ColumnRule {
            column: "salary".into(),
            groups: vec!["hr".into()],
            users: vec!["ceo@x".into()],
            otherwise: Mask::Null,
        };
        let v = |u: Option<&str>, g: &[&str]| Viewer {
            user: u.map(str::to_string),
            groups: g.iter().map(|s| s.to_string()).collect(),
        };
        assert!(rule.allows(&v(Some("a"), &["hr"])));
        assert!(rule.allows(&v(Some("ceo@x"), &[])));
        assert!(!rule.allows(&v(Some("a"), &["HR"])), "groups are exact");
        assert!(!rule.allows(&v(None, &[])));
        assert_eq!(rule.audience(), "groups hr; users ceo@x");
    }

    #[test]
    fn setup_statements_are_classified() {
        assert!(matches!(classify("SELECT 1"), Ok(Setup::Query)));
        assert!(matches!(
            classify("WITH a AS (SELECT 1) FROM a"),
            Ok(Setup::Query)
        ));
        match classify("create or replace temporary table \"My T\" as select 1") {
            Ok(Setup::Create { head, name, body }) => {
                assert_eq!(head, "CREATE OR REPLACE TEMP TABLE");
                assert_eq!(name, "My T");
                assert_eq!(body.trim(), "select 1");
            }
            _ => panic!(),
        }
        match classify("SET VARIABLE lo = (SELECT min(x) FROM t)") {
            Ok(Setup::SetVariable { name, expr }) => {
                assert_eq!(name, "lo");
                assert_eq!(expr.trim(), "(SELECT min(x) FROM t)");
            }
            _ => panic!(),
        }
        // #1249: a TEMP macro, scalar or table
        match classify("CREATE OR REPLACE TEMP MACRO twice(x, y := 2) AS x * y") {
            Ok(Setup::Macro { name, body, table }) => {
                assert_eq!(name, "twice");
                assert_eq!(body.trim(), "x * y");
                assert!(!table);
            }
            _ => panic!(),
        }
        match classify("create temporary macro \"P\"(n) as table select * from range(n)") {
            Ok(Setup::Macro { name, body, table }) => {
                assert_eq!(name, "P");
                assert_eq!(body.trim(), "select * from range(n)");
                assert!(table);
            }
            _ => panic!(),
        }
        assert_eq!(
            statement_query("CREATE TEMP MACRO twice(x) AS 2 * x;").unwrap(),
            "SELECT  2 * x"
        );
        assert_eq!(
            created_macro("CREATE TEMP MACRO m() AS 1").as_deref(),
            Some("m")
        );
        for ok in [
            "CREATE TEMP MACRO m(a, b := 2, c := 'x', d := NULL, e := -1.5) AS a",
            "CREATE TEMP MACRO m(\"A b\") AS 1",
        ] {
            assert!(matches!(classify(ok), Ok(Setup::Macro { .. })), "{ok}");
        }
        assert_eq!(created_macro("CREATE TEMP VIEW v AS SELECT 1"), None);
        for bad in [
            "CREATE TABLE t AS SELECT 1",
            "CREATE TEMP TABLE t (a INT)",
            "CREATE MACRO m() AS 1",
            "CREATE TEMP MACRO main.m() AS 1",
            "CREATE TEMP MACRO m AS 1",
            "CREATE TEMP MACRO m(a) AS a, (a, b) AS a + b",
            "CREATE TEMP MACRO m(a) 1",
            "CREATE TEMP MACRO m(a := (SELECT 1)) AS a",
            "CREATE TEMP MACRO m(a := current_setting('threads')) AS a",
            "CREATE TEMP MACRO m(a,) AS a",
            "CREATE TEMP MACRO m(a INTEGER) AS a",
            "CREATE TEMP TABLE main.t AS SELECT 1",
            "INSERT INTO t SELECT 1",
            "PIVOT sales ON region USING sum(x)",
            "SET threads = 1",
            "RESET VARIABLE x",
            "ATTACH 'x.db'",
            "COPY t TO 'x.csv'",
        ] {
            assert!(classify(bad).is_err(), "{bad}");
        }
    }

    /// A walk over hand-written trees (the DuckDB-backed tests are in
    /// `tests/policy_duckdb.rs`).
    fn enforcer(policy: &str) -> Enforcer {
        Enforcer {
            policy: Policy::parse(policy).unwrap(),
            default_db: "db".into(),
            bodies: Vec::new(),
            denied_functions: ["pg_get_viewdef".to_string()].into_iter().collect(),
            user_macros: HashMap::new(),
        }
    }

    fn base(name: &str) -> Value {
        serde_json::json!({"type": "BASE_TABLE", "alias": "", "sample": null,
            "schema_name": "", "table_name": name, "catalog_name": "", "at_clause": null})
    }

    #[test]
    fn walk_replaces_tables_and_renames_ctes() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps = HashSet::new();
        // WITH s AS (FROM sales) FROM s, sales
        let mut ast = serde_json::json!({"type": "SELECT_NODE", "modifiers": [],
            "cte_map": {"map": [{"key": "s", "value": {"query": {"node": {
                "type": "SELECT_NODE", "modifiers": [], "cte_map": {"map": []},
                "from_table": base("sales")}}}}]},
            "from_table": {"type": "JOIN", "alias": "", "sample": null,
                "left": base("s"), "right": base("Sales")}});
        let mut w = Walker::new(Mode::Rewrite, &enf, &temps);
        w.walk(&mut ast).unwrap();
        assert_eq!(ast["cte_map"]["map"][0]["key"], "__anofox_cte_1");
        let inner = &ast["cte_map"]["map"][0]["value"]["query"]["node"]["from_table"];
        assert_eq!(
            (
                &inner["catalog_name"],
                &inner["table_name"],
                &inner["alias"]
            ),
            (&"temp".into(), &"__anofox_rls_0".into(), &"sales".into())
        );
        let l = &ast["from_table"]["left"];
        assert_eq!(
            (&l["table_name"], &l["alias"]),
            (&"__anofox_cte_1".into(), &"s".into())
        );
        assert_eq!(ast["from_table"]["right"]["table_name"], "__anofox_rls_0");
        assert_eq!(w.used.iter().copied().collect::<Vec<_>>(), vec![0]);
    }

    /// #357: DuckDB 2.0's `json_deserialize_sql` prints a table reference
    /// from `qualified_name.path`, ignoring `catalog_name`/`schema_name`/
    /// `table_name`. A rename that left a stale `qualified_name` in place
    /// would make 2.0 print the *original* table, which then fails
    /// `Mode::Verify` ("internal: rewrite left table") once reparsed. The
    /// rewrite must drop it so only the fields it actually updates survive.
    #[test]
    fn rewrite_drops_a_stale_qualified_name_on_rename() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps = HashSet::new();
        let mut t = base("sales");
        t["qualified_name"] = serde_json::json!({"path": ["sales"]});
        Walker::new(Mode::Rewrite, &enf, &temps)
            .walk(&mut t)
            .unwrap();
        assert_eq!(t["table_name"], "__anofox_rls_0");
        assert!(
            t.get("qualified_name").is_none(),
            "a stale qualified_name survived the rename: {t:?}"
        );
        // Renaming to a CTE or a dashboard's own temp object must drop it too.
        let temps: HashSet<String> = ["mine".to_string()].into_iter().collect();
        let mut t = base("mine");
        t["qualified_name"] = serde_json::json!({"path": ["mine"]});
        Walker::new(Mode::Rewrite, &enf, &temps)
            .walk(&mut t)
            .unwrap();
        assert!(t.get("qualified_name").is_none(), "{t:?}");
    }

    /// #357: DuckDB 2.0 flattened a recursive CTE's bound query from
    /// `value.query.node` to `value.query_node`. `Walker::ctes` detected
    /// "is this CTE recursive" (so it can see itself inside its own body) by
    /// pointing at the first shape only, so on 2.0 every recursive CTE
    /// looked non-recursive and its self-reference failed ("recursive CTE
    /// 'r' outside its WITH" from `object()`'s own `RECURSIVE_CTE_NODE`
    /// check, or — for a plain self-reference typed as `BASE_TABLE`, as
    /// `tests/policy_duckdb.rs` exercises against a real DuckDB — "table …
    /// has no access policy").
    #[test]
    fn recursive_ctes_see_themselves_on_both_json_serialize_sql_shapes() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps = HashSet::new();
        // WITH RECURSIVE r AS (FROM sales UNION ALL FROM r) FROM r
        let node = serde_json::json!({"type": "RECURSIVE_CTE_NODE", "cte_name": "r",
            "cte_map": {"map": []}, "modifiers": [],
            "left": base("sales"), "right": base("r")});
        // DuckDB 2.0: `value.query_node` is the node directly. DuckDB ≤1.x:
        // `value.query.node` wraps it in `{named_param_map, node}`.
        let shapes = [
            ("query_node", serde_json::json!(node)),
            (
                "query",
                serde_json::json!({"named_param_map": [], "node": node}),
            ),
        ];
        for (query_key, value) in shapes {
            let mut ast = serde_json::json!({"type": "SELECT_NODE", "modifiers": [],
                "cte_map": {"map": [{"key": "r", "value": {query_key: value}}]},
                "from_table": base("r")});
            Walker::new(Mode::Rewrite, &enf, &temps)
                .walk(&mut ast)
                .unwrap_or_else(|e| panic!("{query_key}: {e}"));
            let node_path = if query_key == "query_node" {
                ast["cte_map"]["map"][0]["value"]["query_node"].clone()
            } else {
                ast["cte_map"]["map"][0]["value"]["query"]["node"].clone()
            };
            assert_eq!(
                node_path["right"]["table_name"], "__anofox_cte_1",
                "{query_key}"
            );
            assert_eq!(
                ast["from_table"]["table_name"], "__anofox_cte_1",
                "{query_key}"
            );
        }
    }

    #[test]
    fn walk_fails_closed() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps = HashSet::new();
        let run = |mut v: Value| Walker::new(Mode::Rewrite, &enf, &temps).walk(&mut v);
        assert!(run(base("payroll"))
            .unwrap_err()
            .contains("no access policy"));
        let mut q = base("sales");
        q["catalog_name"] = "db".into();
        assert!(run(q).unwrap_err().contains("qualified"));
        let mut q = base("sales");
        q["at_clause"] = serde_json::json!({"unit": "VERSION"});
        assert!(run(q).is_err());
        let tf = |f: &str| {
            serde_json::json!({"type": "TABLE_FUNCTION", "alias": "", "sample": null,
                "function": {"class": "FUNCTION", "type": "FUNCTION", "function_name": f,
                    "schema": "", "catalog": "", "children": []}})
        };
        assert!(run(tf("query")).is_err());
        assert!(run(tf("duckdb_tables")).is_err());
        assert!(
            run(tf("read_parquet")).is_err(),
            "not allowed by this policy"
        );
        assert!(run(tf("range")).is_ok());
        let call = serde_json::json!({"class": "FUNCTION", "type": "FUNCTION",
            "function_name": "PG_GET_VIEWDEF", "children": []});
        assert!(run(call).unwrap_err().contains("macro"));
        // sec-review-362.md L-1: unlike `icu_collate_*`, there is no
        // `collate_*` wildcard — every `collate_<locale>` DuckDB 2.0 added
        // (#357) is listed individually in policy_functions.txt, so a
        // locale that isn't listed still fails closed through the ordinary
        // "not on the reviewed function list" path.
        let scalar = |f: &str| {
            serde_json::json!({"class": "FUNCTION", "type": "FUNCTION",
                "function_name": f, "children": []})
        };
        assert!(
            run(scalar("collate_zzz"))
                .unwrap_err()
                .contains("reviewed function list"),
            "an unlisted collate_<locale> must be denied, not fall through a wildcard"
        );
        assert!(
            run(scalar("collate_de")).is_ok(),
            "but a locale this file does list is allowed"
        );
        let show = serde_json::json!({"type": "SHOW_REF", "alias": "", "sample": null,
            "table_name": "\"tables\"", "query": null});
        assert!(run(show).is_err());
        let odd = serde_json::json!({"type": "COLUMN_DATA", "alias": "", "sample": null});
        assert!(run(odd).is_err());
        let node =
            serde_json::json!({"type": "STATEMENT_NODE", "modifiers": [], "cte_map": {"map": []}});
        assert!(run(node).is_err());
        // A serializer that drops default-valued keys can't hide a table or
        // a table function.
        let bare = serde_json::json!({"type": "BASE_TABLE", "table_name": "payroll"});
        assert!(run(bare).unwrap_err().contains("no access policy"));
        let bare = serde_json::json!({"type": "TABLE_FUNCTION",
            "function": {"class": "FUNCTION", "type": "FUNCTION", "function_name": "query"}});
        assert!(run(bare).is_err());
        let node = serde_json::json!({"type": "CTE_NODE"});
        assert!(run(node).is_err());
        // A recursive CTE outside its WITH can't be resolved.
        let rec = serde_json::json!({"type": "RECURSIVE_CTE_NODE", "modifiers": [],
            "cte_map": {"map": []}, "cte_name": "r"});
        assert!(run(rec).is_err());
    }

    #[test]
    fn verify_accepts_only_views_temps_and_renamed_ctes() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps: HashSet<String> = ["t1".to_string()].into_iter().collect();
        let run = |mut v: Value| Walker::new(Mode::Verify, &enf, &temps).walk(&mut v);
        let q = |c: &str, s: &str, n: &str| {
            let mut b = base(n);
            b["catalog_name"] = c.into();
            b["schema_name"] = s.into();
            b
        };
        assert!(run(q("temp", "main", "__anofox_rls_0")).is_ok());
        assert!(run(q("temp", "main", "t1")).is_ok());
        assert!(
            run(q("temp", "main", "__anofox_rls_1")).is_err(),
            "no such policy table"
        );
        assert!(run(q("db", "main", "sales")).is_err());
        assert!(run(q("", "", "sales")).is_err());
        assert!(run(q("", "", "__anofox_cte_1")).is_err(), "not in scope");
    }

    #[test]
    fn row_filters_read_only_claims() {
        let enf = enforcer(r#"{"tables": {"sales": {"rows": true}}}"#);
        let temps = HashSet::new();
        let gv = |arg: Value| {
            serde_json::json!({"class": "FUNCTION", "type": "FUNCTION", "function_name": "getvariable",
                "children": [{"class": "CONSTANT", "type": "VALUE_CONSTANT", "value": arg}]})
        };
        let lit =
            |s: &str| serde_json::json!({"type": {"id": "VARCHAR"}, "is_null": false, "value": s});
        let run = |mut v: Value| Walker::new(Mode::Rows, &enf, &temps).walk(&mut v);
        assert!(run(gv(lit("__claim_user"))).is_ok());
        assert!(run(gv(lit("__CLAIM_groups"))).is_ok());
        assert!(run(gv(lit("region"))).is_err(), "a viewer variable");
        assert!(run(gv(
            serde_json::json!({"type": {"id": "INTEGER"}, "value": 1})
        ))
        .is_err());
        // DuckDB 2.0's shape (#357): "children" → "arguments" of
        // {"expression": …}, and the constant's "value" → "literal".
        let gv2 = |text: &str| {
            serde_json::json!({"class": "FUNCTION", "type": "FUNCTION", "function_name": "getvariable",
                "arguments": [{"name": "", "expression": {"class": "CONSTANT",
                    "type": "VALUE_CONSTANT", "literal": {"kind": "STRING", "text": text}}}]})
        };
        assert!(run(gv2("__claim_user")).is_ok());
        assert!(run(gv2("region")).is_err(), "a viewer variable");
        let gv2_int = serde_json::json!({"class": "FUNCTION", "type": "FUNCTION",
            "function_name": "getvariable", "arguments": [{"name": "", "expression": {
                "class": "CONSTANT", "type": "VALUE_CONSTANT",
                "literal": {"kind": "INTEGER", "text": "1"}}}]});
        assert!(run(gv2_int).is_err(), "not a string literal");
        // DuckDB 2.0's `$name` (#1404): a PARAMETER node, not a getvariable()
        // call — a variable read all the same
        let par = |id: &str| serde_json::json!({"class": "PARAMETER", "type": "VALUE_PARAMETER", "identifier": id});
        assert!(run(par("__claim_user")).is_ok());
        assert!(run(par("region")).is_err(), "$region: a viewer variable");
        assert!(
            Walker::new(Mode::Mapping, &enf, &temps)
                .walk(&mut par("__claim_user"))
                .is_err(),
            "a mapping reads no variables, $name either"
        );
        assert!(
            Walker::new(Mode::Rewrite, &enf, &temps)
                .walk(&mut par("region"))
                .is_ok(),
            "a dashboard statement reads its variables"
        );
        // Plain table names in a row filter point at the snapshot.
        let mut t = base("user_regions");
        run(t.clone()).unwrap();
        Walker::new(Mode::Rows, &enf, &temps).walk(&mut t).unwrap();
        assert_eq!(
            (&t["catalog_name"], &t["schema_name"]),
            (&"db".into(), &"main".into())
        );
    }

    #[test]
    fn views_follow_the_viewer() {
        let mut enf = enforcer(
            r#"{"tables": {"emp": {"rows": true, "columns": {
                "salary": {"allow_groups": ["hr"], "else": "null"},
                "email": "mask", "ssn": "deny", "name": {"allow_users": ["x"], "else": "hash"}}}}}"#,
        );
        enf.bodies = vec!["SELECT * FROM \"db\".\"main\".\"emp\"".into()];
        let anon = enf.view_statements(&[0], &Viewer::default());
        assert_eq!(anon.len(), 1);
        let v = &anon[0];
        assert!(v.starts_with(
            "CREATE OR REPLACE TEMP VIEW __anofox_rls_0 AS SELECT * EXCLUDE (\"ssn\") REPLACE ("
        ));
        assert!(v.contains("(CASE WHEN false THEN \"salary\" END) AS \"salary\""));
        assert!(v.contains("ELSE '****' END) AS \"email\""));
        assert!(v.contains(
            "__anofox_policy_hash('[\"main\",\"emp\",\"name\"]', CAST(\"name\" AS VARCHAR)) AS \"name\""
        ));
        let hr = Viewer {
            user: Some("x".into()),
            groups: vec!["hr".into()],
        };
        let v = &enf.view_statements(&[0], &hr)[0];
        assert!(!v.contains("\"salary\" END"), "{v}");
        assert!(!v.contains("__anofox_policy_hash"), "{v}");
        assert!(v.contains("EXCLUDE (\"ssn\")"));
    }
}
