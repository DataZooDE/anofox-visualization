//! #1607: the slides skill's example decks are clean — `--check --strict`
//! and the PowerPoint layout have nothing to say — so an agent that starts
//! from one starts from green; and the skill names codes that exist.
#![cfg(feature = "pdf")]
mod common;

use std::path::PathBuf;
use std::process::Command;

fn skill() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("plugins/anofox-visualization/skills/anofox-visualization-slides")
}

#[test]
fn example_decks_are_clean() {
    if Command::new("duckdb").arg("-v").output().is_err() {
        common::skip_without("duckdb", "example_decks_are_clean");
        return;
    }
    let text = std::fs::read_to_string(skill().join("SKILL.md")).unwrap();
    let out = std::env::temp_dir().join(format!("anofox-1607-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let mut n = 0;
    for f in std::fs::read_dir(skill().join("decks")).unwrap() {
        let f = f.unwrap().path();
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        assert!(text.contains(&format!("`{name}`")), "SKILL.md names {name}");
        let run = |args: &[&std::ffi::OsStr]| {
            let o = Command::new(env!("CARGO_BIN_EXE_dashboard"))
                .env("DATAZOO_DISABLE_TELEMETRY", "1")
                .args(args)
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&o.stdout).into_owned();
            assert!(o.status.success(), "{name}: {said}");
            said
        };
        let said = run(&["--check".as_ref(), "--strict".as_ref(), f.as_os_str()]);
        assert!(
            said.contains("clean") || said.contains("0 error(s), 0 warning(s)"),
            "{name}: {said}"
        );
        let pptx = out.join("deck.pptx");
        let said = run(&[f.as_os_str(), pptx.as_os_str(), "--layout".as_ref()]);
        assert!(said.contains("no layout warnings"), "{name}: {said}");
        n += 1;
    }
    assert_eq!(n, 3);
    std::fs::remove_dir_all(&out).ok();
}

/// The codes the skill explains are codes the tool can print.
#[test]
fn the_skill_names_real_codes() {
    let text = std::fs::read_to_string(skill().join("SKILL.md")).unwrap();
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let code: String = [
        "report_pptx.rs",
        "report_pdf.rs",
        "report.rs",
        "lint.rs",
        "shapes.rs",
        "cli/dashboard.rs",
    ]
    .iter()
    .map(|f| std::fs::read_to_string(src.join(f)).unwrap())
    .collect();
    let mut n = 0;
    for c in text.split('`').filter(|c| {
        ["slide/", "text/", "box/", "report/"]
            .iter()
            .any(|p| c.starts_with(p))
    }) {
        assert!(code.contains(c), "{c} is no code of ours");
        n += 1;
    }
    assert!(n >= 9, "{n}");
}
