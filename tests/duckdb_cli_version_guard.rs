//! #352, #1408: when the `duckdb` CLI on PATH is a major version this build
//! isn't tested with, `dashboard`/`serve` warn on stderr; the pin
//! (`.duckdb-version`) and the other supported release run without a warning.
//!
//! Exercised through `dashboard --describe`, the simplest subcommand that
//! spawns a `duckdb` child: a fake script on PATH stands in for the CLI, so
//! the test doesn't depend on which DuckDB happens to be installed locally.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let d = std::env::temp_dir().join(format!(
            "anofox_352_version_guard_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes an executable `duckdb` shim into `dir` that ignores its arguments
/// and always prints `version_line` to stdout, exit 0 -- enough to answer
/// both the `--version` probe and the real `-c SUMMARIZE ...` call that
/// follows it.
fn fake_duckdb(dir: &Path, version_line: &str) -> PathBuf {
    let path = dir.join("duckdb");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(f, "#!/bin/sh\necho '{version_line}'").unwrap();
    f.set_permissions(std::fs::Permissions::from_mode(0o755))
        .unwrap();
    path
}

fn run_describe_with_fake_cli(version_line: &str, tag: &str) -> std::process::Output {
    let scratch = Scratch::new(tag);
    fake_duckdb(&scratch.0, version_line);
    let path = format!(
        "{}:{}",
        scratch.0.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(env!("CARGO_BIN_EXE_dashboard"))
        .args(["--describe", "range(3)"])
        .env("PATH", path)
        .output()
        .expect("run dashboard --describe")
}

#[test]
fn warns_on_an_untested_duckdb_major_version() {
    let out = run_describe_with_fake_cli("v3.0.0 (Some Duck) 0123456789", "untested");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("major version 3") && stderr.contains("v2.0.1 and v1.5.6"),
        "expected a warning naming the tested versions, got: {stderr}"
    );
}

#[test]
fn no_warning_on_either_supported_version() {
    for (line, tag) in [
        ("v2.0.1 (Cyanoptera) 0123456789", "pin"),
        ("v1.5.6 d8cdaa33fd", "also"),
    ] {
        let out = run_describe_with_fake_cli(line, tag);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !stderr.contains("major version"),
            "unexpected version warning on {line}: {stderr}"
        );
    }
}
