//! #1504: `dashboard edit report.md` — the Reports page bound to one file.
//! The server half, over HTTP: the token becomes a cookie, other hosts are
//! refused, the file loads and saves (409 on a stale base), a change on disk
//! wakes the watch, and the report's folder is served read-only — its data,
//! not the report, dot-files, other types or a link out of it.
#![cfg(all(feature = "serve", feature = "pdf"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

struct Server {
    child: Child,
    port: u16,
    cookie: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One HTTP/1.1 request: (status, headers, body).
fn http(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    extra: &str,
    body: &str,
) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let out = String::from_utf8_lossy(&out).into_owned();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

fn start(dir: &std::path::Path) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .arg("edit")
        .arg(dir.join("report.md"))
        .args(["--no-open", "--port", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("dashboard edit");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let url = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| {
            l.trim()
                .strip_prefix("http://127.0.0.1:")
                .map(str::to_string)
        })
        .expect("the login URL");
    let port: u16 = url.split('/').next().unwrap().parse().unwrap();
    let path = &url[url.find('/').unwrap()..];
    assert!(path.contains("app=reports"), "{path}");
    // the token in the URL becomes a cookie, the URL loses it
    let (status, head, _) = http(port, "GET", path, &format!("127.0.0.1:{port}"), "", "");
    assert_eq!(status, 303, "{head}");
    let location = head
        .lines()
        .find_map(|l| l.strip_prefix("Location: "))
        .unwrap();
    assert!(
        location.contains("app=reports") && !location.contains("token"),
        "{location}"
    );
    let cookie = head
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    Server {
        child,
        port,
        cookie,
    }
}

impl Server {
    fn get(&self, path: &str) -> (u16, String, String) {
        let host = format!("127.0.0.1:{}", self.port);
        http(
            self.port,
            "GET",
            path,
            &host,
            &format!("Cookie: {}\r\n", self.cookie),
            "",
        )
    }
    fn put(&self, path: &str, body: &str) -> (u16, String, String) {
        let host = format!("127.0.0.1:{}", self.port);
        let extra = format!(
            "Cookie: {}\r\nOrigin: http://{host}\r\nContent-Type: application/json\r\n",
            self.cookie
        );
        http(self.port, "PUT", path, &host, &extra, body)
    }
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {body}"))
}

#[test]
fn edit_a_report_file_together() {
    let dir = std::env::temp_dir().join(format!("anofox_edit_1504_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("report.md"), "---\ntitle: T\n---\n# A\nOne.\n").unwrap();
    std::fs::write(dir.join("data/sales.csv"), "region,n\nEU,1\n").unwrap();
    std::fs::write(dir.join(".secret.csv"), "no").unwrap();
    std::fs::write(dir.join("notes.txt"), "no").unwrap();
    let outside =
        std::env::temp_dir().join(format!("anofox_edit_1504_out_{}.csv", std::process::id()));
    std::fs::write(&outside, "no").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, dir.join("data/link.csv")).unwrap();
        // a link planted where an older version put its temporary file, and
        // a bibliography that links out: neither is followed
        std::os::unix::fs::symlink(&outside, dir.join(".report.md.anofox-edit")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("refs.bib")).unwrap();
    }

    let s = start(&dir);
    let host = format!("127.0.0.1:{}", s.port);

    // without the cookie, or from another host: refused
    let (st, _, _) = http(s.port, "GET", "/api/edit/file", &host, "", "");
    assert!(st == 401 || st == 403, "no token: {st}");
    let (st, _, _) = http(
        s.port,
        "GET",
        "/api/edit/file",
        "evil.example",
        &format!("Cookie: {}\r\n", s.cookie),
        "",
    );
    assert!(st == 400 || st == 403 || st == 421, "another host: {st}");

    // the file, and its version
    let (st, _, body) = s.get("/api/edit/file");
    assert_eq!(st, 200, "{body}");
    let f = json(&body);
    assert_eq!(f["name"], "report.md");
    assert!(f["text"].as_str().unwrap().contains("One."));
    let v1 = f["version"].as_str().unwrap().to_string();

    // the page is told it edits a file
    let (st, _, page) = s.get("/");
    assert_eq!(st, 200);
    assert!(
        page.contains("window.__anofoxEdit={\"file\":\"report.md\"}"),
        "the page learns the file"
    );

    // saving on a stale base: 409 and the file's text; on the right one: saved
    let (st, _, body) = s.put(
        "/api/edit/file",
        &serde_json::json!({"text": "x", "base": "stale"}).to_string(),
    );
    assert_eq!(st, 409, "{body}");
    assert!(json(&body)["text"].as_str().unwrap().contains("One."));
    let new = "---\ntitle: T\n---\n# A\nTwo.\n";
    let (st, _, body) = s.put(
        "/api/edit/file",
        &serde_json::json!({"text": new, "base": v1}).to_string(),
    );
    assert_eq!(st, 200, "{body}");
    let v2 = json(&body)["version"].as_str().unwrap().to_string();
    assert_ne!(v1, v2);
    assert_eq!(std::fs::read_to_string(dir.join("report.md")).unwrap(), new);
    // the save went through a new file of its own, not the planted link
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "no");
    assert!(!std::fs::symlink_metadata(dir.join("report.md"))
        .unwrap()
        .file_type()
        .is_symlink());
    // a bibliography linking out of the folder is not read
    #[cfg(unix)]
    {
        let host = format!("127.0.0.1:{}", s.port);
        let (st, _, body) = http(
            s.port,
            "POST",
            "/api/edit/compile",
            &host,
            &format!(
                "Cookie: {}\r\nOrigin: http://{host}\r\nContent-Type: application/json\r\n",
                s.cookie
            ),
            &serde_json::json!({"md": "---\ntitle: T\nbibliography: refs.bib\n---\n# A\n"})
                .to_string(),
        );
        assert_eq!(st, 200, "{body}");
        assert!(
            body.contains("report/bibliography: refs.bib could not be read"),
            "{body}"
        );
    }
    // a PUT from another origin: refused
    let (st, _, _) = http(
        s.port,
        "PUT",
        "/api/edit/file",
        &host,
        &format!("Cookie: {}\r\nOrigin: http://evil.example\r\n", s.cookie),
        &serde_json::json!({"text": "x", "base": v2}).to_string(),
    );
    assert!(st == 400 || st == 403, "another origin: {st}");
    assert_eq!(std::fs::read_to_string(dir.join("report.md")).unwrap(), new);

    // a change on disk (an AI CLI, an editor) wakes the watch
    let writer = {
        let f = dir.join("report.md");
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            std::fs::write(f, "---\ntitle: T\n---\n# A\nThree.\n").unwrap();
        })
    };
    let (st, _, body) = s.get(&format!("/api/edit/wait?since={v2}"));
    writer.join().unwrap();
    assert_eq!(st, 200);
    assert_ne!(json(&body)["version"].as_str().unwrap(), v2, "{body}");
    assert!(json(&s.get("/api/edit/file").2)["text"]
        .as_str()
        .unwrap()
        .contains("Three."));

    // the folder, read-only: its data — not the report, a dot-file, another
    // type, a way out of it
    let (st, head, body) = s.get("/data/sales.csv");
    assert_eq!((st, body.as_str()), (200, "region,n\nEU,1\n"), "{head}");
    for p in [
        "/report.md",
        "/.secret.csv",
        "/notes.txt",
        "/data/../.secret.csv",
        "/data/%2e%2e/report.md",
        "/data//sales.csv",
    ] {
        assert_eq!(s.get(p).0, 404, "{p}");
    }
    #[cfg(unix)]
    assert_eq!(s.get("/data/link.csv").0, 404, "a link out of the folder");
    // nothing but the report was written
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    #[cfg(unix)]
    assert_eq!(
        names,
        [
            ".report.md.anofox-edit",
            ".secret.csv",
            "data",
            "notes.txt",
            "refs.bib",
            "report.md"
        ]
    );

    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&outside);
}
