//! Resumable runs.
//!
//! A [`Checkpoint`] is a run folder that outlives the process: it holds the job
//! workspace (page images, extracted members, frames) and two append-only logs,
//! one record per finished import and one per finished unit enrichment. A run
//! that stops part way (crash, Ctrl-C, full disk) leaves both behind, and the
//! next run with the same folder reuses every recorded result instead of doing
//! the work again. Each record is one JSON line written with a single call, so
//! a record cut short by a crash is simply ignored when the folder is reopened.

use crate::{SourceRecord, Unit, sha256_hex};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const IMPORTS: &str = "imports.jsonl";
const UNITS: &str = "units.jsonl";
const LOCK: &str = "lock";
const WORKSPACE: &str = "workspace";

/// Importers whose results are never reused: their import records side state
/// that a later graph enricher reads (chat attachments that dedupe other inputs).
const UNCACHEABLE_IMPORTERS: &[&str] = &["chat"];

#[derive(Serialize, Deserialize)]
struct ImportRecord {
    key: String,
    source: SourceRecord,
    units: Vec<Unit>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct UnitRecord {
    key: String,
    unit: Unit,
    #[serde(default)]
    warnings: Vec<String>,
}

/// One finished import read back from a checkpoint.
pub struct CachedImport {
    pub source: SourceRecord,
    pub units: Vec<Unit>,
    pub warnings: Vec<String>,
}

/// What a reopened checkpoint has reused so far.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ResumeStats {
    pub imports: usize,
    pub units: usize,
}

pub struct Checkpoint {
    dir: PathBuf,
    workspace: PathBuf,
    imports: HashMap<String, ImportRecord>,
    units: HashMap<String, UnitRecord>,
    import_log: File,
    unit_log: File,
    saved: usize,
    reused: ResumeStats,
    _lock: File,
}

/// Why [`Checkpoint::open`] did not open a folder.
#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error("another anytopdf run is using {0}")]
    Busy(PathBuf),
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

impl Checkpoint {
    /// Opens (or creates) the run folder `dir` and loads its records. Only one
    /// process may hold a folder; a second one gets [`CheckpointError::Busy`].
    pub fn open(dir: &Path) -> Result<Self, CheckpointError> {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK))
            .with_context(|| format!("open {}", dir.join(LOCK).display()))?;
        // A lock just released can still be held for a moment by a child process
        // forked (before it execs) while the lock was open, so retry briefly.
        let mut attempts = 0;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if attempts < 20 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(CheckpointError::Busy(dir.into()));
                }
                Err(fs::TryLockError::Error(e)) => {
                    return Err(anyhow::Error::new(e).context("lock run folder").into());
                }
            }
        }
        // Touch the lock so age-based pruning sees this folder as in use.
        let _ = lock.set_modified(std::time::SystemTime::now());
        let dir = dir
            .canonicalize()
            .with_context(|| format!("resolve {}", dir.display()))?;
        let workspace = dir.join(WORKSPACE);
        fs::create_dir_all(&workspace)
            .with_context(|| format!("create {}", workspace.display()))?;
        let (import_log, imports) = open_log::<ImportRecord>(&dir.join(IMPORTS), |r| &r.key)?;
        let (unit_log, units) = open_log::<UnitRecord>(&dir.join(UNITS), |r| &r.key)?;
        Ok(Self {
            dir,
            workspace,
            imports,
            units,
            import_log,
            unit_log,
            saved: 0,
            reused: ResumeStats::default(),
            _lock: lock,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The job workspace inside the run folder.
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Records loaded from an earlier run plus records written by this one.
    pub fn records(&self) -> usize {
        self.imports.len() + self.units.len()
    }

    /// Records written by this run.
    pub fn saved(&self) -> usize {
        self.saved
    }

    pub fn reused(&self) -> ResumeStats {
        self.reused
    }

    /// Identifies an input file as it is now: a changed file gets a new key.
    pub fn import_key(path: &Path) -> Option<String> {
        let meta = fs::metadata(path).ok()?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        Some(sha256_hex(
            format!("{}\0{}\0{modified}", path.display(), meta.len()).as_bytes(),
        ))
    }

    /// Takes a recorded import, if every workspace file it points at still exists.
    pub fn take_import(&mut self, key: &str) -> Option<CachedImport> {
        let record = self.imports.get(key)?;
        if !record.units.iter().all(|u| self.files_present(u)) {
            return None;
        }
        self.reused.imports += 1;
        Some(CachedImport {
            source: record.source.clone(),
            units: record.units.clone(),
            warnings: record.warnings.clone(),
        })
    }

    pub fn save_import(
        &mut self,
        key: &str,
        importer: &str,
        source: &SourceRecord,
        units: &[Unit],
        warnings: &[String],
    ) -> Result<()> {
        if UNCACHEABLE_IMPORTERS.contains(&importer) {
            return Ok(());
        }
        let record = ImportRecord {
            key: key.into(),
            source: source.clone(),
            units: units.to_vec(),
            warnings: warnings.to_vec(),
        };
        append(&mut self.import_log, &record)?;
        self.imports.insert(key.into(), record);
        self.saved += 1;
        Ok(())
    }

    /// Identifies `unit` as `enricher` is about to see it.
    pub fn unit_key(enricher: &str, unit: &Unit) -> String {
        let mut bytes = enricher.as_bytes().to_vec();
        bytes.push(0);
        bytes.extend(serde_json::to_vec(unit).unwrap_or_default());
        sha256_hex(&bytes)
    }

    /// Takes a recorded enrichment of the unit identified by `key`.
    pub fn take_unit(&mut self, key: &str, unit: &Unit) -> Option<(Unit, Vec<String>)> {
        let record = self.units.get(key)?;
        if record.unit.id != unit.id
            || record.unit.source_id != unit.source_id
            || !self.files_present(&record.unit)
        {
            return None;
        }
        self.reused.units += 1;
        Some((record.unit.clone(), record.warnings.clone()))
    }

    pub fn save_unit(&mut self, key: &str, unit: &Unit, warnings: &[String]) -> Result<()> {
        let record = UnitRecord {
            key: key.into(),
            unit: unit.clone(),
            warnings: warnings.to_vec(),
        };
        append(&mut self.unit_log, &record)?;
        self.units.insert(key.into(), record);
        self.saved += 1;
        Ok(())
    }

    fn files_present(&self, unit: &Unit) -> bool {
        unit.visual_path.as_deref().is_none_or(Path::is_file)
    }

    /// Deletes the run folder once its output has been published.
    pub fn remove(self) -> Result<()> {
        let dir = self.dir.clone();
        drop(self);
        fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()))
    }
}

fn append<T: Serialize>(log: &mut File, record: &T) -> Result<()> {
    let mut line = serde_json::to_vec(record)?;
    line.push(b'\n');
    log.write_all(&line).context("write checkpoint record")
}

/// Opens an append-only log, keeping every complete record and cutting off a
/// record left half-written by a crash.
fn open_log<T: for<'de> Deserialize<'de>>(
    path: &Path,
    key: impl Fn(&T) -> &String,
) -> Result<(File, HashMap<String, T>)> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    let complete = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let mut records = HashMap::new();
    for line in bytes[..complete].split(|b| *b == b'\n') {
        if let Ok(record) = serde_json::from_slice::<T>(line) {
            records.insert(key(&record).clone(), record);
        }
    }
    if complete < bytes.len() {
        file.set_len(complete as u64)
            .with_context(|| format!("trim {}", path.display()))?;
    }
    file.seek(SeekFrom::End(0))?;
    Ok((file, records))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UnitKind;

    fn unit(source: &SourceRecord, text: &str) -> Unit {
        let mut unit = Unit::text(source.id, text.into());
        unit.metadata.insert("k".into(), "v".into());
        unit
    }

    #[test]
    fn records_survive_reopen_and_a_torn_last_line_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let source = SourceRecord::new(dir.path().join("a.txt"));
        let first = unit(&source, "hello");
        {
            let mut cp = Checkpoint::open(&run).unwrap();
            cp.save_import("k1", "text", &source, std::slice::from_ref(&first), &[])
                .unwrap();
            let key = Checkpoint::unit_key("ocr", &first);
            cp.save_unit(&key, &first, &["w".into()]).unwrap();
            assert_eq!(cp.saved(), 2);
        }
        // A crash mid-write leaves a partial record behind.
        let mut log = OpenOptions::new()
            .append(true)
            .open(run.join(IMPORTS))
            .unwrap();
        log.write_all(br#"{"key":"k2","sour"#).unwrap();
        drop(log);

        let mut cp = Checkpoint::open(&run).unwrap();
        assert_eq!(cp.records(), 2);
        let cached = cp.take_import("k1").unwrap();
        assert_eq!(cached.source.id, source.id);
        assert_eq!(cached.units[0].id, first.id);
        assert!(cp.take_import("k2").is_none());
        let key = Checkpoint::unit_key("ocr", &first);
        let (back, warnings) = cp.take_unit(&key, &first).unwrap();
        assert_eq!(back.visible_text.as_deref(), Some("hello"));
        assert_eq!(warnings, ["w"]);
        assert_eq!(
            cp.reused(),
            ResumeStats {
                imports: 1,
                units: 1
            }
        );
        // New records append cleanly after the trimmed tail.
        cp.save_import("k3", "text", &source, &[], &[]).unwrap();
        drop(cp);
        let cp = Checkpoint::open(&run).unwrap();
        assert_eq!(cp.records(), 3);
        cp.remove().unwrap();
        assert!(!run.exists());
    }

    #[test]
    fn missing_workspace_files_invalidate_a_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut cp = Checkpoint::open(&dir.path().join("run")).unwrap();
        let source = SourceRecord::new(dir.path().join("a.png"));
        let image = cp.workspace().join("image.png");
        fs::write(&image, b"png").unwrap();
        let visual = Unit::visual(source.id, image.clone());
        cp.save_import("k", "image", &source, std::slice::from_ref(&visual), &[])
            .unwrap();
        assert!(cp.take_import("k").is_some());
        fs::remove_file(&image).unwrap();
        assert!(cp.take_import("k").is_none());
        assert_eq!(visual.kind, UnitKind::Visual);
    }

    #[test]
    fn a_changed_unit_or_enricher_misses() {
        let dir = tempfile::tempdir().unwrap();
        let mut cp = Checkpoint::open(&dir.path().join("run")).unwrap();
        let source = SourceRecord::new(dir.path().join("a.txt"));
        let before = unit(&source, "x");
        let key = Checkpoint::unit_key("ocr", &before);
        cp.save_unit(&key, &before, &[]).unwrap();
        assert_ne!(key, Checkpoint::unit_key("objects", &before));
        let mut edited = before.clone();
        edited.visible_text = Some("y".into());
        assert_ne!(key, Checkpoint::unit_key("ocr", &edited));
        let other = unit(&source, "x");
        assert!(cp.take_unit(&key, &other).is_none(), "different unit id");
    }

    #[test]
    fn chat_imports_are_not_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let mut cp = Checkpoint::open(&dir.path().join("run")).unwrap();
        let source = SourceRecord::new(dir.path().join("chat.txt"));
        cp.save_import("k", "chat", &source, &[], &[]).unwrap();
        assert_eq!(cp.records(), 0);
    }

    #[test]
    fn a_second_process_cannot_share_a_run_folder() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let _held = Checkpoint::open(&run).unwrap();
        assert!(matches!(
            Checkpoint::open(&run),
            Err(CheckpointError::Busy(_))
        ));
    }

    #[test]
    fn import_key_changes_when_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, b"one").unwrap();
        let first = Checkpoint::import_key(&path).unwrap();
        fs::write(&path, b"three").unwrap();
        assert_ne!(first, Checkpoint::import_key(&path).unwrap());
        assert!(Checkpoint::import_key(&dir.path().join("missing")).is_none());
    }
}
