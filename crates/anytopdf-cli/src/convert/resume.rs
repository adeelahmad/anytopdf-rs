//! Where a conversion keeps its run folder so an interrupted run can be
//! continued, and the free-space check made before it starts.

use crate::cli::ConvertArgs;
use crate::diskspace;
use crate::exit::{CliError, ExitClass, fail};
use anytopdf_core::{Checkpoint, Diagnostic, DiagnosticCode, RuntimePluginPolicy, sha256_hex};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// Run folders untouched for this long belong to runs nobody continued.
const STALE: Duration = Duration::from_secs(14 * 24 * 3600);

/// Folder holding run folders: `--work-dir`, else `<data dir>/runs`.
pub(super) fn runs_root(args: &ConvertArgs) -> Option<PathBuf> {
    args.work_dir
        .clone()
        .or_else(|| anytopdf_core::user_data_dir().map(|d| d.join("runs")))
}

/// Opens the run folder for this exact command, or `None` to use a throwaway
/// workspace (with `--no-resume`, without a data folder, or while another
/// process runs the same command).
pub(super) fn open(args: &ConvertArgs, policy: &RuntimePluginPolicy) -> Option<Checkpoint> {
    if args.no_resume {
        return None;
    }
    let root = runs_root(args)?;
    prune(&root);
    Checkpoint::open(&root.join(fingerprint(args, policy))).ok()
}

/// Identifies a command by everything that changes its output; flags that only
/// change what is printed are left out, so `--quiet` reruns still resume.
fn fingerprint(args: &ConvertArgs, policy: &RuntimePluginPolicy) -> String {
    let mut text = format!(
        "{}\n{:?}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::current_dir().unwrap_or_default()
    );
    let args = format!("{args:?}");
    text.push_str(&neutral(&args));
    text.push('\n');
    text.push_str(&format!("{policy:?}\n"));
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("ANYTOPDF_") && k != "ANYTOPDF_PROGRESS")
        .collect();
    env.sort();
    for (k, v) in env {
        text.push_str(&format!("{k}={v}\n"));
    }
    sha256_hex(text.as_bytes())[..16].to_string()
}

/// Debug text of the args with output-only flags reset.
fn neutral(debug: &str) -> String {
    let mut out = debug.to_string();
    for flag in ["quiet", "events", "json", "overwrite", "no_space_check"] {
        out = out.replace(&format!(" {flag}: true"), &format!(" {flag}: false"));
    }
    out
}

/// The notice that an interrupted run's finished work was reused, if any was.
pub(super) fn reused_notice(cp: &Checkpoint) -> Option<Diagnostic> {
    let reused = cp.reused();
    (reused.imports > 0 || reused.units > 0).then(|| {
        Diagnostic::new(
            DiagnosticCode::ResumeReused,
            format!(
                "continued an interrupted run: reused {} files and {} page steps already done \
                 (--no-resume starts over)",
                reused.imports, reused.units
            ),
        )
    })
}

/// Whether a failed run's saved work is kept for a rerun of the same command:
/// after a stop for disk space, a rendering failure or an unexpected error the
/// same command can succeed later, while a usage, strict, fail-fast or provider
/// stop needs a different command, which could not reuse the work anyway.
/// (A crash or Ctrl-C never gets here, so its work is always kept.)
pub(super) fn worth_keeping(error: &CliError) -> bool {
    matches!(error.class, ExitClass::Internal | ExitClass::Render)
        || error
            .error
            .chain()
            .any(|c| c.is::<anytopdf_core::PipelineStopped>())
}

/// Deletes run folders nobody has touched for [`STALE`] and nobody holds.
fn prune(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let lock = entry.path().join("lock");
        let old = fs::metadata(&lock)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE);
        if !old {
            continue;
        }
        let free = fs::File::open(&lock).is_ok_and(|f| f.try_lock().is_ok());
        if free {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Fails before any work when the disk holding `workspace` clearly lacks room
/// for the page images and output of `inputs`.
pub(super) fn check_space(inputs: &[PathBuf], workspace: &Path) -> Result<(), CliError> {
    let Some(free) = diskspace::available(workspace) else {
        return Ok(());
    };
    let sized: Vec<(&Path, u64)> = inputs
        .iter()
        .map(|p| (p.as_path(), fs::metadata(p).map_or(0, |m| m.len())))
        .collect();
    shortfall(diskspace::estimate(&sized), free)
}

fn shortfall(needed: u64, free: u64) -> Result<(), CliError> {
    if free >= needed {
        return Ok(());
    }
    Err(fail(
        ExitClass::Input,
        format!(
            "not enough free disk space: this conversion needs about {} for page images \
             and output, but only {} is free. Free up space, pass --work-dir on a bigger \
             disk, or pass --no-space-check to try anyway",
            diskspace::human(needed),
            diskspace::human(free)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn args(extra: &[&str]) -> ConvertArgs {
        let mut argv = vec!["anytopdf", "convert", "a.txt"];
        argv.extend_from_slice(extra);
        match Cli::try_parse_from(argv).unwrap().command {
            crate::cli::Commands::Convert(args) => *args,
            _ => unreachable!(),
        }
    }

    fn policy() -> RuntimePluginPolicy {
        RuntimePluginPolicy::default()
    }

    #[test]
    fn output_only_flags_keep_the_fingerprint_and_real_options_change_it() {
        let base = fingerprint(&args(&[]), &policy());
        assert_eq!(base, fingerprint(&args(&["--quiet", "--json"]), &policy()));
        assert_eq!(
            base,
            fingerprint(&args(&["--events", "--overwrite"]), &policy())
        );
        assert_ne!(base, fingerprint(&args(&["--renderer", "pdf"]), &policy()));
        assert_ne!(base, fingerprint(&args(&["-o", "x.pdf"]), &policy()));
    }

    #[test]
    fn no_resume_and_work_dir_choose_the_run_folder() {
        assert!(open(&args(&["--no-resume"]), &policy()).is_none());
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().display().to_string();
        let a = args(&["--work-dir", &work]);
        let cp = open(&a, &policy()).unwrap();
        assert!(cp.dir().starts_with(dir.path().canonicalize().unwrap()));
        // The same command in a second process cannot share it.
        assert!(open(&a, &policy()).is_none());
    }

    #[test]
    fn only_failures_the_same_command_can_get_past_keep_their_work() {
        let err = |class| CliError {
            class,
            error: anyhow::anyhow!("x"),
        };
        assert!(worth_keeping(&err(ExitClass::Internal)));
        assert!(worth_keeping(&err(ExitClass::Render)));
        for class in [
            ExitClass::Usage,
            ExitClass::Strict,
            ExitClass::FailFast,
            ExitClass::Provider,
            ExitClass::Input,
        ] {
            assert!(!worth_keeping(&err(class)), "{class:?}");
        }
        let stopped = CliError {
            class: ExitClass::Input,
            error: anyhow::Error::new(anytopdf_core::PipelineStopped("disk".into()))
                .context("ingest"),
        };
        assert!(worth_keeping(&stopped));
    }

    #[test]
    fn prune_removes_only_stale_unheld_run_folders() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("stale");
        let fresh = root.path().join("fresh");
        drop(Checkpoint::open(&stale).unwrap());
        drop(Checkpoint::open(&fresh).unwrap());
        let long_ago = SystemTime::now() - STALE - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(stale.join("lock"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        prune(root.path());
        assert!(!stale.exists());
        assert!(fresh.exists());
    }

    #[test]
    fn space_check_passes_small_inputs_and_explains_a_shortfall() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("a.txt");
        fs::write(&small, b"hi").unwrap();
        check_space(std::slice::from_ref(&small), dir.path()).unwrap();
        shortfall(10, 10).unwrap();
        let err = shortfall(3_000_000_000, 1_200_000_000).unwrap_err();
        assert_eq!(err.class, ExitClass::Input);
        let text = format!("{:#}", err.error);
        assert!(text.contains("not enough free disk space"), "{text}");
        assert!(text.contains("about 3.0 GB"), "{text}");
        assert!(text.contains("only 1.2 GB is free"), "{text}");
        assert!(text.contains("--no-space-check"), "{text}");
    }
}
