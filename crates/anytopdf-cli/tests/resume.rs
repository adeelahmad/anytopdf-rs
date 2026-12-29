//! Interrupted conversions keep their finished work and continue on rerun.

#[path = "common/output.rs"]
mod output;
use output::stderr;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn convert(cwd: &Path, data: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anytopdf"))
        .current_dir(cwd)
        .arg("--no-plugins")
        .env("PATH", "")
        .env("ANYTOPDF_DATA_DIR", data)
        .env_remove("SOURCE_DATE_EPOCH")
        .args(["convert", "in", "--ocr", "off", "-o", "out/doc.pdf"])
        .args(extra)
        .output()
        .unwrap()
}

fn run_folders(data: &Path) -> Vec<PathBuf> {
    fs::read_dir(data.join("runs"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// A folder of notes, with a plain file where the output folder should be so
/// the run fails only when it publishes, after all the work is done.
fn blocked(notes: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in");
    fs::create_dir(&input).unwrap();
    for i in 0..notes {
        fs::write(input.join(format!("note{i}.txt")), format!("note {i}")).unwrap();
    }
    fs::write(dir.path().join("out"), "not a folder").unwrap();
    dir
}

#[test]
fn a_failed_run_keeps_its_work_and_the_same_command_continues_it() {
    let dir = blocked(3);
    let data = dir.path().join("data");
    let first = convert(dir.path(), &data, &[]);
    assert!(!first.status.success(), "{}", stderr(&first));
    assert!(
        stderr(&first).contains("Progress is saved: run the same command again"),
        "{}",
        stderr(&first)
    );
    assert_eq!(run_folders(&data).len(), 1, "work is kept after a failure");

    fs::remove_file(dir.path().join("out")).unwrap();
    let second = convert(dir.path(), &data, &["--json"]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert!(dir.path().join("out/doc.pdf").is_file());
    let json: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    let reused = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "resume.reused")
        .unwrap_or_else(|| panic!("{json:#}"));
    assert_eq!(reused["severity"], "info");
    let message = reused["message"].as_str().unwrap();
    assert!(message.contains("reused 3 files"), "{message}");
    assert!(
        run_folders(&data).is_empty(),
        "saved work is deleted on success"
    );
}

#[test]
fn a_changed_input_is_read_again() {
    let dir = blocked(2);
    let data = dir.path().join("data");
    assert!(!convert(dir.path(), &data, &[]).status.success());
    fs::write(
        dir.path().join("in/note1.txt"),
        "edited since the first run",
    )
    .unwrap();
    fs::remove_file(dir.path().join("out")).unwrap();
    let second = convert(dir.path(), &data, &["--json"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let text = String::from_utf8_lossy(&second.stdout);
    assert!(text.contains("reused 1 files"), "{text}");
}

#[test]
fn failures_a_rerun_cannot_get_past_leave_nothing_behind() {
    let dir = blocked(1);
    let data = dir.path().join("data");
    fs::remove_file(dir.path().join("out")).unwrap();
    fs::write(dir.path().join("in/blob.bin"), [0u8, 200, 1, 2]).unwrap();
    let out = convert(dir.path(), &data, &["--strict"]);
    assert!(!out.status.success());
    assert!(!stderr(&out).contains("Progress is saved"));
    assert!(run_folders(&data).is_empty());
}

#[test]
fn no_resume_leaves_nothing_behind() {
    let dir = blocked(1);
    let data = dir.path().join("data");
    let out = convert(dir.path(), &data, &["--no-resume"]);
    assert!(!out.status.success());
    assert!(!stderr(&out).contains("Progress is saved"));
    assert!(run_folders(&data).is_empty());
}

#[test]
fn work_dir_holds_the_run_folder() {
    let dir = blocked(1);
    let data = dir.path().join("data");
    let out = convert(dir.path(), &data, &["--work-dir", "big-disk"]);
    assert!(!out.status.success());
    assert!(run_folders(&data).is_empty());
    assert_eq!(
        fs::read_dir(dir.path().join("big-disk")).unwrap().count(),
        1
    );
}
