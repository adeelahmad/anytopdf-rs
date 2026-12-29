//! Notices that repeat per input are shown once, and `--quiet` hides them.

#[path = "common/output.rs"]
mod output;
use output::stderr;
use std::{fs, process::Command};

fn run(extra: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..3 {
        fs::write(dir.path().join(format!("n{i}.txt")), format!("note {i}")).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_anytopdf"))
        .current_dir(dir.path())
        .arg("--no-plugins")
        .env("PATH", "")
        .env("ANYTOPDF_DATA_DIR", dir.path().join("data"))
        .args(["convert", ".", "--ocr", "off", "-o", "out.pdf"])
        .args(extra)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    stderr(&out)
}

#[test]
fn a_missing_provider_is_reported_once_per_run() {
    let text = run(&[]);
    assert_eq!(text.matches("exiftool unavailable").count(), 1, "{text}");
}

#[test]
fn quiet_hides_informational_notices() {
    let text = run(&["--quiet"]);
    assert!(!text.contains("INFO"), "{text}");
}
