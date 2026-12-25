//! Helpers shared by both serving implementations — the `serve` binary
//! (`src/bin/serve.rs`) and the extension's `anofox_serve` /
//! `anofox_serve_dashboards` (`duckext/src/serve.rs`). Pure functions only (no
//! HTTP or DuckDB dependency) so they are unit-tested here once.
//!
//! Security model (see `docs/secure-serving.md`):
//! * **Authoring** servers run client SQL, so every request must come from the
//!   author: the Host header must be loopback (defeats DNS rebinding), a
//!   cross-origin `Origin` is refused (defeats CSRF from other sites *and* other
//!   localhost ports), and a random per-server token is required — handed over
//!   once via `?token=` in the URL the server prints/opens, then kept in an
//!   `HttpOnly; SameSite=Strict` cookie (or sent as `X-Anofox-Token`).
//! * **Locked** servers never run client SQL: the client names a dashboard +
//!   panel and supplies variable *values*, which become typed SQL literals
//!   ([`sql_literal`]); the SQL itself is owned by the server.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Header carrying the per-server token for non-browser clients.
pub const TOKEN_HEADER: &str = "X-Anofox-Token";

/// HTML-escape text for element content *and* attribute values. Delegates
/// to [`crate::format::escape_xml`] — the one shared escaper every SVG/HTML
/// writer in the crate uses — so a stray control character in served HTML
/// is replaced the same way it is in headless SVG output, instead of two
/// escapers silently drifting apart.
pub fn html_escape(s: &str) -> String {
    crate::format::escape_xml(s)
}

/// Like [`html_escape`], but for an attribute value a browser's own form
/// submission reads back (#340 finding A): delegates to
/// [`crate::format::escape_xml_attr_roundtrip`], which represents a control
/// character the XML-safe escaper would otherwise replace with U+FFFD as a
/// numeric character reference instead, so the value round-trips.
pub fn html_escape_attr_roundtrip(s: &str) -> String {
    crate::format::escape_xml_attr_roundtrip(s)
}

/// A `::SUBMIT` panel on a page that can never actually POST
/// `/api/submit` — a static HTML export (`dashboard` binary) or the
/// script-free served page (#551): a disabled button naming why, instead
/// of rendering nothing. The same `.submit-panel`/`.submit-btn`/
/// `.submit-error.submit-reason` classes `web/app.js`'s `mkSubmitDisabled`
/// uses in the browser (`web/theme-base.css` already styles them), so
/// this reuses that CSS rather than inventing its own. `idx` is the
/// statement's own plan index, kept unique across a page with more than
/// one `::SUBMIT` panel the same way the browser's `submit-reason-${i}`
/// id is. `label` falls back to "Submit" when blank, same default as
/// `mkSubmit`.
pub fn submit_disabled_html(label: &str, idx: usize, reason: &str) -> String {
    let label = if label.trim().is_empty() {
        "Submit"
    } else {
        label
    };
    format!(
        "<figure class=\"panel submit-panel\"><button type=\"button\" class=\"submit-btn\" disabled aria-disabled=\"true\" aria-describedby=\"submit-reason-{idx}\">{}</button><div id=\"submit-reason-{idx}\" class=\"submit-error submit-reason\" role=\"alert\">{}</div></figure>",
        html_escape(label),
        html_escape(reason)
    )
}

/// Serialise JSON for embedding inside an inline `<script>`: escapes `<`, `>`,
/// `&` and the JS line separators so the payload can never close the script
/// element (`</script>`) or open a comment (`<!--`).
pub fn json_for_script(v: &serde_json::Value) -> String {
    let s = v.to_string();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// A random 128-bit hex token. Seeded from the OS (std's `RandomState` keys are
/// drawn from the platform CSPRNG), mixed with time + a counter, so no extra
/// The pages' Content-Security-Policy (#252), as a response header: the
/// policy of `assistCsp()` (web/assist-csp.js) with `'self'` for the app's
/// own files, plus a per-response nonce for the server's own inline
/// `<script>`s and `frame-ancestors`. `base-uri 'self'`: the dashboard page
/// sets `<base href="/">`. `form-action 'self'`: sign-out and the
/// script-free pages' parameter forms post to the server itself. `img-src
/// https:`: a dashboard's images and the app logo are the author's (unlike
/// the assistant's preview, whose CSP stays exact).
pub fn page_csp(nonce: &str, frame_ancestors: &str) -> String {
    page_csp_with(nonce, frame_ancestors, false)
}

/// [`page_csp`], plus (`duckdb_esm`) the three modules DuckDB-Wasm's `+esm`
/// build imports ([`CDN_APACHE_ARROW`], [`CDN_TSLIB`], [`CDN_FLATBUFFERS`]):
/// only for the authoring builder whose `/assist` proxy is on (#740), the
/// one served page that imports DuckDB-Wasm (for the assistant's engine).
pub fn page_csp_with(nonce: &str, frame_ancestors: &str, duckdb_esm: bool) -> String {
    let esm = if duckdb_esm {
        format!(" {CDN_APACHE_ARROW} {CDN_TSLIB} {CDN_FLATBUFFERS}")
    } else {
        String::new()
    };
    let mut p = format!(
        "default-src 'none'; script-src 'self' 'nonce-{nonce}' 'wasm-unsafe-eval' {CDN_DUCKDB_WASM} {CDN_KATEX}{esm}; \
         worker-src blob:; connect-src 'self' {CDN_DUCKDB_WASM}{esm} {DUCKDB_EXT} {USGS}; img-src 'self' data: blob: https:; \
         style-src 'self' 'unsafe-inline' https://fonts.googleapis.com {CDN_KATEX}; \
         font-src 'self' data: https://fonts.gstatic.com {CDN_KATEX}; manifest-src 'self'; media-src 'none'; \
         object-src 'none'; frame-src 'none'; base-uri 'self'; form-action 'self'"
    );
    if !frame_ancestors.is_empty() {
        p.push_str("; frame-ancestors ");
        p.push_str(frame_ancestors);
    }
    p
}

// The third-party origins of `assistCsp()` (web/assist-csp.js; a test keeps
// them equal).
pub const CDN_DUCKDB_WASM: &str =
    "https://cdn.jsdelivr.net/npm/@duckdb/duckdb-wasm@1.33.1-dev65.0/";
pub const CDN_KATEX: &str = "https://cdn.jsdelivr.net/npm/katex@0.19.0/";
pub const DUCKDB_EXT: &str = "https://extensions.duckdb.org/v1.5.6/";
pub const USGS: &str = "https://earthquake.usgs.gov/earthquakes/feed/";

/// `@duckdb/duckdb-wasm`'s own `+esm` build (jsdelivr) pulls in apache-arrow,
/// which pulls in tslib and flatbuffers, each its own
/// `cdn.jsdelivr.net/npm/<pkg>@<version>/+esm` script — found by actually
/// running a published site (#417) and watching the CSP reports name one
/// transitive dependency after another, then confirmed clean (no further
/// ones) the same way. A locked server's page never needs them (it fetches
/// `/api/panel`); a published site (`dashboard --site`) and the authoring
/// builder with the assistant's proxy on (#740) do. Each is pinned exact,
/// same as [`CDN_DUCKDB_WASM`]/[`CDN_KATEX`] — jsdelivr's `+esm` resolves a
/// *specific* source package version's imports once and serves that
/// resolution long-term; re-pin these three (and re-run the end-to-end
/// check watching for a *new* "violates ... script-src" console error)
/// whenever `@duckdb/duckdb-wasm`'s pinned version changes.
pub const CDN_APACHE_ARROW: &str = "https://cdn.jsdelivr.net/npm/apache-arrow@17.0.0/";
pub const CDN_TSLIB: &str = "https://cdn.jsdelivr.net/npm/tslib@2.6.3/";
pub const CDN_FLATBUFFERS: &str = "https://cdn.jsdelivr.net/npm/flatbuffers@24.3.25/";

/// `https://host[:port]`, `'self'` or `'none'`.
pub fn valid_frame_ancestor(o: &str) -> bool {
    // A loopback origin over http (a local host page while developing, #771):
    // browsers treat it as a secure context, and nothing off the machine can
    // be it.
    let loopback = |h: &str| {
        let (host, port) = match h.rsplit_once(':') {
            Some((a, p)) if !a.ends_with('[') && !p.contains(']') => (a, Some(p)),
            _ => (h, None),
        };
        matches!(host, "127.0.0.1" | "localhost" | "[::1]")
            && port.is_none_or(|p| {
                !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())
            })
    };
    o == "'self'"
        || o == "'none'"
        || o.strip_prefix("http://").is_some_and(loopback)
        || o.strip_prefix("https://").is_some_and(|h| {
            !h.is_empty()
                && h.split_once(':')
                    .is_none_or(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b))
        })
}

/// `html` with a fresh nonce on its bare inline `<script>`s, and the CSP
/// header that allows them (#252). Only the server's own inline scripts are a
/// bare `<script>`: viewer and dashboard text is escaped
/// ([`json_for_script`], XML escaping), external scripts carry `src`.
#[cfg(feature = "auth")]
pub fn csp_page(html: &str, frame_ancestors: &str) -> (String, String) {
    csp_page_with(html, frame_ancestors, false)
}

/// [`csp_page`] with [`page_csp_with`]'s `duckdb_esm`.
#[cfg(feature = "auth")]
pub fn csp_page_with(html: &str, frame_ancestors: &str, duckdb_esm: bool) -> (String, String) {
    let nonce = super::auth::session::random_b64(18);
    let body = html.replace("<script>", &format!("<script nonce=\"{nonce}\">"));
    (body, page_csp_with(&nonce, frame_ancestors, duckdb_esm))
}

/// dependency is needed. On unix `/dev/urandom` is preferred when readable.
pub fn random_token() -> String {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut buf = [0u8; 16];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(&mut buf).is_ok() {
                return buf.iter().map(|b| format!("{b:02x}")).collect();
            }
        }
    }
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static CTR: AtomicU64 = AtomicU64::new(0);
    let mut out = String::new();
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(CTR.fetch_add(1, Ordering::Relaxed));
        if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            h.write_u128(d.as_nanos());
        }
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Constant-time string comparison (for tokens and secrets). No early return
/// on a length mismatch either: every byte of the longer input is visited.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let n = a.len().max(b.len());
    let mut diff = (a.len() ^ b.len()) as u64;
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u64::from(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

/// Is `bind` a loopback address (`127.0.0.0/8`, `::1`, `localhost`)?
pub fn is_loopback_bind(bind: &str) -> bool {
    let b = bind.trim().trim_start_matches('[').trim_end_matches(']');
    if b.eq_ignore_ascii_case("localhost") {
        return true;
    }
    b.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Split `host[:port]` (incl. `[v6]:port`) into the host part and the port.
fn split_host_port(h: &str) -> (&str, Option<&str>) {
    let h = h.trim();
    if let Some(rest) = h.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = &rest[..end];
            let port = rest[end + 1..].strip_prefix(':');
            return (host, port);
        }
    }
    match h.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, Some(port)),
        _ => (h, None),
    }
}

/// Is the request's `Host` header a loopback name for this server's port?
/// Rejects everything else — in particular an attacker-controlled DNS name that
/// was re-bound to 127.0.0.1 (DNS rebinding).
pub fn host_is_loopback(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else { return false };
    let (h, p) = split_host_port(host);
    let port_ok = match p {
        Some(p) => p == port.to_string(),
        None => port == 80,
    };
    port_ok && is_loopback_bind(h)
}

/// Host check for the dashboard servers (locked and static): the `Host` header
/// must be a loopback name on this server's port, or one of the `allowed`
/// names (from `options.hosts` / `--allow-host`, e.g. the public name a reverse
/// proxy forwards). This defeats DNS rebinding, where an attacker's domain is
/// re-pointed at a server that is only reachable from the victim's machine or
/// network. An allowed entry without a port matches that name on any port;
/// `"*"` disables the check (an explicit opt-out). A missing `Host` is refused.
pub fn host_allowed(host: Option<&str>, port: u16, allowed: &[String]) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return false;
    };
    if host_is_loopback(Some(host), port) {
        return true;
    }
    let (h, p) = split_host_port(host);
    allowed.iter().any(|a| {
        let a = a.trim();
        if a == "*" {
            return true;
        }
        let (ah, ap) = split_host_port(a);
        ah.eq_ignore_ascii_case(h) && (ap.is_none() || ap == p)
    })
}

/// CSRF check: an `Origin` header (browsers send it on every cross-origin
/// request and on all POSTs) must name the same host:port the request was sent
/// to. A missing `Origin` (curl, same-origin GET) passes — authentication then
/// rests on the token. `null` origins (sandboxed iframes, file://) are refused.
pub fn origin_matches_host(origin: Option<&str>, host: Option<&str>) -> bool {
    let Some(origin) = origin else { return true };
    let Some(host) = host else { return false };
    let Some(authority) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    authority
        .trim_end_matches('/')
        .eq_ignore_ascii_case(host.trim())
}

/// Extract a cookie value from a `Cookie:` header.
pub fn cookie_value<'a>(cookie_header: Option<&'a str>, name: &str) -> Option<&'a str> {
    cookie_header?.split(';').find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

/// The headers of one request that the access checks look at.
#[derive(Default, Clone, Copy)]
pub struct RequestMeta<'a> {
    pub host: Option<&'a str>,
    pub origin: Option<&'a str>,
    pub cookie: Option<&'a str>,
    pub token_header: Option<&'a str>,
}

/// Why a request was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    /// Host header is not loopback (403).
    BadHost,
    /// Cross-origin request (403).
    BadOrigin,
    /// Missing/wrong token (401).
    NoToken,
}

impl Denied {
    pub fn status(&self) -> u16 {
        match self {
            Denied::NoToken => 401,
            _ => 403,
        }
    }
    pub fn message(&self) -> &'static str {
        match self {
            Denied::BadHost => "forbidden: Host must be a loopback address (127.0.0.1 / localhost / [::1])",
            Denied::BadOrigin => "forbidden: cross-origin request",
            Denied::NoToken => "unauthorized: open the URL printed when the server started (it carries the session token)",
        }
    }
}

/// Access policy for an **authoring** server (client-SQL capable): loopback
/// Host, same-origin, and a per-server token.
pub struct AuthoringGuard {
    pub port: u16,
    pub token: String,
}

impl AuthoringGuard {
    pub fn new(port: u16) -> Self {
        AuthoringGuard {
            port,
            token: random_token(),
        }
    }
    /// Cookie name — includes the port because cookies are shared across ports.
    pub fn cookie_name(&self) -> String {
        format!("anofox_token_{}", self.port)
    }
    /// The URL to print/open: it carries the token once.
    pub fn login_url(&self, host: &str) -> String {
        format!("http://{host}:{}/?token={}", self.port, self.token)
    }
    /// Host + Origin checks (no token) — applied to every request.
    pub fn check_origin(&self, m: &RequestMeta) -> Result<(), Denied> {
        if !host_is_loopback(m.host, self.port) {
            return Err(Denied::BadHost);
        }
        if !origin_matches_host(m.origin, m.host) {
            return Err(Denied::BadOrigin);
        }
        Ok(())
    }
    /// Full check: Host + Origin + token (cookie or header).
    pub fn check(&self, m: &RequestMeta) -> Result<(), Denied> {
        self.check_origin(m)?;
        let name = self.cookie_name();
        let presented = m.token_header.or_else(|| cookie_value(m.cookie, &name));
        match presented {
            Some(t) if ct_eq(t, &self.token) => Ok(()),
            _ => Err(Denied::NoToken),
        }
    }
    /// If `url` carries `?token=<valid>`, return the `(Location, Set-Cookie)`
    /// for a redirect that stores the token in a cookie and drops it from the
    /// URL — every other query parameter (`?theme=`, `?v.*=`) is kept as sent.
    pub fn bootstrap(&self, url: &str) -> Option<(String, String)> {
        let q = parse_query(url);
        let t = q.get("token")?;
        if !ct_eq(t, &self.token) {
            return None;
        }
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        // The Location comes from the request: keep it a same-site path. HTTP
        // rejects control characters in a header value (the header would
        // fail to build); `//host` would redirect off-site, and so would
        // `/\host` (browsers read a `\` as `/`).
        let path = if path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains('\\')
            && !path.to_ascii_lowercase().contains("%5c")
            && !path.bytes().any(|b| b.is_ascii_control())
        {
            path
        } else {
            "/"
        };
        // The token goes under any spelling a server could read as `token`
        // (case, `[]`, trailing `+` / blanks / NUL, `;` as a separator).
        let is_token = |kv: &str| {
            let k = url_decode(kv.split('=').next().unwrap_or("")).to_ascii_lowercase();
            let k = k.trim_matches(|c: char| c.is_whitespace() || c == '\0' || c == '+');
            k.trim_end_matches("[]") == "token"
        };
        let rest: Vec<&str> = query
            .split('#')
            .next()
            .unwrap_or("")
            .split(['&', ';'])
            .filter(|kv| !kv.is_empty() && !is_token(kv))
            .collect();
        let query = rest.join("&");
        let location = if query.is_empty() || query.bytes().any(|b| b.is_ascii_control()) {
            path.to_string()
        } else {
            format!("{path}?{query}")
        };
        let cookie = format!(
            "{}={}; Path=/; HttpOnly; SameSite=Strict",
            self.cookie_name(),
            self.token
        );
        Some((location, cookie))
    }
}

/// `[A-Za-z_][A-Za-z0-9_]{0,63}` — a variable / identifier we accept by name.
pub fn valid_ident(name: &str) -> bool {
    let mut cs = name.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && name.len() <= 64
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A dashboard id (file stem): `[A-Za-z0-9_.-]`, not starting with `.`.
pub fn valid_dashboard_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The dashboard id a `.sql` path yields when the server's own directory
/// loader scans it (`duckext`'s `load_dashboards`: a `.sql` extension,
/// [`std::path::Path::file_stem`], then [`valid_dashboard_id`]) — or
/// `None` when the server would skip this path entirely (not `.sql`, no
/// stem, or a stem that isn't a valid id). `dashboard --check --options`
/// must derive a file's id this exact way too (review of #538 round 2):
/// its submit/not-enabled and state/not-enabled diagnostics name the
/// dashboard id `options.state.dashboards` is matched against, which must
/// be the same id the running server actually registers this file under.
/// Recomputing it differently — e.g. trimming a literal `".sql"` off the
/// bare filename — disagrees with `file_stem()` on a name with more than
/// one `.` before the extension (`"d.sql.sql"`: `file_stem()` strips only
/// the last one, giving `"d.sql"`; repeatedly trimming the suffix `".sql"`
/// strips both, giving `"d"`).
pub fn dashboard_id_from_path(path: &std::path::Path) -> Option<String> {
    if path.extension().and_then(|s| s.to_str()) != Some("sql") {
        return None;
    }
    let id = path.file_stem()?.to_str()?.to_string();
    valid_dashboard_id(&id).then_some(id)
}

/// One dashboard file of a served folder ([`dashboard_files`]).
#[derive(Debug, Clone)]
pub struct DashFile {
    pub path: std::path::PathBuf,
    /// `-- @id`, else the file name without `.sql`.
    pub id: String,
    pub sql: String,
    /// Its headers; a file in a subfolder without `-- @group` gets the
    /// folder's name as its group.
    pub meta: DashboardMeta,
}

/// Folder names inside a dashboards folder that never hold dashboards.
const NOT_DASHBOARD_FOLDERS: [&str; 3] = ["assets", "tasks", "data"];

/// May a subfolder of a dashboards folder hold dashboards (with
/// `options.folders`, #772)? Not `assets/`, `tasks/`, `data/` or a hidden
/// one, and its name is a valid id (it becomes the group).
pub fn is_dashboard_subfolder(name: &str) -> bool {
    !name.starts_with('.') && !NOT_DASHBOARD_FOLDERS.contains(&name) && valid_dashboard_id(name)
}

/// A dashboard's id: its valid `-- @id`, else its file name without `.sql`
/// (`None`: the file isn't served).
pub fn dashboard_id(path: &std::path::Path, meta: &DashboardMeta) -> Option<String> {
    match &meta.id {
        Some(h) => valid_dashboard_id(h).then(|| h.clone()),
        None => dashboard_id_from_path(path),
    }
}

/// The dashboards of a served folder, sorted by path: every `*.sql` in
/// `dir`, and with `folders` (#772, `options.folders`) every `*.sql` one
/// level down (not in `assets/`, `tasks/`, `data/` or a hidden folder). A
/// file whose name isn't a valid id is skipped (`dashboard --check` says
/// so). Errors: a file that can't be read, an invalid `-- @id`, and two
/// files with the same id.
pub fn dashboard_files(dir: &std::path::Path, folders: bool) -> Result<Vec<DashFile>, String> {
    let read_dir = |d: &std::path::Path| {
        std::fs::read_dir(d)
            .map_err(|e| format!("cannot read dashboard dir '{}': {e}", d.display()))
    };
    let mut paths: Vec<(std::path::PathBuf, Option<String>)> = Vec::new();
    for e in read_dir(dir)?.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if folders && is_dashboard_subfolder(&name) {
                for f in read_dir(&p)?.flatten() {
                    if f.path().is_file() {
                        paths.push((f.path(), Some(name.clone())));
                    }
                }
            }
        } else {
            paths.push((p, None));
        }
    }
    paths.sort();
    let mut out: Vec<DashFile> = Vec::new();
    for (path, folder) in paths {
        let Some(stem) = dashboard_id_from_path(&path) else {
            continue; // not a .sql file, or not a valid id ([A-Za-z0-9_.-])
        };
        let sql = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        // #1156: a dashboard needing a module this server lacks is not served
        // (its module roles would only fail as unknown types); the operator
        // is told which
        if let Some(m) = crate::module::missing_message(&sql) {
            eprintln!(
                "  {}: {} — not served",
                path.display(),
                m.trim_end_matches('.')
            );
            continue;
        }
        let mut meta = parse_dashboard_meta(&stem, &sql);
        let id = match &meta.id {
            None => stem,
            Some(h) if valid_dashboard_id(h) => h.clone(),
            Some(h) => {
                return Err(format!(
                    "{}: -- @id '{h}' is not a dashboard id (letters, digits, _, - and ., not starting with .)",
                    path.display()
                ))
            }
        };
        if let Some(first) = out.iter().find(|d| d.id == id) {
            return Err(format!(
                "dashboard id '{id}' is used by both {} and {} — rename one, or give it its own -- @id",
                first.path.display(),
                path.display()
            ));
        }
        if meta.group.is_none() {
            meta.group = folder.as_deref().and_then(normalize_group);
        }
        out.push(DashFile {
            path,
            id,
            sql,
            meta,
        });
    }
    Ok(out)
}

/// A SQL string literal (`'…'` with `'` doubled). DuckDB string literals have no
/// backslash escapes, so this is a complete escaping.
pub fn sql_string_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `SET VARIABLE "name" = lit`: the name quoted as an identifier, so any
/// name `getvariable()` reads works — `Table`, `order`, `my var` (#1485).
pub fn set_variable(name: &str, lit: &str) -> String {
    format!("SET VARIABLE {} = {lit}", quote_ident(name))
}

/// A double-quoted SQL identifier (`"` doubled).
pub fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Max length of one string value / number of list items in [`sql_literal`].
pub const MAX_VALUE_LEN: usize = 4096;
pub const MAX_LIST_LEN: usize = 1000;

/// Turn a client-supplied JSON value into a **typed SQL literal**: strings →
/// `'…'`, numbers → numeric literal, booleans/null → keywords, a flat array of
/// those → a list literal. Anything else (objects, nested arrays, NUL bytes,
/// oversize values, non-finite numbers) is rejected. The output can only ever be
/// a literal — there is no way to smuggle an expression or a subquery in.
pub fn sql_literal(v: &serde_json::Value) -> Result<String, String> {
    scalar_literal(v).or_else(|e| match v {
        serde_json::Value::Array(items) => {
            if items.len() > MAX_LIST_LEN {
                return Err(format!("list has more than {MAX_LIST_LEN} items"));
            }
            if items.is_empty() {
                // typed: a bare `[]` is an INTEGER list, which list_contains(…, 'x') rejects
                return Ok("[]::VARCHAR[]".into());
            }
            let parts: Result<Vec<String>, String> = items.iter().map(scalar_literal).collect();
            Ok(format!("[{}]", parts?.join(", ")))
        }
        _ => Err(e),
    })
}

/// [`sql_literal`] of a single value.
pub(crate) fn scalar_literal(v: &serde_json::Value) -> Result<String, String> {
    match v {
        serde_json::Value::Null => Ok("NULL".into()),
        serde_json::Value::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.into()),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i.to_string())
            } else if let Some(u) = n.as_u64() {
                Ok(u.to_string())
            } else {
                match n.as_f64() {
                    Some(f) if f.is_finite() => Ok(format!("{f:?}")),
                    _ => Err("number is not finite".into()),
                }
            }
        }
        serde_json::Value::String(s) => {
            if s.len() > MAX_VALUE_LEN {
                return Err(format!("string value longer than {MAX_VALUE_LEN} bytes"));
            }
            if s.contains('\0') {
                return Err("string value contains NUL".into());
            }
            Ok(sql_string_literal(s))
        }
        _ => Err("value must be a string, number, boolean, null or a flat list of those".into()),
    }
}

/// Max number of variables one locked panel request may set.
pub const MAX_VARS: usize = 64;

/// A server-side request for a `::PAGED` table panel: one page of rows, or the
/// row count, the column statistics or one column's distinct values — all over
/// the same filtered result. Every client-supplied value is a bound parameter
/// (or, for [`page_sql_inline`], an escaped string literal) and every column
/// name a quoted identifier.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PageRequest {
    /// Return `[{"n": count}]` instead of a page of rows.
    pub count: bool,
    pub limit: u64,
    pub offset: u64,
    /// Column to sort by (any name; it is quoted, never interpolated raw).
    pub sort: Option<String>,
    pub desc: bool,
    /// Full-text filter over the whole row.
    pub filter: Option<String>,
    /// Per-column filters, ANDed.
    pub filters: Vec<ColFilter>,
    /// Return one row of statistics for these columns instead of a page: per
    /// column `i`: `n{i}` non-null count, `d{i}` approximate distinct count and,
    /// for values that read as numbers, `s{i}` sum, `m{i}` mean, `md{i}` median,
    /// `lo{i}` min, `hi{i}` max; plus `n` = the row count.
    pub stats: Vec<String>,
    /// Return the column-stats strip's distributions for these columns: rows
    /// `(c, t, k, v, n)` — per column index `c`, `t = 'h'` rows of a 10-bin
    /// histogram of the values that read as numbers (`k` = bin 0..=9 between
    /// their min and max, `n` = count) and `t = 't'` rows of the 3 most
    /// frequent values (`v` as text, `n` = count).
    pub profile: Vec<String>,
    /// Return up to [`MAX_DISTINCT`] distinct values `v` of this column (for a
    /// filter dropdown), under every filter except those on the column itself.
    pub distinct: Option<String>,
    /// Columns that are not table data — only the `::PAGED` panel's `::INFO`
    /// definition ([`crate::sql::INFO_COLUMN`]), at most once: left out of
    /// every answer, the search over the whole row included.
    pub omit: Vec<String>,
}

/// One per-column filter of a [`PageRequest`].
#[derive(Debug, Clone, PartialEq)]
pub struct ColFilter {
    pub col: String,
    pub op: FilterOp,
    pub value: String,
}

/// How a [`ColFilter`] compares: text equality / containment, or a numeric
/// comparison (values that don't read as numbers never match).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    Eq,
    Contains,
    Gt,
    Ge,
    Lt,
    Le,
}

/// Limits of a [`PageRequest`].
pub const MAX_FILTERS: usize = 32;
pub const MAX_STATS_COLS: usize = 64;
/// Most columns a page request may leave out (`omit`).
pub const MAX_OMIT_COLS: usize = 8;
pub const MAX_DISTINCT: usize = 50;
const MAX_COL_LEN: usize = 256;

/// A locked-mode data request: `POST /api/panel` with
/// `{"dashboard": id, "panel": n, "vars": {name: value}, "page": {...}}`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PanelRequest {
    pub dashboard: String,
    pub panel: usize,
    /// `(name, typed SQL literal)` — already validated.
    pub vars: Vec<(String, String)>,
    pub page: Option<PageRequest>,
}

/// DuckDB's variable names are case-insensitive: of two spellings of one name
/// the later `SET` wins. Keep only that one (dropping the earlier), so
/// whoever builds the cache key and whoever runs the `SET VARIABLE`s agree on
/// one value per name — used both on the request's own `vars` (here) and,
/// after a credential's locked variables are appended
/// ([`crate::host::auth::Scope::lock_vars`]), on the combined list, so two
/// spellings of a locked variable can't collide with each other either
/// (security review of #210/#222, M2).
pub fn dedup_last_spelling(vars: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    let mut vars: Vec<(String, String)> = vars
        .into_iter()
        .rev()
        .filter(|(k, _)| seen.insert(k.to_ascii_lowercase()))
        .collect();
    vars.reverse();
    vars
}

/// The `vars` object of a panel or submit request body: each name a valid,
/// non-reserved identifier, at most [`MAX_VARS`] of them, each value a typed
/// SQL literal ([`sql_literal`]) — the same parser and limits for both, so
/// `/api/submit` accepts exactly what `/api/panel` would have (plan §4.2
/// step 6: "parse vars exactly like a panel request"). Deduplicated by
/// [`dedup_last_spelling`].
/// One CSV cell (#764): quoted, and a text that a spreadsheet would read as
/// a formula (`=`, `+`, `-`, `@`, a tab or CR first, and not a plain number)
/// gets a leading `'` — the browser's `csvSafe` rule (web/app.js).
pub fn csv_cell(s: &str) -> String {
    let lead = s.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let number = {
        let t = s.strip_prefix('-').unwrap_or(s);
        let (m, e) = t.split_once(['e', 'E']).unwrap_or((t, ""));
        let (i, f) = m.split_once('.').unwrap_or((m, "0"));
        let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
        digits(i) && digits(f) && (e.is_empty() || digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
    };
    let s = if lead && !number {
        format!("'{s}")
    } else {
        s.to_string()
    };
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub fn parse_vars_object(v: Option<&serde_json::Value>) -> Result<Vec<(String, String)>, String> {
    let mut vars = Vec::new();
    if let Some(vs) = v {
        let vs = vs.as_object().ok_or("'vars' must be an object")?;
        if vs.len() > MAX_VARS {
            return Err(format!("more than {MAX_VARS} variables"));
        }
        for (k, val) in vs {
            if !valid_ident(k) {
                return Err(format!("invalid variable name '{k}'"));
            }
            if crate::host::access::is_reserved_var(k) {
                return Err(format!(
                    "variable '{k}' is reserved: __claim_* (the viewer's login) and anofox_data are set by the server"
                ));
            }
            let lit = sql_literal(val).map_err(|e| format!("variable '{k}': {e}"))?;
            vars.push((k.clone(), lit));
        }
    }
    Ok(dedup_last_spelling(vars))
}

/// Parse + validate a locked-mode panel request body.
pub fn parse_panel_request(body: &str) -> Result<PanelRequest, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("bad request JSON: {e}"))?;
    let o = v.as_object().ok_or("request must be a JSON object")?;
    for k in o.keys() {
        if !matches!(k.as_str(), "dashboard" | "panel" | "vars" | "page") {
            return Err(format!("unknown request field '{k}'"));
        }
    }
    let dashboard = o
        .get("dashboard")
        .and_then(|d| d.as_str())
        .filter(|d| valid_dashboard_id(d))
        .ok_or("'dashboard' must be a dashboard id")?
        .to_string();
    let panel = o
        .get("panel")
        .and_then(|p| p.as_u64())
        .ok_or("'panel' must be a non-negative integer")? as usize;
    let vars = parse_vars_object(o.get("vars"))?;
    let page = match o.get("page") {
        None | Some(serde_json::Value::Null) => None,
        Some(p) => Some(parse_page(p)?),
    };
    Ok(PanelRequest {
        dashboard,
        panel,
        vars,
        page,
    })
}

/// `POST /api/submit`'s body (#517 S2, plan §4.1): `{"dashboard", "panel",
/// "id", "vars"}` — no `user`/`ts`/`seq` (those are the server's).
#[derive(Debug, Clone)]
pub struct SubmitRequest {
    pub dashboard: String,
    pub panel: usize,
    /// Client nonce for idempotency, a retry after a network error must not
    /// append twice. 1 to 64 hex digits (plan: "<32 hex, per click>" —
    /// bounded a little looser than exactly 32 so a slightly different
    /// client-side generator isn't refused for no security reason).
    pub id: String,
    /// `(name, typed SQL literal)`, like [`PanelRequest::vars`].
    pub vars: Vec<(String, String)>,
}

/// A client nonce: 1 to 64 ASCII hex digits.
pub fn valid_submit_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn parse_submit_request(body: &str) -> Result<SubmitRequest, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("bad request JSON: {e}"))?;
    let o = v.as_object().ok_or("request must be a JSON object")?;
    for k in o.keys() {
        if !matches!(k.as_str(), "dashboard" | "panel" | "id" | "vars") {
            return Err(format!("unknown request field '{k}'"));
        }
    }
    let dashboard = o
        .get("dashboard")
        .and_then(|d| d.as_str())
        .filter(|d| valid_dashboard_id(d))
        .ok_or("'dashboard' must be a dashboard id")?
        .to_string();
    let panel = o
        .get("panel")
        .and_then(|p| p.as_u64())
        .ok_or("'panel' must be a non-negative integer")? as usize;
    let id = o
        .get("id")
        .and_then(|p| p.as_str())
        .filter(|id| valid_submit_id(id))
        .ok_or("'id' must be 1 to 64 hex digits")?
        .to_string();
    let vars = parse_vars_object(o.get("vars"))?;
    Ok(SubmitRequest {
        dashboard,
        panel,
        id,
        vars,
    })
}

/// The stricter CSRF gate for a write (`/api/submit`, plan §4.3): unlike
/// [`origin_matches_host`] (used for the read-only panel/page routes, where
/// a *missing* `Origin` is let through), a write requires `Origin` to be
/// present *and* match `Host` — a browser's own `fetch` POST always sends
/// one, so the real page is unaffected; a curl-style script with no Origin
/// at all is not a use case this endpoint serves.
pub fn origin_required_and_matches_host(origin: Option<&str>, host: Option<&str>) -> bool {
    origin.is_some() && origin_matches_host(origin, host)
}

/// Parse + validate the `page` object of a panel request (also used by the
/// browser, through wasm, to build the same SQL in its own DuckDB).
pub fn parse_page(p: &serde_json::Value) -> Result<PageRequest, String> {
    let p = p.as_object().ok_or("'page' must be an object")?;
    for k in p.keys() {
        if !matches!(
            k.as_str(),
            "count"
                | "limit"
                | "offset"
                | "sort"
                | "desc"
                | "filter"
                | "filters"
                | "stats"
                | "profile"
                | "distinct"
                | "omit"
        ) {
            return Err(format!("unknown page field '{k}'"));
        }
    }
    let num = |k: &str, dflt: u64| p.get(k).and_then(|v| v.as_u64()).unwrap_or(dflt);
    let limit = num("limit", 10);
    if limit == 0 || limit > 10_000 {
        return Err("'page.limit' must be in 1..=10000".into());
    }
    let col = |v: &serde_json::Value, what: &str| -> Result<String, String> {
        let c = v.as_str().ok_or(format!("{what} must be a column name"))?;
        if c.is_empty() || c.len() > MAX_COL_LEN || c.contains('\0') {
            return Err(format!("{what}: invalid column name"));
        }
        Ok(c.to_string())
    };
    let text = |v: &str, what: &str| -> Result<String, String> {
        if v.len() > MAX_VALUE_LEN || v.contains('\0') {
            return Err(format!("{what} too long or contains NUL"));
        }
        Ok(v.to_string())
    };
    let sort = match p.get("sort") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(col(v, "'page.sort'")?),
    };
    let filter = match p.get("filter").and_then(|s| s.as_str()) {
        Some(f) if !f.trim().is_empty() => Some(text(f, "'page.filter'")?),
        _ => None,
    };
    let mut filters = Vec::new();
    if let Some(fs) = p.get("filters") {
        let fs = fs.as_array().ok_or("'page.filters' must be an array")?;
        if fs.len() > MAX_FILTERS {
            return Err(format!("more than {MAX_FILTERS} column filters"));
        }
        for f in fs {
            let f = f.as_object().ok_or("a column filter must be an object")?;
            let op = match f.get("op").and_then(|o| o.as_str()).unwrap_or("") {
                "eq" => FilterOp::Eq,
                "contains" => FilterOp::Contains,
                "gt" => FilterOp::Gt,
                "ge" => FilterOp::Ge,
                "lt" => FilterOp::Lt,
                "le" => FilterOp::Le,
                o => {
                    return Err(format!(
                        "unknown filter op '{o}' (eq, contains, gt, ge, lt, le)"
                    ))
                }
            };
            let value = match f.get("value") {
                Some(serde_json::Value::String(v)) => text(v, "a filter value")?,
                Some(serde_json::Value::Number(n)) => n.to_string(),
                _ => return Err("a filter value must be a string or a number".into()),
            };
            filters.push(ColFilter {
                col: col(
                    f.get("col").unwrap_or(&serde_json::Value::Null),
                    "a filter's 'col'",
                )?,
                op,
                value,
            });
        }
    }
    let mut stats = Vec::new();
    if let Some(cs) = p.get("stats") {
        let cs = cs
            .as_array()
            .ok_or("'page.stats' must be an array of column names")?;
        if cs.len() > MAX_STATS_COLS {
            return Err(format!("more than {MAX_STATS_COLS} statistics columns"));
        }
        for c in cs {
            stats.push(col(c, "'page.stats'")?);
        }
    }
    let mut profile = Vec::new();
    if let Some(cs) = p.get("profile") {
        let cs = cs
            .as_array()
            .ok_or("'page.profile' must be an array of column names")?;
        if cs.len() > MAX_STATS_COLS {
            return Err(format!("more than {MAX_STATS_COLS} profile columns"));
        }
        for c in cs {
            profile.push(col(c, "'page.profile'")?);
        }
    }
    let distinct = match p.get("distinct") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(col(v, "'page.distinct'")?),
    };
    // Only the panel's own ::INFO column can be left out (a page never skips
    // a data column); once, whatever the request repeats.
    let mut omit = Vec::new();
    if let Some(cs) = p.get("omit") {
        let cs = cs
            .as_array()
            .ok_or("'page.omit' must be an array of column names")?;
        if cs.len() > MAX_OMIT_COLS {
            return Err(format!("more than {MAX_OMIT_COLS} omitted columns"));
        }
        for c in cs {
            if c.as_str() != Some(crate::sql::INFO_COLUMN) {
                return Err("'page.omit' may only name the panel's ::INFO column".into());
            }
        }
        if !cs.is_empty() {
            omit.push(crate::sql::INFO_COLUMN.to_string());
        }
    }
    let count = p.get("count").and_then(|v| v.as_bool()).unwrap_or(false);
    if [
        count,
        !stats.is_empty(),
        !profile.is_empty(),
        distinct.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count()
        > 1
    {
        return Err("a page request asks for one of: rows, count, stats, profile, distinct".into());
    }
    Ok(PageRequest {
        count,
        limit,
        offset: num("offset", 0),
        sort,
        desc: p.get("desc").and_then(|v| v.as_bool()).unwrap_or(false),
        filter,
        filters,
        stats,
        profile,
        distinct,
        omit,
    })
}

/// Wrap a server-owned panel query for paging: returns the SQL (with `?`
/// placeholders) and the parameters to bind to them, in order.
pub fn page_sql(base: &str, p: &PageRequest) -> (String, Vec<String>) {
    let mut params = Vec::new();
    let sql = build_page_sql(base, p, &mut |v| {
        params.push(v.to_string());
        "?".to_string()
    });
    (sql, params)
}

/// [`page_sql`] with every parameter inlined as an escaped string literal, for
/// a client that runs its own SQL (the browser's DuckDB-Wasm, the authoring
/// server's `/query`): the same query, one builder.
pub fn page_sql_inline(base: &str, p: &PageRequest) -> String {
    build_page_sql(base, p, &mut |v| format!("'{}'", v.replace('\'', "''")))
}

fn build_page_sql(base: &str, p: &PageRequest, param: &mut dyn FnMut(&str) -> String) -> String {
    let base = base.trim().trim_end_matches(';');
    let base = if p.omit.is_empty() {
        base.to_string()
    } else {
        let cols: Vec<String> = p.omit.iter().map(|c| quote_ident(c)).collect();
        format!("SELECT * EXCLUDE ({}) FROM ({base}) _om", cols.join(", "))
    };
    // A value read as a number — through text, so any column type is fine.
    // Text like an md5 "1e99…" reads as ±inf: only finite values count.
    let num = |c: &str| {
        format!(
            "(CASE WHEN isfinite(TRY_CAST(CAST({c} AS VARCHAR) AS DOUBLE)) \
             THEN TRY_CAST(CAST({c} AS VARCHAR) AS DOUBLE) END)"
        )
    };
    let mut conds = Vec::new();
    if let Some(f) = p.filter.as_ref().map(|f| f.trim()) {
        conds.push(format!(
            "CAST(_dp AS VARCHAR) ILIKE '%' || {} || '%'",
            param(f)
        ));
    }
    for f in &p.filters {
        if p.distinct.as_deref() == Some(f.col.as_str()) {
            continue; // a dropdown lists the values its own filter would hide
        }
        let c = quote_ident(&f.col);
        let v = param(&f.value);
        conds.push(match f.op {
            FilterOp::Eq => format!("CAST({c} AS VARCHAR) = {v}"),
            FilterOp::Contains => format!("CAST({c} AS VARCHAR) ILIKE '%' || {v} || '%'"),
            op => {
                let o = match op {
                    FilterOp::Gt => ">",
                    FilterOp::Ge => ">=",
                    FilterOp::Lt => "<",
                    _ => "<=",
                };
                format!("{} {o} TRY_CAST({v} AS DOUBLE)", num(&c))
            }
        });
    }
    let where_ = if conds.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conds.join(" AND "))
    };
    let from = format!("FROM ({base}) _dp{where_}");
    if p.count {
        return format!("SELECT count(*) AS n {from}");
    }
    if let Some(d) = &p.distinct {
        let c = quote_ident(d);
        return format!(
            "SELECT DISTINCT CAST({c} AS VARCHAR) AS v {from} ORDER BY v NULLS LAST LIMIT {}",
            MAX_DISTINCT + 1
        );
    }
    if !p.stats.is_empty() {
        let mut sel = vec!["count(*) AS n".to_string()];
        for (i, col) in p.stats.iter().enumerate() {
            let c = quote_ident(col);
            let x = num(&c);
            sel.push(format!(
                "count({c}) AS n{i}, approx_count_distinct({c}) AS d{i}, sum({x}) AS s{i}, \
                 avg({x}) AS m{i}, median({x}) AS md{i}, min({x}) AS lo{i}, max({x}) AS hi{i}"
            ));
        }
        return format!("SELECT {} {from}", sel.join(", "));
    }
    // Each column's histogram (10 bins over its numeric values) and top 3
    // values. Every profiled column groups all of its values, so the browser
    // asks for one column per request (#118): asking for all at once runs
    // those aggregates together and multiplies the peak memory.
    if !p.profile.is_empty() {
        let parts: Vec<String> = p
            .profile
            .iter()
            .enumerate()
            .map(|(i, col)| {
                let c = quote_ident(col);
                let x = num(&c);
                // GROUP / ORDER BY position: a table column named `k`, `v`
                // or `n` would bind before the alias of the same name.
                format!(
                    "SELECT {i} AS c, 'h' AS t, k, NULL::VARCHAR AS v, count(*) AS n FROM \
                     (SELECT CASE WHEN _hi > _lo THEN least(9, floor((_x - _lo) / (_hi - _lo) * 10))::INTEGER \
                     ELSE 0 END AS k FROM (SELECT {x} AS _x FROM _f) _v, \
                     (SELECT min({x}) AS _lo, max({x}) AS _hi FROM _f) _b WHERE _x IS NOT NULL) _h GROUP BY 3 \
                     UNION ALL SELECT {i}, 't', NULL::INTEGER, v, n FROM \
                     (SELECT CAST({c} AS VARCHAR) AS v, count(*) AS n FROM _f WHERE {c} IS NOT NULL \
                     GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 3) _t"
                )
            })
            .collect();
        // By position (c, t, k, n DESC, v): `v` breaks ties between top
        // values with the same count, so the rows come back in one order
        // (the client shows them in it).
        return format!(
            "WITH _f AS (SELECT * {from}) {} ORDER BY 1, 2, 3, 5 DESC, 4",
            parts.join(" UNION ALL ")
        );
    }
    let order = match &p.sort {
        Some(c) => format!(
            " ORDER BY {} {} NULLS LAST",
            quote_ident(c),
            if p.desc { "DESC" } else { "ASC" }
        ),
        None => String::new(),
    };
    format!(
        "SELECT * {from}{order} LIMIT {} OFFSET {}",
        p.limit, p.offset
    )
}

/// One whitelisted dashboard parameter (`-- @param name [a, b] = a`).
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub allowed: Vec<String>,
    pub default: String,
}

/// Header-comment metadata of a dashboard `.sql` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DashboardMeta {
    pub title: String,
    /// `-- @nav <short label>`: the compact form of `title` for a nav bar
    /// entry or a start-page card — `title` stays the page's own heading
    /// and business-question phrasing; `None` when missing or empty, in
    /// which case every nav/card reader falls back to `title` (see
    /// [`DashboardMeta::nav_label`]).
    pub nav: Option<String>,
    pub params: Vec<Param>,
    pub refresh: u32,
    /// Extensions to `LOAD` before serving (`-- @load name`), identifier-only.
    pub loads: Vec<String>,
    /// `-- @vars a, b`: the only variables a viewer may set on a locked server
    /// (others are dropped); `None` = any (not reserved) variable.
    pub vars: Option<Vec<String>>,
    /// `-- @group Sales / EMEA`: where the dashboard sits in a sidebar or nav,
    /// with ` / ` between the levels; `None` = ungrouped.
    pub group: Option<String>,
    /// `-- @tags a, b`: free labels, trimmed, lower-cased, without duplicates,
    /// at most [`MAX_TAGS`].
    pub tags: Vec<String>,
    /// `-- @description <text>`: one line on what it answers (several lines
    /// are joined); `None` when missing or empty.
    pub description: Option<String>,
    /// `-- @owner <text>`: who looks after the dashboard (a name, a team, an
    /// address); `None` when missing or empty.
    pub owner: Option<String>,
    /// `-- @certified <YYYY-MM-DD>`: the day it was last checked; `None` when
    /// missing or not a valid date.
    pub certified: Option<String>,
    /// `-- @id <id>` (#772): the dashboard's id instead of its file name, so
    /// links, embed links, reports and options keep working when the file
    /// is renamed or moved. As written (trimmed); [`dashboard_files`]
    /// refuses one that isn't a valid id.
    pub id: Option<String>,
    /// `-- @order N`: where it sits in the served nav bar and the start
    /// page's card grid, ascending, among its siblings (same group, or
    /// ungrouped); `None` when missing or not a plain integer — such
    /// dashboards sort after every explicitly ordered one, alphabetically by
    /// id among themselves. See [`DashboardMeta::order_key`].
    pub order: Option<i64>,
    /// `-- @astables on`: show the "▦ Charts as tables" bar on this
    /// dashboard even when the viewer has never switched it on themselves
    /// (#401). `false` without the header, with `-- @astables off` (the same
    /// as not setting it), or with an unrecognized value (lint warns:
    /// `header/bad-astables`). A viewer's own on/off choice (the
    /// `dp-as-tables` remembered state) is independent of this and still
    /// applies even when the bar is hidden.
    pub astables: bool,
    /// `-- @ask on` in the header (#195): the dashboard offers Ask when the
    /// server's `ask` option is on too. See [`crate::sql::ask::header_on`].
    pub ask: bool,
    /// `-- @markdown_style <plain|card|callout>` (#536): the dashboard's own
    /// default `::MARKDOWN_STYLE`, used by every `::MARKDOWN` panel that sets
    /// no `::MARKDOWN_STYLE` of its own (and carries no `::CALLOUT`, which
    /// always draws 'callout'). `None` without the header, or with an
    /// unrecognized value (lint warns: `header/bad-markdown-style`) — every
    /// reader then falls back to 'callout'. See
    /// [`crate::roles::resolve_markdown_style`].
    pub markdown_style: Option<String>,
    /// `-- @layout story` (#1367): the page as one scrolling article —
    /// tabs become sections one after another, prose in a reading column,
    /// each input above what it controls (`-- @inputs auto` unless the
    /// header says `manual`), `::MARKDOWN` plain unless `-- @markdown_style`
    /// says otherwise. `None` for the usual grid (`grid`, or an unrecognized
    /// value: lint warns, `header/bad-layout`).
    pub layout: Option<String>,
    /// `-- @term <word or phrase>: <definition>` lines (#1381): a story's
    /// glossary — the first use of each term in a part is underlined and
    /// explains itself on hover, focus or tap. In file order; a line without
    /// `:` or with an empty side is skipped (lint warns: `header/bad-term`).
    pub terms: Vec<(String, String)>,
    /// `-- @tour <id> [title]` blocks (#518 PR B), in file order. See
    /// [`parse_dashboard_meta`] for the syntax and [`Tour`] for the fields.
    pub tours: Vec<Tour>,
    /// `-- @tour_autostart <id>`: start this tour once per browser on a
    /// viewer's first visit (`None` without the header, or if it names no
    /// tour — lint checks that: `tour/autostart-unknown`).
    pub tour_autostart: Option<String>,
    /// `-- @schema <id>` (#194, plan §4): the canonical contract
    /// (`canonical/<id>.sql`) this dashboard reads — only its tables
    /// (`agent/non-canonical-read`). `None` without the header or with an
    /// id that isn't a valid file name.
    pub schema: Option<String>,
    /// `-- @author <name>` (#1468): a report's byline; several lines are
    /// joined with ", ". `None` when missing or empty.
    pub author: Option<String>,
    /// `-- @date <text>` (#1468): the report's date as written (`today`
    /// stays `today`; the page shows the day it was drawn). `None` when
    /// missing or empty.
    pub date: Option<String>,
    /// `-- @abstract <text>` (#1468): a summary in the title block; several
    /// lines are joined, an empty `-- @abstract` line starts a new
    /// paragraph (`\n\n`). `None` when missing or empty.
    pub r#abstract: Option<String>,
    /// `-- @format slides` (#1479): the document is slides (16:9, a slide
    /// per part and section). `None` for a paginated document.
    pub format: Option<String>,
    /// `-- @paper <name>` (#1479): a typeset document's paper (`a4`,
    /// `us-letter`, …, Typst's names); `None` for the default.
    pub paper: Option<String>,
    /// `-- @reference-doc <file>` (#1506 P2): a PowerPoint template
    /// (`brand.potx`) in the report's folder whose masters and layouts the
    /// slides take; `None` for the built-in look (see
    /// [`crate::report::reference_doc_ok`]).
    pub reference_doc: Option<String>,
    /// `-- @title-notes <text>` lines (#1506 P3): the speaker notes of the
    /// title slide (a report's `::: notes` before its first part), joined
    /// by `\n`.
    pub title_notes: Option<String>,
}

/// One `-- @tour <id> [title]` block: an id (`^[A-Za-z_][A-Za-z0-9_-]{0,63}$`,
/// shared with [`crate::sql::name::valid`]), a title (the rest of the
/// `@tour` line, or `id` with `_`/`-` turned into spaces when omitted), and
/// its steps in file order. Neither the id's shape nor its uniqueness is
/// checked here — see `lint::tour_diags` (`tour/bad-id`, `tour/duplicate-id`).
#[derive(Debug, Clone, PartialEq)]
pub struct Tour {
    pub id: String,
    pub title: String,
    pub steps: Vec<TourStep>,
}

/// One step of a [`Tour`]: `<target>: <text>`. `target` is `page` (a
/// centred, spotlight-less callout) or a `-- @name`d element; `text` is
/// shown as plain text (never HTML) in the tour's callout. Neither is
/// validated here — see `lint::tour_diags` (`tour/unknown-panel`,
/// `tour/long-text`).
#[derive(Debug, Clone, PartialEq)]
pub struct TourStep {
    pub target: String,
    pub text: String,
}

/// The most steps one [`Tour`] keeps before the linter warns
/// (`tour/too-many-steps`) — steps beyond this are still parsed and shown,
/// the limit is advisory.
pub const MAX_TOUR_STEPS: usize = 20;
/// The most `-- @tour` blocks one dashboard keeps before the linter warns
/// (`tour/too-many`) — advisory, like [`MAX_TOUR_STEPS`].
pub const MAX_TOURS: usize = 10;
/// The longest a tour step's text may be before the linter warns
/// (`tour/long-text`) — advisory; the text is kept in full either way.
pub const MAX_TOUR_TEXT_CHARS: usize = 400;

/// `page` is reserved as a tour step's target: a centred callout with no
/// spotlight, for an intro or an outro. Shared with `-- @name` (#518 PR A),
/// which reserves the same word for the same reason.
pub const TOUR_PAGE_TARGET: &str = "page";

/// `-- @tour <id> [title]` (the header line only — not its step lines, see
/// [`tour_step_line`]): `id` is the text up to the first run of whitespace,
/// `title` is whatever follows it, trimmed (`""` when there is none).
pub fn tour_header_line(line: &str) -> Option<(&str, &str)> {
    let r = header_value(line, "tour")?;
    Some(match r.split_once(char::is_whitespace) {
        Some((id, title)) => (id, title.trim()),
        None => (r, ""),
    })
}

/// `id` with `_`/`-` turned into spaces — a `-- @tour`'s default title when
/// the author writes none.
pub fn default_tour_title(id: &str) -> String {
    id.chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect()
}

/// One `-- @tour`'s step line: `--` then at least two spaces or a tab, then
/// `<target>: <text>`. `line` is expected trimmed at its outer edges only
/// (as `parse_dashboard_meta` passes it), so the interior run of whitespace
/// right after `--` survives and is what tells a step line apart from an
/// ordinary `-- @key value` header line (a single space). Only the first
/// `:` splits target from text, so text may itself contain `:`.
pub fn tour_step_line(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("--")?;
    let indented = match rest.strip_prefix('\t') {
        Some(r) => r,
        None => rest.strip_prefix("  ")?,
    };
    let (target, text) = indented.trim_start().split_once(':')?;
    let target = target.trim();
    (!target.is_empty()).then(|| (target, text.trim()))
}

impl DashboardMeta {
    /// A served folder's nav entry: `{id, title, nav, group, tags,
    /// description, owner, certified}` (`window.__served.nav`). `nav` is
    /// `null` without `-- @nav`; a reader shows `nav || title` (see
    /// [`DashboardMeta::nav_label`]).
    pub fn nav_json(&self, id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "title": self.title, "nav": self.nav, "group": self.group,
            "tags": self.tags, "description": self.description, "owner": self.owner,
            "certified": self.certified,
        })
    }

    /// The compact nav/card label: `-- @nav` when set, else `-- @title`
    /// (which itself falls back to the file id — see [`parse_dashboard_meta`]).
    pub fn nav_label(&self) -> &str {
        self.nav.as_deref().unwrap_or(&self.title)
    }

    /// The sort key both `load_dashboards` (`serve` bin and the extension)
    /// order their dashboards by (#301): ascending `-- @order`, with an
    /// unordered dashboard (`None`) placed after every explicitly ordered
    /// one and broken by `id` — the same tie-break used when no dashboard
    /// sets `@order` at all, so existing (unordered) folders keep today's
    /// alphabetical-by-file-name order. This single key is what both the
    /// served nav bar and the start page's card grid end up sorted by,
    /// since both render dashboards in this same vec order (within a
    /// group/sub-group, which is otherwise sorted by name).
    pub fn order_key<'a>(&self, id: &'a str) -> (i64, &'a str) {
        (self.order.unwrap_or(i64::MAX), id)
    }
}

/// The day (UTC, `YYYY-MM-DD`) a file was last modified — a served
/// dashboard's "updated" on the landing page; `None` when unknown.
pub fn file_date(path: &std::path::Path) -> Option<String> {
    let secs = std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(iso_date_of_unix(secs))
}

/// `YYYY-MM-DD` (UTC) of a Unix time in seconds (the proleptic Gregorian
/// calendar; Howard Hinnant's `civil_from_days`).
pub fn iso_date_of_unix(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A calendar date written `YYYY-MM-DD` (as `-- @certified` wants it).
pub fn valid_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = &s[r];
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let (Some(y), Some(m), Some(d)) = (num(0..4), num(5..7), num(8..10)) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    y >= 1900 && (1..=days).contains(&d)
}

/// The most `-- @tags` a dashboard keeps (the rest are dropped; the linter
/// warns).
pub const MAX_TAGS: usize = 10;
/// A `-- @group` longer than this (in characters) is linted.
pub const MAX_GROUP_CHARS: usize = 80;
/// A `-- @nav` longer than this (in characters) is linted — it is meant to
/// be shorter than the `-- @title` it stands in for in a nav bar or card.
pub const MAX_NAV_CHARS: usize = 24;

/// The value of a `-- @<name>` header line (`None` when `line` is something
/// else). The value may be empty: `-- @group` alone gives `Some("")`.
pub fn header_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let r = line.trim().strip_prefix("-- @")?.strip_prefix(name)?;
    (r.is_empty() || r.starts_with(char::is_whitespace)).then(|| r.trim())
}

/// A `-- @group` value with its levels trimmed and joined by ` / `
/// (`Sales/EMEA` → `Sales / EMEA`); `None` when nothing is left.
pub fn normalize_group(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" / "))
}

/// The labels of a `-- @tags` value: trimmed, lower-cased, non-empty.
pub fn split_tags(raw: &str) -> impl Iterator<Item = String> + '_ {
    raw.split(',')
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
}

/// Parse `-- @title …`, `-- @nav <short label>`, `-- @refresh <s>`,
/// `-- @param name [a, b] = a`, `-- @load <extension>`, `-- @vars a, b`,
/// `-- @group a / b`, `-- @tags a, b`, `-- @description <text>`,
/// `-- @owner <text>`, `-- @certified <YYYY-MM-DD>`, `-- @order N`,
/// `-- @astables on|off`, `-- @tour <id> [title]` + its step lines,
/// `-- @tour_autostart <id>` header comments (a repeated `@group`/`@nav`/
/// `@astables`/`@tour_autostart` wins over the earlier one; `@tags` lines add
/// up; `@tour` blocks each add a [`Tour`]). A `@param` or `@vars` entry
/// naming a reserved `__claim_*` variable is ignored: claims are never
/// viewer-settable.
///
/// `-- @tour <id> [title]` starts a block; the immediately following lines
/// of the form `--` + two spaces or a tab + `<target>: <text>` are its
/// steps, in order, until a line that isn't shaped that way (even another
/// header line, or a blank one) ends the block — see [`tour_header_line`]
/// and [`tour_step_line`]. Neither the id's shape, its uniqueness, a step's
/// target, nor any of the advisory limits ([`MAX_TOURS`],
/// [`MAX_TOUR_STEPS`], [`MAX_TOUR_TEXT_CHARS`]) are enforced here — see
/// `lint::tour_diags`. The parser may scan the whole file, as it already
/// does for every other header key; put `@tour` blocks in the header.
pub fn parse_dashboard_meta(id: &str, script: &str) -> DashboardMeta {
    let mut m = DashboardMeta {
        title: id.to_string(),
        ask: crate::sql::ask::header_on(script),
        ..Default::default()
    };
    // `-- @tour`'s step lines (#518 PR B) are the comment lines *directly
    // following* the `@tour` line (or an already-accepted step line) — this
    // index names the tour still accepting them; any other line (even
    // another header key, or a blank line) closes the block.
    let mut current_tour: Option<usize> = None;
    for line in script.lines() {
        let l = line.trim();
        if let Some(i) = current_tour {
            if let Some((target, text)) = tour_step_line(l) {
                m.tours[i].steps.push(TourStep {
                    target: target.to_string(),
                    text: text.to_string(),
                });
                continue;
            }
            current_tour = None;
        }
        if let Some((tid, title)) = tour_header_line(l) {
            let title = if title.is_empty() {
                default_tour_title(tid)
            } else {
                title.to_string()
            };
            m.tours.push(Tour {
                id: tid.to_string(),
                title,
                steps: Vec::new(),
            });
            current_tour = Some(m.tours.len() - 1);
        } else if let Some(r) = header_value(l, "tour_autostart") {
            m.tour_autostart = Some(r.to_string()).filter(|s| !s.is_empty());
        } else if let Some(r) = l.strip_prefix("-- @title ") {
            m.title = r.trim().to_string();
        } else if let Some(r) = header_value(l, "nav") {
            m.nav = Some(r.to_string()).filter(|s| !s.is_empty());
        } else if let Some(r) = header_value(l, "id") {
            m.id = Some(r.to_string());
        } else if let Some(r) = header_value(l, "group") {
            m.group = normalize_group(r);
        } else if let Some(r) = header_value(l, "description") {
            if !r.is_empty() {
                m.description = Some(match m.description.take() {
                    Some(d) => format!("{d} {r}"),
                    None => r.to_string(),
                });
            }
        } else if let Some(r) = header_value(l, "schema") {
            // the first word: `-- @schema supplier-reliability (canonical/…)`
            m.schema = r
                .split_whitespace()
                .next()
                .filter(|id| {
                    id.len() <= 64
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                })
                .map(str::to_string);
        } else if let Some(r) = header_value(l, "author") {
            if !r.is_empty() {
                m.author = Some(match m.author.take() {
                    Some(a) => format!("{a}, {r}"),
                    None => r.to_string(),
                });
            }
        } else if let Some(r) = header_value(l, "format") {
            m.format = (r.eq_ignore_ascii_case("slides")).then(|| "slides".to_string());
        } else if let Some(r) = header_value(l, "paper") {
            m.paper = Some(r.to_ascii_lowercase()).filter(|p| {
                !p.is_empty()
                    && p.len() <= 32
                    && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            });
        } else if let Some(r) = header_value(l, "title-notes") {
            m.title_notes = Some(match m.title_notes.take() {
                Some(t) => format!("{t}\n{r}"),
                None => r.to_string(),
            });
        } else if let Some(r) = header_value(l, "reference-doc") {
            m.reference_doc = Some(r.trim_matches(['\'', '"']).to_string())
                .filter(|f| crate::report::reference_doc_ok(f));
        } else if let Some(r) = header_value(l, "date") {
            m.date = Some(r.to_string()).filter(|d| !d.is_empty());
        } else if let Some(r) = header_value(l, "abstract") {
            m.r#abstract = match (m.r#abstract.take(), r.is_empty()) {
                (None, true) => None,
                (None, false) => Some(r.to_string()),
                (Some(a), true) if a.ends_with("\n\n") => Some(a),
                (Some(a), true) => Some(format!("{a}\n\n")),
                (Some(a), false) if a.ends_with('\n') => Some(format!("{a}{r}")),
                (Some(a), false) => Some(format!("{a} {r}")),
            };
        } else if let Some(r) = header_value(l, "owner") {
            m.owner = Some(r.to_string()).filter(|o| !o.is_empty());
        } else if let Some(r) = header_value(l, "certified") {
            m.certified = Some(r.to_string()).filter(|d| valid_iso_date(d));
        } else if let Some(r) = header_value(l, "order") {
            m.order = r.parse::<i64>().ok();
        } else if let Some(r) = header_value(l, "astables") {
            match r {
                "on" => m.astables = true,
                "off" => m.astables = false,
                // an unrecognized value doesn't turn the bar on (lint warns)
                _ => {}
            }
        } else if let Some(r) = header_value(l, "markdown_style") {
            // an unrecognized value leaves it unset — every reader then
            // falls back to 'callout' (lint warns: header/bad-markdown-style)
            m.markdown_style = crate::roles::markdown_style_of(r).map(str::to_string);
        } else if let Some(r) = header_value(l, "term") {
            if let Some((t, d)) = r.split_once(':') {
                let (t, d) = (t.trim(), d.trim());
                if !t.is_empty() && !d.is_empty() && m.terms.len() < 64 {
                    m.terms.push((t.to_string(), d.to_string()));
                }
            }
        } else if let Some(r) = header_value(l, "layout") {
            // `grid` (the default) and anything unrecognized: no layout
            m.layout = (r.eq_ignore_ascii_case("story")).then(|| "story".to_string());
        } else if let Some(r) = header_value(l, "tags") {
            for t in split_tags(r) {
                if m.tags.len() < MAX_TAGS && !m.tags.contains(&t) {
                    m.tags.push(t);
                }
            }
        } else if let Some(r) = l.strip_prefix("-- @refresh ") {
            m.refresh = r.trim().parse().unwrap_or(0);
        } else if let Some(r) = l.strip_prefix("-- @load ") {
            let ext = r.trim();
            if valid_ident(ext) {
                m.loads.push(ext.to_string());
            }
        } else if let Some(r) = (l == "-- @vars")
            .then_some("")
            .or_else(|| l.strip_prefix("-- @vars "))
        {
            // A bare `-- @vars`: no viewer-settable variables at all (a
            // dashboard without inputs that turns Ask on, #195).
            let vars = m.vars.get_or_insert_with(Vec::new);
            for v in r.split(',').map(str::trim) {
                if valid_ident(v) && !crate::host::access::is_reserved_var(v) {
                    vars.push(v.to_ascii_lowercase());
                }
            }
        } else if let Some(r) = l.strip_prefix("-- @param ") {
            if let (Some(o), Some(c)) = (r.find('['), r.find(']')) {
                if c < o {
                    continue;
                }
                let name = r[..o].trim().to_string();
                let allowed: Vec<String> = r[o + 1..c]
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let default = r[c + 1..]
                    .split('=')
                    .nth(1)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| allowed.first().cloned())
                    .unwrap_or_default();
                if valid_ident(&name)
                    && !crate::host::access::is_reserved_var(&name)
                    && !allowed.is_empty()
                {
                    m.params.push(Param {
                        name,
                        allowed,
                        default,
                    });
                }
            }
        }
    }
    // #1367: a story reads as text, so its ::MARKDOWN is plain by default
    if m.layout.is_some() && m.markdown_style.is_none() {
        m.markdown_style = Some("plain".to_string());
    }
    m
}

/// Parse `?a=b&c=d` into a map (percent-decoded).
pub fn parse_query(url: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some((_, q)) = url.split_once('?') {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                out.insert(url_decode(k), url_decode(v));
            }
        }
    }
    out
}

/// Percent-decoding (`+` → space).
pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h = |b: u8| (b as char).to_digit(16);
                if let (Some(hi), Some(lo)) = (h(bytes[i + 1]), h(bytes[i + 2])) {
                    out.push((hi * 16 + lo) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Content type by file extension.
pub fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        // #740: `.mjs` too (the vendored SDK, web/vendor/): a module script
        // with another type is refused by the browser.
        Some("js" | "mjs") => "text/javascript",
        Some("md") => "text/markdown; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("parquet") => "application/vnd.apache.parquet",
        _ => "application/octet-stream",
    }
}

/// Is this body free of CLI dot-commands? The DuckDB CLI interprets a `-c`
/// argument (and any input line) starting with `.` as a meta command (`.shell`,
/// `.output`, `.read`, …). SQL never needs a line that starts with `.`.
pub fn has_dot_command(sql: &str) -> bool {
    sql.lines().any(|l| l.trim_start().starts_with('.'))
}

/// Does this body try to read the authoring session's own stdin, by one of
/// the *literal* ways DuckDB can reach it (`#304`; hardened per
/// sec-review-342 L1)? The long-lived `duckdb` CLI's stdin is the same pipe
/// the server writes every round's staged-query script to; a statement that
/// reads it (`read_csv('/dev/stdin')`, `COPY t FROM STDIN`, …) blocks
/// forever waiting for more of that pipe.
///
/// **This is a cheap, best-effort fast path only — it is not the real
/// guarantee.** It cannot see a path built at query time (string
/// concatenation, `getvariable`, …), so it cannot catch every way to reach
/// the same hang. The actual bound is the per-round timeout in
/// `Live::round_with` (`src/bin/serve.rs`, `--query-timeout`, default
/// 120s): a round that doesn't finish in time gets its `duckdb` child
/// killed and the next query starts a fresh session, regardless of *why*
/// the round hung. Checked case-insensitively against:
/// - `/dev/stdin` or `/dev/fd/0`, with repeated `/` and `/./` path segments
///   collapsed first, so `/dev//stdin`, `/dev/./stdin`, … are caught too;
/// - `/proc/self/fd/0`, `/proc/thread-self/fd/0` or `/proc/<pid>/fd/0`
///   (a numeric pid);
/// - a bare `FROM STDIN` (`COPY … FROM STDIN`, which DuckDB reads as
///   `/dev/stdin`), matched as its own tokens, not as a substring of a
///   longer identifier.
///
/// Checked against the plain bytes of the body (a literal elsewhere, e.g.
/// in an unrelated string value, is refused too — this fails closed like
/// [`has_dot_command`], not a sandbox).
pub fn reads_stdin(sql: &str) -> bool {
    let lower = sql.to_ascii_lowercase();
    let segs: Vec<&str> = lower
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    // Every segment but the match's last is bounded by `/` on both sides
    // (an exact-equality check is enough); the last one often isn't — the
    // path sits inside a quoted literal with no `/` before the closing
    // punctuation (`'/dev/stdin'`), so its segment is `stdin'` or `stdin')`,
    // not `stdin`. `ends(seg, word)` allows that trailing non-identifier
    // junk without matching `stdinner` as `stdin`.
    segs.windows(2)
        .any(|w| w[0] == "dev" && ends(w[1], "stdin"))
        || segs
            .windows(3)
            .any(|w| w[0] == "dev" && w[1] == "fd" && ends(w[2], "0"))
        || segs.windows(4).any(|w| {
            w[0] == "proc"
                && (w[1] == "self"
                    || w[1] == "thread-self"
                    || w[1].bytes().all(|b| b.is_ascii_digit()))
                && w[2] == "fd"
                && ends(w[3], "0")
        })
        || contains_from_stdin(&lower)
}

/// `seg` is exactly `word`, or starts with `word` followed by a character
/// that can't continue an identifier — the trailing quote/paren/`;` after a
/// matched path's last segment (`'/dev/stdin')` splits into a `stdin')`
/// segment). `stdinner` is not `stdin` either way.
fn ends(seg: &str, word: &str) -> bool {
    match seg.strip_prefix(word) {
        Some(rest) => rest
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_'),
        None => false,
    }
}

/// Does `lower` (already lowercased) contain a bare `FROM STDIN` — as two
/// adjacent word tokens, so `from_stdin_table` (one identifier) doesn't
/// match?
fn contains_from_stdin(lower: &str) -> bool {
    let mut prev_was_from = false;
    for tok in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if tok.is_empty() {
            continue;
        }
        if prev_was_from && tok == "stdin" {
            return true;
        }
        prev_was_from = tok == "from";
    }
    false
}

/// Refuse a `data`/`--site --data` directory that is too broad to safely
/// publish or serve read-only: the filesystem root, a top-level system
/// directory (`/etc`, `/home`, `/tmp`, …), the temp directory, or `$HOME`
/// itself / anything that contains it (so a typo like `--data ~` can't turn
/// into "every file I own is now world-readable over HTTP"). Moved here
/// (#417) from `duckext/src/serve.rs` (where it guarded
/// `LockedOptions::parse`'s `options.data`) so `dashboard --site --data`
/// shares the exact same rule — a published site copies the folder onto a
/// public host, so accepting a too-broad one there is worse than serving it
/// read-only locally.
pub fn too_broad(dir: &Path) -> Option<String> {
    let Some(parent) = dir.parent() else {
        return Some("the filesystem root".into());
    };
    const SYSTEM: [&str; 16] = [
        "bin", "boot", "dev", "etc", "home", "lib", "lib64", "opt", "proc", "root", "run", "sbin",
        "sys", "tmp", "usr", "var",
    ];
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if parent.parent().is_none() && SYSTEM.contains(&name) {
        return Some("a system directory".into());
    }
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    for (what, p) in home
        .map(|p| ("the home directory", p))
        .chain([("the temp directory", std::env::temp_dir())])
    {
        if p.canonicalize().is_ok_and(|p| p.starts_with(dir)) {
            return Some(format!("it contains {what}"));
        }
    }
    None
}

// ----------------------------------------------- data-folder read-only ---
// Moved here from `duckext/src/serve.rs` (#417) so `dashboard --site`'s own
// pre-publish check — and its build-time `nav_picker` — can share the exact
// rule the locked server enforces at startup and on every request, instead
// of a second copy drifting out of sync. The locked server still owns
// `check_read_only`/`build_nav_picker` themselves (they need a live DuckDB
// connection); only the DuckDB-connection-free parts live here.

/// `Ok` if `sql` (a panel, or a setup statement if `setup`) may run with a
/// data folder open: a panel must be one query; a setup statement may also
/// be `SET VARIABLE <name> = <expr>` or `CREATE [OR REPLACE] TEMP TABLE|VIEW
/// <name> AS <query>` or `CREATE [OR REPLACE] TEMP MACRO <name>(…) AS <expr |
/// TABLE query>` (#1249; its name may not shadow a function), whose
/// expression / query must parse as one query —
/// classified by DuckDB's own parser ([`crate::host::policy::statement_query`],
/// [`crate::host::policy::check_query`]), the same way the access policy is.
pub fn read_only_statement(
    sql: &str,
    setup: bool,
    duck: &mut dyn crate::host::policy::Duck,
) -> Result<(), String> {
    let query = if setup {
        if let Some(name) = crate::host::policy::created_macro(sql) {
            crate::host::policy::check_macro_name(duck, &name)?;
        }
        crate::host::policy::statement_query(sql).map_err(|e| format!("with a data folder: {e}"))?
    } else {
        sql.to_string()
    };
    crate::host::policy::check_query(duck, &query)
        .map_err(|e| format!("with a data folder, only queries (SELECT …) are allowed: {e}"))
}

/// Is `lit` (a typed literal from `sv::sql_literal`/[`sql_literal`]) an
/// acceptable value for a `path_vars` variable: a string or integer that is
/// one plain path segment — `[A-Za-z0-9_.-]`, not starting with `.` (so
/// never `.`, `..` or a hidden file), no `/` — or NULL?
pub fn valid_path_value(lit: &str) -> bool {
    if lit == "NULL" || (!lit.is_empty() && lit.bytes().all(|b| b.is_ascii_digit())) {
        return true;
    }
    lit.strip_prefix('\'')
        .and_then(|l| l.strip_suffix('\''))
        .is_some_and(valid_path_value_text)
}

/// The same rule as [`valid_path_value`], but on a raw value (as a
/// `nav_picker.sql` row returns it, or a `dashboard --site` build-time
/// query), not a SQL literal's `'…'` quoting.
pub fn valid_path_value_text(v: &str) -> bool {
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())) || valid_dashboard_id(v)
}

/// `nav_picker.sql`'s options are inlined into every served page (or baked
/// into `dashboard --site`'s `site.json`): cap how many rows it may return
/// and how long one label may be.
pub const NAV_PICKER_MAX_OPTIONS: usize = 2_000;
pub const NAV_PICKER_MAX_LABEL: usize = 200;

/// `sql` (the author's `nav_picker.sql`, already checked read-only) wrapped
/// so every column comes back as text: `COLUMNS(*)::VARCHAR` casts whatever
/// type the author's query gives a column, so a `VARCHAR`-only row reader
/// can read it regardless.
///
/// Security review of #410, L1: the closing `)` is on its own line, after a
/// newline — never appended right after `sql`'s own text — so a `sql` that
/// ends in a `-- comment` with no newline of its own (a line comment runs to
/// end of line) can never swallow it and produce a confusing "missing )"
/// parse error instead of the real refusal from [`read_only_statement`].
pub fn wrap_nav_picker_sql(sql: &str) -> String {
    format!(
        "SELECT COLUMNS(*)::VARCHAR FROM (\n{}\n) AS __anofox_nav_picker",
        sql.trim().trim_end_matches(';')
    )
}

/// `rows` (already fetched, two `VARCHAR` columns) to the (value, label)
/// pairs a page (or a published site) gets — dropping any row whose value
/// isn't a plain `path_vars` name (the exact rule [`valid_path_value`]
/// enforces on every request), and refusing the whole result if a row has
/// the wrong column count or the result is too big to inline into every
/// page. Shared by the locked server's `build_nav_picker` (a live DuckDB
/// connection) and `dashboard --site` (the `duckdb` CLI): both fetch rows
/// their own way and hand them here.
pub fn nav_picker_rows_to_options(
    rows: &[Vec<Option<String>>],
) -> Result<Vec<(String, String)>, String> {
    if rows.len() > NAV_PICKER_MAX_OPTIONS {
        return Err(format!(
            "options.nav_picker.sql returned more than {NAV_PICKER_MAX_OPTIONS} rows — its list \
             is sent to every page, so keep it short"
        ));
    }
    let mut out = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        if row.len() != 2 {
            return Err(format!(
                "options.nav_picker.sql must return exactly two columns (value, label), got {}",
                row.len()
            ));
        }
        let Some(value) = row[0].as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
            eprintln!("[anofox-serve] options.nav_picker: row {i} has no value, dropped");
            continue;
        };
        if !valid_path_value_text(value) {
            eprintln!(
                "[anofox-serve] options.nav_picker: row {i}'s value ({}) is not a plain name, dropped",
                crate::host::access::diag(value)
            );
            continue;
        }
        let mut label = row[1].as_deref().unwrap_or(value).trim().to_string();
        if label.is_empty() {
            label = value.to_string();
        }
        if label.chars().count() > NAV_PICKER_MAX_LABEL {
            label = label.chars().take(NAV_PICKER_MAX_LABEL).collect();
        }
        out.push((value.to_string(), label));
    }
    Ok(out)
}

// --------------------------------------------- nav_pickers: daterange ---
// #556: a second nav-picker type, a global time window (`options.nav_pickers`
// / the still-accepted singular `options.nav_picker`). Its `sql` (optional)
// returns exactly one row of two columns, `(min, max)`, the full available
// date range — the same author-text, run-once-per-snapshot trust level as a
// dropdown picker's `sql` ([`nav_picker_rows_to_options`], above). `presets`
// are computed from that `max` (never wall-clock `today()`, so a published
// snapshot's "last 7d" means the same thing on every viewer's clock and
// still means the same thing on a later refresh only if the data's own max
// date moved) — pure Rust date arithmetic here, not a second DuckDB query,
// so it needs no connection and is reusable by `dashboard --site`'s
// connection-free parts the same way `valid_path_value_text` already is.

/// `DATERANGE_PRESET_NAMES`: the fixed, documented preset vocabulary
/// `options.nav_pickers[].presets` may list — an unknown entry refuses the
/// server start (`LockedOptions::parse`) rather than being silently dropped,
/// the same posture as an unknown `options` key.
pub const DATERANGE_PRESET_NAMES: &[&str] = &["last 7d", "last 30d", "last 90d", "all"];

pub fn valid_daterange_preset(name: &str) -> bool {
    DATERANGE_PRESET_NAMES.contains(&name)
}

/// `s` parses as `YYYY-MM-DD`, a real proleptic-Gregorian calendar date
/// (month `01`-`12`, day valid for that month, leap years handled) — never
/// from the viewer directly, only from a `nav_pickers[].sql` row (already
/// cast to `VARCHAR` the way [`wrap_nav_picker_sql`] casts every column) or
/// a `path_vars` literal a viewer already passed [`valid_path_value`]'s
/// plain-name shape check. Returns the date as a day count (days since
/// `0000-03-01`, Howard Hinnant's `days_from_civil`) so callers can compare
/// and do arithmetic (`to - from`, `max - 6`) with plain integer ops instead
/// of a second date library.
pub fn parse_iso_date(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b.iter().enumerate().all(|(i, c)| {
        if matches!(i, 4 | 7) {
            *c == b'-'
        } else {
            c.is_ascii_digit()
        }
    }) {
        return None;
    }
    let (y, m, d) = (
        s[0..4].parse::<i64>().ok()?,
        s[5..7].parse::<i64>().ok()?,
        s[8..10].parse::<i64>().ok()?,
    );
    if !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap {
                29
            } else {
                28
            }
        }
    };
    if d > max_day {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// Howard Hinnant's `days_from_civil`: proleptic-Gregorian `(y, m, d)` to a
/// day count relative to `1970-01-01` (so it also lines up with Unix epoch
/// day numbers, useful only as a sanity check, never relied on here).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The inverse of [`days_from_civil`] via [`parse_iso_date`]: a day count
/// back to `YYYY-MM-DD`.
pub fn format_iso_date(days: i64) -> String {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// `rows` (already fetched, one row of two `VARCHAR` columns) to `(min,
/// max)` day counts — `options.nav_pickers[].sql`'s documented shape: exactly
/// one row, two columns, each a real calendar date, `min <= max`. Shared by
/// the locked server's connection and `dashboard --site`'s `duckdb` CLI rows,
/// same as [`nav_picker_rows_to_options`] is for a dropdown picker.
pub fn daterange_bounds_from_rows(rows: &[Vec<Option<String>>]) -> Result<(i64, i64), String> {
    if rows.len() != 1 {
        return Err(format!(
            "options.nav_pickers[].sql (daterange) must return exactly one row (min, max), got {}",
            rows.len()
        ));
    }
    let row = &rows[0];
    if row.len() != 2 {
        return Err(format!(
            "options.nav_pickers[].sql (daterange) must return exactly two columns (min, max), got {}",
            row.len()
        ));
    }
    let parse = |i: usize, which: &str| -> Result<i64, String> {
        let v = row[i]
            .as_deref()
            .ok_or_else(|| format!("options.nav_pickers[].sql (daterange): {which} is NULL"))?;
        parse_iso_date(v).ok_or_else(|| {
            format!(
                "options.nav_pickers[].sql (daterange): {which} ({}) is not a YYYY-MM-DD date",
                crate::host::access::diag(v)
            )
        })
    };
    let min = parse(0, "min")?;
    let max = parse(1, "max")?;
    if min > max {
        return Err("options.nav_pickers[].sql (daterange) must return min <= max".to_string());
    }
    Ok((min, max))
}

/// `preset` (one of [`DATERANGE_PRESET_NAMES`]) to a `(from, to)` day-count
/// window inside `[min, max]`, computed from `max` — never wall-clock
/// `today()`, so the same snapshot always answers "last 7d" the same way.
/// `"last Nd"` is the N calendar days ending on `max`, inclusive, clamped up
/// to `min` if the data doesn't go back that far; `"all"` is `(min, max)`.
pub fn daterange_preset_bounds(preset: &str, min: i64, max: i64) -> Option<(i64, i64)> {
    let n: i64 = match preset {
        "all" => return Some((min, max)),
        "last 7d" => 7,
        "last 30d" => 30,
        "last 90d" => 90,
        _ => return None,
    };
    Some(((max - (n - 1)).max(min), max))
}

#[cfg(test)]
mod tests {

    /// #1485: a variable's name is quoted, so a keyword or an odd name works.
    #[test]
    fn set_variable_quotes_the_name() {
        assert_eq!(set_variable("Table", "'x'"), "SET VARIABLE \"Table\" = 'x'");
        assert_eq!(set_variable("a\"b", "1"), "SET VARIABLE \"a\"\"b\" = 1");
    }
    #[test]
    fn csv_cells_quote_and_neutralise_formulas() {
        use super::csv_cell;
        assert_eq!(csv_cell("plain"), "\"plain\"");
        assert_eq!(csv_cell("a \"b\""), "\"a \"\"b\"\"\"");
        assert_eq!(csv_cell("=HYPERLINK(1)"), "\"'=HYPERLINK(1)\"");
        assert_eq!(csv_cell("+1+A1"), "\"'+1+A1\"");
        assert_eq!(csv_cell("@SUM"), "\"'@SUM\"");
        assert_eq!(csv_cell("\tx"), "\"'\tx\"");
        assert_eq!(csv_cell("-1.5"), "\"-1.5\"");
        assert_eq!(csv_cell("-2e10"), "\"-2e10\"");
        assert_eq!(csv_cell("-1+A1"), "\"'-1+A1\"");
        assert_eq!(csv_cell(""), "\"\"");
    }

    #[test]
    fn content_types_of_the_builders_files() {
        assert_eq!(
            super::content_type("vendor/anthropic-sdk-1.21.0.mjs"),
            "text/javascript"
        );
        assert_eq!(
            super::content_type("assist/functions.js"),
            "text/javascript"
        );
        assert!(super::content_type("assist/guide.md").starts_with("text/markdown"));
        assert_eq!(super::content_type("x.bin"), "application/octet-stream");
    }

    #[test]
    fn duckdb_esm_modules_only_when_asked() {
        let plain = super::page_csp("n", "'none'");
        let esm = super::page_csp_with("n", "'none'", true);
        for m in [
            super::CDN_APACHE_ARROW,
            super::CDN_TSLIB,
            super::CDN_FLATBUFFERS,
        ] {
            assert!(!plain.contains(m) && esm.contains(m), "{m}");
        }
    }

    #[test]
    fn csp_origins_match_assist_csp() {
        let js = include_str!("../../web/assist-csp.js");
        for (name, v) in [
            ("DUCKDB_WASM", super::CDN_DUCKDB_WASM),
            ("KATEX", super::CDN_KATEX),
            ("DUCKDB_EXT", super::DUCKDB_EXT),
            ("USGS", super::USGS),
        ] {
            assert!(
                js.contains(&format!("export const {name} = \"{v}\";")),
                "{name} differs from web/assist-csp.js"
            );
        }
    }

    use super::*;
    use serde_json::json;

    /// #556: `parse_iso_date`/`format_iso_date` round-trip, and reject the
    /// shapes a `nav_pickers[].sql` row or a viewer-chosen `path_vars` value
    /// could send that merely *look* plain-name-shaped (digits and dashes)
    /// without being a real calendar date.
    #[test]
    fn iso_date_round_trips_and_rejects_garbage() {
        for s in [
            "2026-01-15",
            "2026-02-28",
            "2024-02-29",
            "0001-01-01",
            "9999-12-31",
        ] {
            let d = parse_iso_date(s).unwrap_or_else(|| panic!("{s} should parse"));
            assert_eq!(format_iso_date(d), s);
        }
        // Not a leap year.
        assert!(parse_iso_date("2023-02-29").is_none());
        // Month/day out of range, wrong shape, not digits.
        for s in [
            "2026-13-01",
            "2026-00-01",
            "2026-02-30",
            "2026-1-15",
            "20260115",
            "2026/01/15",
            "",
            "2026-01-15x",
            "DROP TABLE",
        ] {
            assert!(parse_iso_date(s).is_none(), "{s} should not parse");
        }
        // Ordering across a day count must agree with calendar order (used
        // for `from <= to` and for clamping).
        assert!(parse_iso_date("2026-01-01").unwrap() < parse_iso_date("2026-01-02").unwrap());
        assert!(parse_iso_date("2025-12-31").unwrap() < parse_iso_date("2026-01-01").unwrap());
    }

    #[test]
    fn daterange_bounds_from_rows_checks_shape_and_order() {
        let row = |a: Option<&str>, b: Option<&str>| {
            vec![vec![a.map(str::to_string), b.map(str::to_string)]]
        };
        let (min, max) =
            daterange_bounds_from_rows(&row(Some("2026-01-01"), Some("2026-01-31"))).unwrap();
        assert_eq!(
            (format_iso_date(min), format_iso_date(max)),
            ("2026-01-01".to_string(), "2026-01-31".to_string())
        );
        // min > max.
        assert!(daterange_bounds_from_rows(&row(Some("2026-02-01"), Some("2026-01-01"))).is_err());
        // Not a date / NULL / wrong column count.
        assert!(daterange_bounds_from_rows(&row(Some("not a date"), Some("2026-01-31"))).is_err());
        assert!(daterange_bounds_from_rows(&row(None, Some("2026-01-31"))).is_err());
        assert!(daterange_bounds_from_rows(&[vec![Some("2026-01-01".into())]]).is_err());
        // No rows, or more than one.
        assert!(daterange_bounds_from_rows(&[]).is_err());
        assert!(daterange_bounds_from_rows(&[
            row(Some("2026-01-01"), Some("2026-01-31")).remove(0),
            row(Some("2026-01-01"), Some("2026-01-31")).remove(0),
        ])
        .is_err());
    }

    #[test]
    fn daterange_preset_bounds_relative_to_max_not_wall_clock() {
        let min = parse_iso_date("2026-01-01").unwrap();
        let max = parse_iso_date("2026-01-31").unwrap();
        let (f, t) = daterange_preset_bounds("last 7d", min, max).unwrap();
        assert_eq!(
            (format_iso_date(f), format_iso_date(t)),
            ("2026-01-25".to_string(), "2026-01-31".to_string())
        );
        // Clamped to `min` when the window would reach past it.
        let tight_min = parse_iso_date("2026-01-29").unwrap();
        let (f, _) = daterange_preset_bounds("last 7d", tight_min, max).unwrap();
        assert_eq!(f, tight_min);
        let (f, t) = daterange_preset_bounds("all", min, max).unwrap();
        assert_eq!((f, t), (min, max));
        assert!(daterange_preset_bounds("last 7 days", min, max).is_none());
        for p in DATERANGE_PRESET_NAMES {
            assert!(valid_daterange_preset(p));
        }
        assert!(!valid_daterange_preset("last week"));
    }

    #[test]
    fn frame_ancestors_are_origins() {
        for ok in [
            "'self'",
            "'none'",
            "https://app.example.com",
            "https://app.example.com:8443",
            "http://127.0.0.1:8080",
            "http://localhost",
            "http://[::1]:3000",
        ] {
            assert!(valid_frame_ancestor(ok), "{ok}");
        }
        for bad in [
            "http://app.example.com",
            "http://127.0.0.1.evil.com",
            "http://localhost:",
            "http://localhost:80a",
            "http://evil.com:127.0.0.1",
            "https://*.example.com",
            "*",
            "https://a b",
        ] {
            assert!(!valid_frame_ancestor(bad), "{bad}");
        }
    }

    // #772: `-- @id`, subfolders with `options.folders`, duplicate ids.
    #[test]
    fn dashboard_files_read_ids_and_folders() {
        let d = std::env::temp_dir().join(format!("afx-dashfiles-{}", random_token()));
        for sub in ["sales", "assets", "tasks", ".git", "bad name"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        let w = |p: &str, s: &str| std::fs::write(d.join(p), s).unwrap();
        w("overview.sql", "SELECT 1::METRIC;");
        w("sales/weekly.sql", "-- @id sales-weekly\nSELECT 2::METRIC;");
        w("sales/eu.sql", "-- @group Regions\nSELECT 3::METRIC;");
        w("assets/x.sql", "SELECT 4::METRIC;");
        w("tasks/t.sql", "SELECT 5::METRIC;");
        w(".git/h.sql", "SELECT 6::METRIC;");
        w("bad name/b.sql", "SELECT 7::METRIC;");
        w("notes.txt", "x");
        let ids = |folders| -> Vec<(String, Option<String>)> {
            dashboard_files(&d, folders)
                .unwrap()
                .into_iter()
                .map(|f| (f.id, f.meta.group))
                .collect()
        };
        // without `folders`: the folder itself only
        assert_eq!(ids(false), vec![("overview".to_string(), None)]);
        // with it: one level down, the folder as the default group
        assert_eq!(
            ids(true),
            vec![
                ("overview".to_string(), None),
                ("eu".to_string(), Some("Regions".to_string())),
                ("sales-weekly".to_string(), Some("sales".to_string())),
            ]
        );
        // two files with one id, or a bad -- @id: an error naming the files
        w("sales/overview.sql", "SELECT 8::METRIC;");
        let e = dashboard_files(&d, true).unwrap_err();
        assert!(
            e.contains("'overview'") && e.contains("sales/overview.sql"),
            "{e}"
        );
        assert!(
            dashboard_files(&d, false).is_ok(),
            "not read without folders"
        );
        std::fs::remove_file(d.join("sales/overview.sql")).unwrap();
        w("overview.sql", "-- @id ../x\nSELECT 1::METRIC;");
        let e = dashboard_files(&d, false).unwrap_err();
        assert!(e.contains("-- @id '../x'"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dashboard_id_from_path_matches_file_stem_not_a_repeated_suffix_trim() {
        // Review of #538 round 2: must agree with `Path::file_stem()`
        // (what the server's own loader uses), not with trimming a
        // literal ".sql" suffix (which, unlike file_stem, repeats).
        assert_eq!(
            dashboard_id_from_path(Path::new("d.sql")),
            Some("d".to_string())
        );
        // A name with an extra dot before the extension: file_stem()
        // strips only the final ".sql", leaving the other dot in the id
        // (".": allowed mid-id by valid_dashboard_id).
        assert_eq!(
            dashboard_id_from_path(Path::new("d.sql.sql")),
            Some("d.sql".to_string())
        );
        // Only the last path component matters (the server's own
        // `read_dir` isn't recursive either, but `file_stem()` itself
        // only ever looks at the final component).
        assert_eq!(
            dashboard_id_from_path(Path::new("nested/dir/my-report_v2.sql")),
            Some("my-report_v2".to_string())
        );
        // Not a .sql file at all (and a dotfile like ".sql" has no
        // extension at all by `Path`'s own rules — one dot, at the
        // start — so it is refused the same way).
        assert_eq!(dashboard_id_from_path(Path::new("d.txt")), None);
        assert_eq!(dashboard_id_from_path(Path::new(".sql")), None);
        // A stem the server would never register: a space isn't in
        // `valid_dashboard_id`'s allowed set.
        assert_eq!(dashboard_id_from_path(Path::new("odd name.sql")), None);
    }

    #[test]
    fn escaping() {
        assert_eq!(
            html_escape("<a href=\"x\">'&"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;"
        );
        let s = json_for_script(&json!({"sql": "</script><script>alert(1)</script>"}));
        assert!(!s.contains("</script>") && !s.contains('<'), "{s}");
        // still valid JSON that decodes to the original
        let back: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(back["sql"], "</script><script>alert(1)</script>");
    }

    #[test]
    fn submit_disabled_html_escapes_and_names_the_reason() {
        let html = submit_disabled_html(
            "Check <b>my</b> answer",
            3,
            "Submitting needs the dashboard server",
        );
        assert!(html.contains("class=\"panel submit-panel\""));
        assert!(html.contains("class=\"submit-btn\" disabled aria-disabled=\"true\""));
        assert!(html.contains("aria-describedby=\"submit-reason-3\""));
        assert!(html.contains("id=\"submit-reason-3\""));
        assert!(html.contains("Submitting needs the dashboard server"));
        // The label's own markup is escaped, not rendered as HTML.
        assert!(html.contains("Check &lt;b&gt;my&lt;/b&gt; answer"));
        assert!(!html.contains("<b>my</b>"));
        // A blank label falls back to "Submit", same default as `mkSubmit`.
        assert!(submit_disabled_html("   ", 0, "x").contains(">Submit<"));
    }

    #[test]
    fn literals_are_only_literals() {
        assert_eq!(sql_literal(&json!("EU")).unwrap(), "'EU'");
        assert_eq!(
            sql_literal(&json!("' || (SELECT 1) || '")).unwrap(),
            "''' || (SELECT 1) || '''"
        );
        assert_eq!(sql_literal(&json!(5)).unwrap(), "5");
        assert_eq!(sql_literal(&json!(-2.5)).unwrap(), "-2.5");
        assert_eq!(sql_literal(&json!(true)).unwrap(), "TRUE");
        assert_eq!(sql_literal(&json!(null)).unwrap(), "NULL");
        assert_eq!(sql_literal(&json!(["a", "b'c"])).unwrap(), "['a', 'b''c']");
        assert!(sql_literal(&json!({"a": 1})).is_err());
        assert!(sql_literal(&json!([["nested"]])).is_err());
        assert!(sql_literal(&json!("a\u{0}b")).is_err());
        assert!(sql_literal(&json!("x".repeat(MAX_VALUE_LEN + 1))).is_err());
    }

    #[test]
    fn panel_request() {
        let r = parse_panel_request(
            r#"{"dashboard":"sales","panel":3,"vars":{"region":"EU","n":[1,2]},"page":{"limit":5,"offset":10,"sort":"c\"1","desc":true,"filter":"x"}}"#,
        )
        .unwrap();
        assert_eq!(r.dashboard, "sales");
        assert_eq!(r.panel, 3);
        assert!(r.vars.contains(&("region".into(), "'EU'".into())));
        let (sql, params) = page_sql("SELECT 1 AS c0;", r.page.as_ref().unwrap());
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT 1 AS c0) _dp WHERE CAST(_dp AS VARCHAR) ILIKE '%' || ? || '%' ORDER BY \"c\"\"1\" DESC NULLS LAST LIMIT 5 OFFSET 10"
        );
        assert_eq!(params, vec!["x".to_string()]);
        assert!(parse_panel_request(r#"{"dashboard":"../x","panel":0}"#).is_err());
        assert!(parse_panel_request(r#"{"dashboard":"a","panel":0,"sql":"SELECT 1"}"#).is_err());
        assert!(
            parse_panel_request(r#"{"dashboard":"a","panel":0,"vars":{"x; DROP":1}}"#).is_err()
        );
        assert!(
            parse_panel_request(r#"{"dashboard":"a","panel":0,"vars":{"x":{"a":1}}}"#).is_err()
        );
    }

    /// #210: DuckDB's variable names are case-insensitive, and of two
    /// spellings of one name in a request the later `SET` wins — so the
    /// parsed request keeps only that spelling, matching what the server
    /// would actually run.
    #[test]
    fn panel_request_keeps_the_last_spelling_of_a_variable() {
        let r = parse_panel_request(r#"{"dashboard":"d","panel":0,"vars":{"A":1,"a":2}}"#).unwrap();
        assert_eq!(r.vars, vec![("a".to_string(), "2".to_string())]);

        let r = parse_panel_request(r#"{"dashboard":"d","panel":0,"vars":{"a":2,"A":1}}"#).unwrap();
        assert_eq!(r.vars, vec![("A".to_string(), "1".to_string())]);

        let r = parse_panel_request(r#"{"dashboard":"d","panel":0,"vars":{"a":1,"b":2}}"#).unwrap();
        assert_eq!(
            r.vars,
            vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string())
            ]
        );
    }

    /// A `::PERIOD`'s eight variables (as the browser captures them from its
    /// `SET VARIABLE`s) are accepted and bound as literals, NULLs included.
    #[test]
    fn panel_request_with_period_vars() {
        let res = crate::period::resolve_json("default=mtd; compare=none; today=2026-03-31", "{}");
        let vars: serde_json::Map<String, serde_json::Value> = res["vars"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (format!("p_{k}"), v.clone()))
            .collect();
        assert_eq!(vars.len(), crate::period::SUFFIXES.len());
        let body = serde_json::json!({"dashboard": "sales", "panel": 4, "vars": vars});
        let r = parse_panel_request(&body.to_string()).unwrap();
        assert!(r.vars.contains(&("p_from".into(), "'2026-03-01'".into())));
        assert!(r.vars.contains(&("p_prev_from".into(), "NULL".into())));
        assert!(r.vars.contains(&("p_label".into(), "'Mar 2026'".into())));
        assert!(r.vars.contains(&("p_grain".into(), "'day'".into())));
    }

    #[test]
    fn page_column_filters_stats_distinct() {
        let page = |j: &str| parse_page(&serde_json::from_str(j).unwrap());
        // column filters: every value is a parameter, every name a quoted identifier
        let p = page(
            r#"{"filters":[{"col":"re\"gion","op":"eq","value":"EU"},{"col":"amt","op":"ge","value":10},
                {"col":"note","op":"contains","value":"it's"}],"sort":"amt","limit":20}"#,
        )
        .unwrap();
        let (sql, params) = page_sql("SELECT * FROM t", &p);
        assert_eq!(
            sql,
            "SELECT * FROM (SELECT * FROM t) _dp WHERE CAST(\"re\"\"gion\" AS VARCHAR) = ? \
             AND (CASE WHEN isfinite(TRY_CAST(CAST(\"amt\" AS VARCHAR) AS DOUBLE)) THEN TRY_CAST(CAST(\"amt\" AS VARCHAR) AS DOUBLE) END) >= TRY_CAST(? AS DOUBLE) \
             AND CAST(\"note\" AS VARCHAR) ILIKE '%' || ? || '%' ORDER BY \"amt\" ASC NULLS LAST LIMIT 20 OFFSET 0"
        );
        assert_eq!(params, vec!["EU", "10", "it's"]);
        // the inline form escapes quotes in the literal
        assert!(page_sql_inline("SELECT * FROM t", &p).contains("ILIKE '%' || 'it''s' || '%'"));
        // stats: one row of aggregates over the filtered result
        let p =
            page(r#"{"stats":["amt","region"],"filters":[{"col":"amt","op":"lt","value":"5"}]}"#)
                .unwrap();
        let (sql, params) = page_sql("SELECT * FROM t", &p);
        assert!(sql.starts_with(
            "SELECT count(*) AS n, count(\"amt\") AS n0, approx_count_distinct(\"amt\") AS d0"
        ));
        assert!(sql.contains("sum((CASE WHEN isfinite(TRY_CAST(CAST(\"region\" AS VARCHAR) AS DOUBLE)) THEN TRY_CAST(CAST(\"region\" AS VARCHAR) AS DOUBLE) END)) AS s1"));
        assert!(sql.contains("median((CASE WHEN isfinite(TRY_CAST(CAST(\"amt\" AS VARCHAR) AS DOUBLE)) THEN TRY_CAST(CAST(\"amt\" AS VARCHAR) AS DOUBLE) END)) AS md0"));
        assert_eq!(params, vec!["5"]);
        // distinct ignores the column's own filter, keeps the others
        let p = page(
            r#"{"distinct":"region","filters":[{"col":"region","op":"eq","value":"EU"},{"col":"amt","op":"gt","value":1}]}"#,
        )
        .unwrap();
        let (sql, params) = page_sql("SELECT * FROM t", &p);
        assert!(sql.starts_with("SELECT DISTINCT CAST(\"region\" AS VARCHAR) AS v FROM"));
        assert!(sql.ends_with("ORDER BY v NULLS LAST LIMIT 51"));
        assert_eq!(params, vec!["1"]);
        // profile: per column a histogram and the top values, over the filtered rows
        let p =
            page(r#"{"profile":["amt"],"filters":[{"col":"amt","op":"lt","value":"5"}]}"#).unwrap();
        let (sql, params) = page_sql("SELECT * FROM t", &p);
        assert!(sql.starts_with("WITH _f AS (SELECT * FROM (SELECT * FROM t) _dp WHERE"));
        assert!(sql.contains("SELECT 0 AS c, 'h' AS t"));
        assert!(sql.contains("GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 3"));
        assert_eq!(params, vec!["5"]);
        // rejected
        for bad in [
            r#"{"filters":[{"col":"a","op":"like","value":"x"}]}"#,
            r#"{"filters":[{"col":"a","op":"eq","value":{"x":1}}]}"#,
            r#"{"filters":[{"col":"","op":"eq","value":"x"}]}"#,
            r#"{"stats":["a"],"count":true}"#,
            r#"{"distinct":"a","stats":["a"]}"#,
            r#"{"profile":["a"],"stats":["a"]}"#,
            r#"{"profile":"a"}"#,
            r#"{"limit":0}"#,
            r#"{"sql":"SELECT 1"}"#,
        ] {
            assert!(page(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn host_allowlist() {
        let none: Vec<String> = vec![];
        let ok = |h: &str, allowed: &[String]| host_allowed(Some(h), 8095, allowed);
        // loopback names on the right port
        for h in [
            "127.0.0.1:8095",
            "localhost:8095",
            "[::1]:8095",
            "LOCALHOST:8095",
        ] {
            assert!(ok(h, &none), "{h}");
        }
        // DNS rebinding: an attacker's name pointed at 127.0.0.1 is refused
        assert!(!ok("evil.example:8095", &none));
        assert!(!ok("127.0.0.1:9999", &none));
        assert!(!host_allowed(None, 8095, &none));
        assert!(!ok("", &none));
        // allowlisted names: with any port, or with an exact port
        let allowed = vec!["dash.example.com".to_string(), "intranet:8443".to_string()];
        assert!(ok("dash.example.com", &allowed));
        assert!(ok("Dash.Example.com:443", &allowed));
        assert!(ok("intranet:8443", &allowed));
        assert!(!ok("intranet:8444", &allowed));
        assert!(!ok("evil.example", &allowed));
        assert!(ok("anything:1", &["*".to_string()]));
    }

    #[test]
    fn host_and_origin() {
        assert!(host_is_loopback(Some("127.0.0.1:8080"), 8080));
        assert!(host_is_loopback(Some("localhost:8080"), 8080));
        assert!(host_is_loopback(Some("[::1]:8080"), 8080));
        assert!(!host_is_loopback(Some("evil.example:8080"), 8080));
        assert!(!host_is_loopback(Some("127.0.0.1:9999"), 8080));
        assert!(!host_is_loopback(None, 8080));
        assert!(origin_matches_host(None, Some("127.0.0.1:8080")));
        assert!(origin_matches_host(
            Some("http://127.0.0.1:8080"),
            Some("127.0.0.1:8080")
        ));
        assert!(!origin_matches_host(
            Some("http://127.0.0.1:9999"),
            Some("127.0.0.1:8080")
        ));
        assert!(!origin_matches_host(Some("null"), Some("127.0.0.1:8080")));
        assert!(
            is_loopback_bind("127.0.0.1")
                && is_loopback_bind("::1")
                && !is_loopback_bind("0.0.0.0")
        );
    }

    #[test]
    fn authoring_guard() {
        let g = AuthoringGuard::new(8080);
        assert_eq!(g.token.len(), 32);
        let good = RequestMeta {
            host: Some("127.0.0.1:8080"),
            ..Default::default()
        };
        assert_eq!(g.check(&good), Err(Denied::NoToken));
        let cookie = format!("a=b; {}={}", g.cookie_name(), g.token);
        let with_cookie = RequestMeta {
            cookie: Some(&cookie),
            ..good
        };
        assert_eq!(g.check(&with_cookie), Ok(()));
        let rebound = RequestMeta {
            host: Some("attacker.example:8080"),
            ..with_cookie
        };
        assert_eq!(g.check(&rebound), Err(Denied::BadHost));
        let csrf = RequestMeta {
            origin: Some("http://localhost:3000"),
            ..with_cookie
        };
        assert_eq!(g.check(&csrf), Err(Denied::BadOrigin));
        let hdr = RequestMeta {
            token_header: Some(&g.token),
            ..good
        };
        assert_eq!(g.check(&hdr), Ok(()));
        let (loc, set) = g.bootstrap(&format!("/?token={}", g.token)).unwrap();
        assert_eq!(loc, "/");
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
        assert!(g.bootstrap("/?token=nope").is_none());
        for odd in [
            "//evil.example/",
            "/\\evil.example/",
            "/\\/evil.example/",
            "/%5Cevil.example/",
            "/%5cevil.example/",
            "/a\rb",
            "/a\x0bb",
            "x",
        ] {
            let (loc, _) = g.bootstrap(&format!("{odd}?token={}", g.token)).unwrap();
            assert_eq!(loc, "/", "{odd:?}");
        }
        let (loc, _) = g.bootstrap(&format!("/d/sales?token={}", g.token)).unwrap();
        assert_eq!(loc, "/d/sales");
        // #155: every parameter but the token survives, as sent.
        let (loc, _) = g
            .bootstrap(&format!(
                "/?theme=dark&token={}&v.run=a%20b&v.ch=x&v.ch=y",
                g.token
            ))
            .unwrap();
        assert_eq!(loc, "/?theme=dark&v.run=a%20b&v.ch=x&v.ch=y");
        let (loc, _) = g
            .bootstrap(&format!("/d/sales?%74oken={}&zoom=1", g.token))
            .unwrap();
        assert_eq!(loc, "/d/sales?zoom=1");
        let (loc, _) = g
            .bootstrap(&format!("/?token={}&v.a=\r\nX: y", g.token))
            .unwrap();
        assert_eq!(loc, "/");
        let (loc, _) = g
            .bootstrap(&format!("//evil.example/?token={}&a=1", g.token))
            .unwrap();
        assert_eq!(loc, "/?a=1");
        // other spellings of the key go too
        let t = &g.token;
        let (loc, _) = g
            .bootstrap(&format!(
                "/?token={t}&TOKEN={t}&token[]={t}&token+={t}&token%00={t}&a=1;token={t}&%20Token%20={t}&b=2"
            ))
            .unwrap();
        assert_eq!(loc, "/?a=1&b=2");
    }

    #[test]
    fn dashboard_meta() {
        let m = parse_dashboard_meta(
            "s",
            "-- @title Sales\n-- @param region [EU, US] = US\n-- @load anofox_forecast\n-- @load x; DROP\nSELECT 1;",
        );
        assert_eq!(m.title, "Sales");
        assert_eq!(m.params[0].default, "US");
        assert_eq!(m.loads, vec!["anofox_forecast".to_string()]);
        assert_eq!(m.vars, None);
        // claims are never viewer-settable: not as a @param, not in @vars
        let m = parse_dashboard_meta(
            "s",
            "-- @param __claim_user [alice, bob]\n-- @param __CLAIM_x [a]\n-- @vars Region, selected, __claim_groups, bad name\nSELECT 1;",
        );
        assert!(m.params.is_empty());
        assert_eq!(
            m.vars,
            Some(vec!["region".to_string(), "selected".to_string()])
        );
        // a bare `-- @vars`: none at all (not "any"); `-- @varsx` is no header
        assert_eq!(
            parse_dashboard_meta("s", "-- @vars\nSELECT 1;").vars,
            Some(vec![])
        );
        assert_eq!(parse_dashboard_meta("s", "-- @varsx\nSELECT 1;").vars, None);
    }

    #[test]
    fn dashboard_meta_group_and_tags() {
        let m = parse_dashboard_meta("s", "SELECT 1;");
        assert_eq!((m.group, m.tags.len()), (None, 0));
        let m = parse_dashboard_meta(
            "s",
            "-- @title  Weekly sales\n-- @group  Sales/ EMEA \n-- @tags weekly, KPI , ,emea\n\
             --  @tags kpi, Margin\nSELECT 1;",
        );
        assert_eq!(m.title, "Weekly sales");
        assert_eq!(m.group.as_deref(), Some("Sales / EMEA"));
        // `--  @tags` (two spaces) is not a header line
        assert_eq!(m.tags, ["weekly", "kpi", "emea"]);
        let m = parse_dashboard_meta(
            "s",
            "-- @group Ops\n-- @group  \n-- @groups x\n-- @tagsx y\n-- @tags k, kpi\nSELECT 1;",
        );
        assert_eq!(m.group, None, "an empty @group later ungroups");
        assert_eq!(m.tags, ["k", "kpi"]);
        let many: Vec<String> = (0..14).map(|i| format!("t{i}")).collect();
        let m = parse_dashboard_meta("s", &format!("-- @tags {}\n", many.join(",")));
        assert_eq!(m.tags.len(), MAX_TAGS);
        assert_eq!(m.tags[9], "t9");
        assert_eq!(
            normalize_group("a / b / c").as_deref(),
            Some("a / b / c"),
            "deeper paths are kept as written"
        );
        assert_eq!(header_value("-- @group", "group"), Some(""));
        // owner and certification
        let m = parse_dashboard_meta(
            "s",
            "-- @owner  Finance team <fin@example.com> \n-- @certified 2026-10-15\nSELECT 1;",
        );
        assert_eq!(m.owner.as_deref(), Some("Finance team <fin@example.com>"));
        assert_eq!(m.certified.as_deref(), Some("2026-10-15"));
        let j = m.nav_json("s");
        // #301: an explicit nav/start-page order
        let m = parse_dashboard_meta("s", "-- @order -3\nSELECT 1;");
        assert_eq!(m.order, Some(-3));
        assert_eq!(m.order_key("s"), (-3, "s"));
        for bad in [
            "-- @order\n",
            "-- @order  \n",
            "-- @order one\n",
            "-- @order 1.5\n",
        ] {
            let m = parse_dashboard_meta("s", bad);
            assert_eq!(m.order, None, "{bad:?}");
            assert_eq!(m.order_key("s"), (i64::MAX, "s"));
        }
        // ties and unordered dashboards break on id
        let mut ds = ["z", "a", "m"]
            .iter()
            .map(|id| (parse_dashboard_meta(id, "-- @order 1\nSELECT 1;"), *id))
            .collect::<Vec<_>>();
        ds.sort_by(|(am, aid), (bm, bid)| am.order_key(aid).cmp(&bm.order_key(bid)));
        assert_eq!(
            ds.iter().map(|(_, id)| *id).collect::<Vec<_>>(),
            ["a", "m", "z"]
        );
        let mut mixed = [
            ("zzz_first", Some(1)),
            ("aaa_second", Some(2)),
            ("mmm_third", None),
        ]
        .iter()
        .map(|(id, order)| {
            let script = match order {
                Some(n) => format!("-- @order {n}\nSELECT 1;"),
                None => "SELECT 1;".to_string(),
            };
            (parse_dashboard_meta(id, &script), *id)
        })
        .collect::<Vec<_>>();
        mixed.sort_by(|(am, aid), (bm, bid)| am.order_key(aid).cmp(&bm.order_key(bid)));
        assert_eq!(
            mixed.iter().map(|(_, id)| *id).collect::<Vec<_>>(),
            ["zzz_first", "aaa_second", "mmm_third"],
            "explicit @order wins over file-name order; unordered sorts last"
        );
        assert_eq!(j["owner"], "Finance team <fin@example.com>");
        assert_eq!(j["certified"], "2026-10-15");
        assert!(j["group"].is_null() && j["tags"].as_array().unwrap().is_empty());
        // #355: -- @nav is a short label distinct from -- @title; without
        // one, nav_label falls back to the title (which itself falls back
        // to the file id — see the top of this function).
        let m = parse_dashboard_meta(
            "s",
            "-- @title Which products depend on this supplier, and how badly?\n\
             -- @nav Supplier risk\nSELECT 1;",
        );
        assert_eq!(m.nav.as_deref(), Some("Supplier risk"));
        assert_eq!(m.nav_label(), "Supplier risk");
        assert_eq!(m.nav_json("s")["nav"], "Supplier risk");
        let m = parse_dashboard_meta("s", "-- @title Ops board\nSELECT 1;");
        assert_eq!(m.nav, None);
        assert_eq!(m.nav_label(), "Ops board");
        assert!(m.nav_json("s")["nav"].is_null());
        // an empty @nav is no @nav, same as @owner/@group
        let m = parse_dashboard_meta("s", "-- @nav \nSELECT 1;");
        assert_eq!(m.nav, None);
        // a later @nav wins over an earlier one, same as @title/@owner
        let m = parse_dashboard_meta("s", "-- @nav First\n-- @nav Second\nSELECT 1;");
        assert_eq!(m.nav.as_deref(), Some("Second"));
        // #401: off by default; `on` shows the "Charts as tables" bar; a
        // bad/missing value (including bare `-- @astables`) is the same as
        // not setting it; a later @astables wins over an earlier one.
        assert!(!parse_dashboard_meta("s", "SELECT 1;").astables);
        assert!(parse_dashboard_meta("s", "-- @astables on\nSELECT 1;").astables);
        assert!(!parse_dashboard_meta("s", "-- @astables off\nSELECT 1;").astables);
        assert!(!parse_dashboard_meta("s", "-- @astables\nSELECT 1;").astables);
        assert!(!parse_dashboard_meta("s", "-- @astables maybe\nSELECT 1;").astables);
        assert!(
            !parse_dashboard_meta("s", "-- @astables on\n-- @astables off\nSELECT 1;").astables
        );
        assert!(parse_dashboard_meta("s", "-- @astables off\n-- @astables on\nSELECT 1;").astables);
        // #536: the dashboard's own ::MARKDOWN_STYLE default; a bad/missing
        // value is `None`, same as not setting it; a later one wins.
        // #1367: a story's default is plain; its own header still wins
        let story = parse_dashboard_meta("s", "-- @layout story\nSELECT 1;");
        assert_eq!(story.layout.as_deref(), Some("story"));
        assert_eq!(story.markdown_style.as_deref(), Some("plain"));
        let card =
            parse_dashboard_meta("s", "-- @markdown_style card\n-- @layout Story\nSELECT 1;");
        assert_eq!(
            (card.layout.as_deref(), card.markdown_style.as_deref()),
            (Some("story"), Some("card"))
        );
        assert_eq!(
            parse_dashboard_meta("s", "-- @layout grid\nSELECT 1;").layout,
            None
        );
        assert_eq!(
            parse_dashboard_meta("s", "-- @layout essay\nSELECT 1;").layout,
            None
        );
        // #1468: a report's title block; authors join, an empty
        // `-- @abstract` line starts a paragraph
        let r = parse_dashboard_meta(
            "s",
            "-- @author Ana\n-- @author Ben\n-- @date 2026-12-04\n-- @abstract One\n-- @abstract two.\n-- @abstract\n-- @abstract\n-- @abstract Three.\nSELECT 1;",
        );
        assert_eq!(r.author.as_deref(), Some("Ana, Ben"));
        assert_eq!(r.date.as_deref(), Some("2026-12-04"));
        assert_eq!(r.r#abstract.as_deref(), Some("One two.\n\nThree."));
        let none = parse_dashboard_meta("s", "-- @author\n-- @date \n-- @abstract\nSELECT 1;");
        assert_eq!(
            (none.author, none.date, none.r#abstract),
            (None, None, None)
        );
        // #1381: a story's glossary
        let g = parse_dashboard_meta(
            "s",
            "-- @term censored: still on its way\n-- @term Weibull model:a curve for delays\n-- @term nothing here\n-- @term : no term\nSELECT 1;",
        );
        assert_eq!(
            g.terms,
            vec![
                ("censored".into(), "still on its way".into()),
                ("Weibull model".into(), "a curve for delays".into())
            ]
        );
        assert_eq!(parse_dashboard_meta("s", "SELECT 1;").markdown_style, None);
        assert_eq!(
            parse_dashboard_meta("s", "-- @markdown_style plain\nSELECT 1;").markdown_style,
            Some("plain".to_string())
        );
        assert_eq!(
            parse_dashboard_meta("s", "-- @markdown_style PLAIN\nSELECT 1;").markdown_style,
            Some("plain".to_string())
        );
        assert_eq!(
            parse_dashboard_meta("s", "-- @markdown_style\nSELECT 1;").markdown_style,
            None
        );
        assert_eq!(
            parse_dashboard_meta("s", "-- @markdown_style boxed\nSELECT 1;").markdown_style,
            None
        );
        assert_eq!(
            parse_dashboard_meta(
                "s",
                "-- @markdown_style plain\n-- @markdown_style card\nSELECT 1;"
            )
            .markdown_style,
            Some("card".to_string())
        );
        let m = parse_dashboard_meta(
            "s",
            "-- @description Which stores sell\n-- @description  the most?\n-- @description\nSELECT 1;",
        );
        assert_eq!(
            m.description.as_deref(),
            Some("Which stores sell the most?")
        );
        assert_eq!(
            m.nav_json("s")["description"],
            "Which stores sell the most?"
        );
        for (secs, day) in [
            (0, "1970-01-01"),
            (951_782_400, "2000-02-29"),
            (1_792_195_200, "2026-10-17"),
            (4_107_456_000, "2100-02-28"),
        ] {
            assert_eq!(iso_date_of_unix(secs), day, "{secs}");
        }
        let m = parse_dashboard_meta("s", "-- @owner\n-- @certified 15.10.2026\nSELECT 1;");
        assert_eq!((m.owner, m.certified), (None, None));
        for ok in ["2026-10-15", "2024-02-29", "2000-02-29", "1999-12-31"] {
            assert!(valid_iso_date(ok), "{ok}");
        }
        for bad in [
            "2026-13-01",
            "2026-02-29",
            "1900-02-29",
            "2026-04-31",
            "2026-10-1",
            "2026/10/15",
            "26-10-15",
            "2026-10-15x",
            "+026-10-15",
            "1800-01-01",
            "",
            "2026-00-10",
        ] {
            assert!(!valid_iso_date(bad), "{bad}");
        }
        assert_eq!(header_value("-- @title x", "group"), None);
    }

    #[test]
    fn dashboard_meta_tours() {
        // Two tours, a `page` step, and `@tour_autostart`.
        let m = parse_dashboard_meta(
            "s",
            "-- @tour cockpit_intro Cockpit in three steps\n\
             --   page: This page lists every monitored model.\n\
             --   severity_kpi: This is a model's severity.\n\
             --   status_table: Click a model to open its page.\n\
             -- @tour_autostart cockpit_intro\n\
             -- @tour details\n\
             --   detail_chart: Trend over time.\n\
             SELECT 1;",
        );
        assert_eq!(m.tours.len(), 2);
        assert_eq!(m.tours[0].id, "cockpit_intro");
        assert_eq!(m.tours[0].title, "Cockpit in three steps");
        assert_eq!(
            m.tours[0].steps,
            vec![
                TourStep {
                    target: "page".into(),
                    text: "This page lists every monitored model.".into()
                },
                TourStep {
                    target: "severity_kpi".into(),
                    text: "This is a model's severity.".into()
                },
                TourStep {
                    target: "status_table".into(),
                    text: "Click a model to open its page.".into()
                },
            ]
        );
        assert_eq!(m.tour_autostart.as_deref(), Some("cockpit_intro"));
        assert_eq!(m.tours[1].id, "details");
        assert_eq!(m.tours[1].title, "details"); // no title given: id, unchanged (no `_`/`-`)
        assert_eq!(m.tours[1].steps.len(), 1);

        // No title: `_`/`-` become spaces.
        let m = parse_dashboard_meta("s", "-- @tour my_cool-tour\nSELECT 1;");
        assert_eq!(m.tours[0].title, "my cool tour");

        // A tab character also starts a step line.
        let m = parse_dashboard_meta("s", "-- @tour t\n--\tkpi: text\nSELECT 1;");
        assert_eq!(m.tours[0].steps[0].target, "kpi");

        // The block ends at the first non-step line — even a blank one, or
        // another header key — so a later stray `--  x: y` isn't a step of
        // the tour that came before it.
        let m = parse_dashboard_meta("s", "-- @tour t\n--   a: one\n\n--   b: two\nSELECT 1;");
        assert_eq!(m.tours[0].steps.len(), 1);
        assert_eq!(m.tours[0].steps[0].target, "a");
        let m = parse_dashboard_meta(
            "s",
            "-- @tour t\n--   a: one\n-- @title x\n--   b: two\nSELECT 1;",
        );
        assert_eq!(m.tours[0].steps.len(), 1);

        // A step's text may itself contain `:` — only the first one splits.
        let m = parse_dashboard_meta("s", "-- @tour t\n--   kpi: ratio: 3:1\nSELECT 1;");
        assert_eq!(m.tours[0].steps[0].text, "ratio: 3:1");

        // A single space after `--` is a header line, not a step — single-
        // space `-- @…` lines (even one that looks like a step but isn't
        // indented enough) never attach.
        let m = parse_dashboard_meta("s", "-- @tour t\n-- not a step\nSELECT 1;");
        assert_eq!(m.tours[0].steps.len(), 0);

        // Without `-- @tour`, `@tour_autostart` is still just a plain value.
        let m = parse_dashboard_meta("s", "SELECT 1;");
        assert_eq!((m.tours.len(), m.tour_autostart), (0, None));
        let m = parse_dashboard_meta("s", "-- @tour_autostart\nSELECT 1;");
        assert_eq!(m.tour_autostart, None, "an empty value is no autostart");

        // Two consecutive `@tour` blocks with no steps in between.
        let m = parse_dashboard_meta("s", "-- @tour a\n-- @tour b\n--   x: y\nSELECT 1;");
        assert_eq!(m.tours.len(), 2);
        assert_eq!(m.tours[0].steps.len(), 0);
        assert_eq!(m.tours[1].steps.len(), 1);
    }

    #[test]
    fn reserved_claim_variables_are_rejected() {
        for name in [
            "__claim_user",
            "__CLAIM_USER",
            "__claim_groups",
            "__Claim_tenant",
        ] {
            let body = format!(r#"{{"dashboard":"d","panel":1,"vars":{{"{name}":"admin"}}}}"#);
            let e = parse_panel_request(&body).unwrap_err();
            assert!(e.contains("reserved"), "{name}: {e}");
        }
        assert!(
            parse_panel_request(r#"{"dashboard":"d","panel":1,"vars":{"claim_user":"x"}}"#).is_ok()
        );
        for name in ["anofox_data", "ANOFOX_Data"] {
            let body = format!(r#"{{"dashboard":"d","panel":1,"vars":{{"{name}":"/etc"}}}}"#);
            assert!(
                parse_panel_request(&body).unwrap_err().contains("reserved"),
                "{name}"
            );
        }
        // ct_eq: equal only when equal, whatever the lengths
        assert!(ct_eq("abc", "abc") && !ct_eq("abc", "abd") && !ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a") && ct_eq("", "") && !ct_eq("abc\0", "abc"));
    }

    #[test]
    fn dot_commands() {
        assert!(has_dot_command(".shell id"));
        assert!(has_dot_command("SELECT 1;\n  .read x"));
        assert!(!has_dot_command("SELECT 1.5, t.x FROM t"));
    }

    #[test]
    fn stdin_reads() {
        assert!(reads_stdin("SELECT * FROM read_csv('/dev/stdin')"));
        assert!(
            reads_stdin("select * from READ_CSV('/DEV/STDIN')"),
            "case-insensitive"
        );
        assert!(
            reads_stdin("COPY t FROM '/dev/fd/0'"),
            "the /dev/fd/0 alias"
        );
        assert!(!reads_stdin("SELECT * FROM read_csv('data.csv')"));
        assert!(!reads_stdin("SELECT 'stdin is just a word here' AS note"));
    }

    /// sec-review-342 L1: every bypass the review found against the old
    /// literal-substring check.
    #[test]
    fn stdin_reads_bypasses() {
        assert!(
            reads_stdin("COPY t FROM STDIN;"),
            "FROM STDIN (no path at all — DuckDB reads /dev/stdin)"
        );
        assert!(
            reads_stdin("copy t from \tstdin ;"),
            "FROM STDIN, any whitespace, case-insensitive"
        );
        assert!(
            reads_stdin("SELECT * FROM read_csv('/proc/self/fd/0')"),
            "/proc/self/fd/0"
        );
        assert!(
            reads_stdin("SELECT * FROM read_csv('/proc/thread-self/fd/0')"),
            "/proc/thread-self/fd/0"
        );
        assert!(
            reads_stdin("SELECT * FROM read_csv('/proc/1234/fd/0')"),
            "/proc/<pid>/fd/0"
        );
        assert!(
            reads_stdin("SELECT * FROM read_csv('/dev//stdin')"),
            "a repeated slash"
        );
        assert!(
            reads_stdin("SELECT * FROM read_text('/dev/./stdin')"),
            "a /./ segment"
        );
        assert!(
            reads_stdin("SELECT * FROM read_csv('/dev/.//./stdin')"),
            "several repeated/./ segments"
        );
        // Not bypasses (unchanged from before): a computed path is out of
        // scope for this fast path (the round timeout covers it), and a
        // word that merely contains "from"/"stdin" as part of a longer
        // identifier must not false-positive.
        assert!(!reads_stdin("SELECT * FROM read_csv('/dev/' || 'stdin')"));
        assert!(!reads_stdin("SELECT * FROM from_stdin_table"));
        assert!(!reads_stdin("SELECT * FROM read_csv('-')"));
        assert!(!reads_stdin("SELECT * FROM read_csv('/dev/std[i]n')"));
        assert!(!reads_stdin("SELECT /proc_stats FROM t")); // no /fd/0 at all
    }

    #[test]
    fn broad_data_folders_are_refused() {
        assert!(too_broad(Path::new("/")).is_some());
        for d in ["/etc", "/usr", "/home", "/tmp", "/var"] {
            assert!(too_broad(Path::new(d)).is_some(), "{d}");
        }
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        assert!(too_broad(&tmp).is_some());
        if let Some(home) =
            std::env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok())
        {
            assert!(too_broad(&home).is_some());
            assert!(too_broad(home.parent().unwrap()).is_some());
            assert!(too_broad(&home.join("runs")).is_none());
        }
        assert!(too_broad(&tmp.join("anofox-runs")).is_none());
        assert!(too_broad(Path::new("/srv/runs")).is_none());
        assert!(too_broad(Path::new("/data")).is_none());
    }

    // ── #517 S2: /api/submit's own request parsing + CSRF gate ───────────

    #[test]
    fn origin_required_and_matches_host_needs_a_real_origin() {
        assert!(origin_required_and_matches_host(
            Some("https://d.example.com"),
            Some("d.example.com")
        ));
        // Unlike `origin_matches_host`, a *missing* Origin is refused here.
        assert!(!origin_required_and_matches_host(
            None,
            Some("d.example.com")
        ));
        assert!(!origin_required_and_matches_host(
            Some("https://evil.example.com"),
            Some("d.example.com")
        ));
    }

    #[test]
    fn submit_id_is_bounded_hex() {
        assert!(valid_submit_id("deadbeef"));
        assert!(valid_submit_id(&"a".repeat(64)));
        assert!(!valid_submit_id(""));
        assert!(!valid_submit_id(&"a".repeat(65)));
        assert!(!valid_submit_id("not-hex!"));
        assert!(!valid_submit_id("DEAD BEEF"));
    }

    #[test]
    fn parse_submit_request_accepts_the_plan_example() {
        let r = parse_submit_request(
            r#"{"dashboard": "tutorial", "panel": 7, "id": "deadbeef", "vars": {"q1": "B", "note": "hi", "region": "EU"}}"#,
        )
        .unwrap();
        assert_eq!(r.dashboard, "tutorial");
        assert_eq!(r.panel, 7);
        assert_eq!(r.id, "deadbeef");
        assert_eq!(r.vars.len(), 3);
    }

    #[test]
    fn parse_submit_request_refuses_a_user_or_seq_field() {
        // Plan §4.1: "There is no `user`, `ts` or `seq` field" — those are
        // the server's; a client naming one is an unknown field, not
        // silently ignored.
        for extra in ["user", "ts", "seq"] {
            let body = format!(r#"{{"dashboard": "t", "panel": 0, "id": "ab", "{extra}": "x"}}"#);
            assert!(
                parse_submit_request(&body).is_err(),
                "unexpected field '{extra}' should be refused"
            );
        }
    }

    #[test]
    fn parse_submit_request_refuses_a_reserved_or_invalid_var() {
        assert!(parse_submit_request(
            r#"{"dashboard": "t", "panel": 0, "id": "ab", "vars": {"__claim_user": "x"}}"#
        )
        .is_err());
        assert!(parse_submit_request(
            r#"{"dashboard": "t", "panel": 0, "id": "ab", "vars": {"anofox_data": "x"}}"#
        )
        .is_err());
    }
}
