//! Directory inputs: sort order, folder sections, table of contents, depth limit and
//! one PDF per top-level folder.
use anytopdf_pdf::read_embedded_files;

#[path = "common/output.rs"]
mod output;
use output::stderr;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anytopdf"))
        .arg("--no-config")
        .arg("--no-plugins")
        .env("PATH", "")
        .env_remove("SOURCE_DATE_EPOCH")
        .current_dir(cwd)
        .arg("convert")
        .args(["--ocr", "off"])
        .args(args)
        .output()
        .unwrap()
}

fn manifest(pdf: &Path) -> Value {
    let files = read_embedded_files(&fs::read(pdf).unwrap()).unwrap();
    let file = files
        .iter()
        .find(|f| f.name == "anytopdf-manifest.json")
        .expect("manifest");
    serde_json::from_slice(&file.bytes).unwrap()
}

/// Source file names in manifest order.
fn names(pdf: &Path) -> Vec<String> {
    manifest(pdf)["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            s["name"]
                .as_str()
                .unwrap()
                .rsplit(['/', '\\'])
                .next()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// docs/{10.txt, 2.txt, z.txt, alice/notes.txt, alice/old/deep.txt, bob/b.txt}
fn tree() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let docs = dir.join("docs");
    fs::create_dir_all(docs.join("alice/old")).unwrap();
    fs::create_dir_all(docs.join("bob")).unwrap();
    for f in [
        "10.txt",
        "2.txt",
        "z.txt",
        "alice/notes.txt",
        "alice/old/deep.txt",
        "bob/b.txt",
    ] {
        fs::write(docs.join(f), format!("text of {f}\n")).unwrap();
    }
    (tmp, dir)
}

#[test]
fn name_sort_and_toc_section_folders() {
    let (_guard, dir) = tree();
    let out = run(&dir, &["docs", "--sort", "name", "--toc", "-o", "all.pdf"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let pdf = dir.join("all.pdf");
    assert_eq!(
        names(&pdf),
        ["2.txt", "10.txt", "z.txt", "notes.txt", "deep.txt", "b.txt"]
    );
    let m = manifest(&pdf);
    let folders: Vec<Option<&str>> = m["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["metadata"]["outline.folders"].as_str())
        .collect();
    assert_eq!(
        folders,
        [
            None,
            None,
            None,
            Some("alice"),
            Some("alice\nold"),
            Some("bob")
        ]
    );
    // The contents page comes first, so the first file starts on page 2.
    let first_page = m["units"][0]["pages"]["first"].as_u64();
    assert_eq!(first_page, Some(2), "{}", m["units"][0]);
}

#[test]
fn reverse_sort_and_max_depth() {
    let (_guard, dir) = tree();
    let out = run(
        &dir,
        &[
            "docs",
            "--sort",
            "name",
            "--sort-reverse",
            "--max-depth",
            "1",
            "-o",
            "top.pdf",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(names(&dir.join("top.pdf")), ["z.txt", "10.txt", "2.txt"]);
}

#[test]
fn split_top_dirs_writes_one_pdf_per_top_level_folder() {
    let (_guard, dir) = tree();
    let out = run(
        &dir,
        &[
            "docs",
            "--split-top-dirs",
            "--sort",
            "name",
            "--output-dir",
            "out",
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let out_dir = dir.join("out");
    let mut pdfs: Vec<String> = fs::read_dir(&out_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    pdfs.sort();
    assert_eq!(pdfs, ["alice.pdf", "bob.pdf", "docs.pdf"]);
    assert_eq!(
        names(&out_dir.join("docs.pdf")),
        ["2.txt", "10.txt", "z.txt"]
    );
    assert_eq!(names(&out_dir.join("alice.pdf")), ["notes.txt", "deep.txt"]);
    // Inside alice.pdf, sections start below the top-level folder.
    let m = manifest(&out_dir.join("alice.pdf"));
    assert!(m["sources"][0]["metadata"].get("outline.folders").is_none());
    assert_eq!(m["sources"][1]["metadata"]["outline.folders"], "old");
}
