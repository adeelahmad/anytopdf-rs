//! `--volume-pages` splits a large output into numbered PDFs.

#[path = "common/output.rs"]
mod output;
#[path = "common/pdf.rs"]
mod pdf;
use output::stderr;
use pdf::page_count;
use std::{fs, path::Path, process::Command};

fn convert(dir: &Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_anytopdf"))
        .current_dir(dir)
        .arg("--no-plugins")
        .env("PATH", "")
        .env("ANYTOPDF_DATA_DIR", dir.join("data"))
        .args([
            "convert",
            "in",
            "--ocr",
            "off",
            "--no-provenance-page",
            "-o",
            "out.pdf",
        ])
        .args(extra)
        .output()
        .unwrap()
}

fn notes(n: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("in")).unwrap();
    for i in 0..n {
        fs::write(dir.path().join(format!("in/{i}.txt")), format!("note {i}")).unwrap();
    }
    dir
}

#[test]
fn volume_pages_writes_numbered_volumes_that_cover_every_file() {
    let dir = notes(5);
    let out = convert(dir.path(), &["--volume-pages", "2", "--json"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let outputs: Vec<&str> = json["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["path"].as_str().unwrap())
        .collect();
    assert_eq!(outputs, ["out-001.pdf", "out-002.pdf", "out-003.pdf"]);
    let pages: Vec<u64> = outputs
        .iter()
        .map(|p| page_count(&fs::read(dir.path().join(p)).unwrap()))
        .collect();
    assert_eq!(pages, [2, 2, 1]);
    assert_eq!(json["summary"]["converted"].as_array().unwrap().len(), 5);
    assert!(!dir.path().join("out.pdf").exists());
}

#[test]
fn a_folder_that_fits_stays_one_pdf() {
    let dir = notes(2);
    let out = convert(dir.path(), &["--volume-pages", "10"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(dir.path().join("out.pdf").is_file());
    assert!(!dir.path().join("out-001.pdf").exists());
}

#[test]
fn zero_pages_is_a_usage_error() {
    let dir = notes(1);
    let out = convert(dir.path(), &["--volume-pages", "0"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}
