//! Free disk space, checked before a conversion starts and while it runs.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A run stops before less than this is left on a disk it writes to.
pub(crate) const MIN_FREE: u64 = 256 * 1024 * 1024;
const RECHECK: Duration = Duration::from_secs(1);

/// Bytes the current user can still write on the file system holding `path`
/// (or its nearest existing ancestor). `None` when the platform does not say.
pub(crate) fn available(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    platform::available(existing)
}

#[cfg(unix)]
mod platform {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Path};

    pub(super) fn available(path: &Path) -> Option<u64> {
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid NUL-terminated path and `stat` a writable statvfs.
        if unsafe { libc::statvfs(c.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }
}

#[cfg(windows)]
mod platform {
    use std::{os::windows::ffi::OsStrExt, path::Path};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    pub(super) fn available(path: &Path) -> Option<u64> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is NUL-terminated; the out pointers are valid or null.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub(super) fn available(_: &std::path::Path) -> Option<u64> {
        None
    }
}

/// Bytes of work space a conversion of `inputs` (path, size) is likely to need:
/// page images are larger than the photos and documents they come from, while
/// sampled video frames are small next to the video itself.
pub(crate) fn estimate(inputs: &[(&Path, u64)]) -> u64 {
    const BASE: u64 = 64 * 1024 * 1024;
    inputs.iter().fold(BASE, |total, (path, size)| {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let factor_tenths: u64 = match ext.as_str() {
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv"
            | "mp3" | "m4a" | "wav" | "flac" | "aac" | "ogg" | "opus" | "wma" => 1,
            "pdf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx" | "odt" | "odp" | "ods"
            | "rtf" | "pages" | "key" | "numbers" => 60,
            "jpg" | "jpeg" | "heic" | "heif" | "webp" | "avif" => 40,
            _ => 20,
        };
        total.saturating_add(size.saturating_mul(factor_tenths) / 10)
    })
}

/// Watches the disks a running conversion writes to and asks it to stop
/// while there is still room to save what it has finished.
pub(crate) struct SpaceWatch {
    disks: Vec<(&'static str, PathBuf)>,
    min_free: u64,
    last: Option<Instant>,
    probe: fn(&Path) -> Option<u64>,
}

impl SpaceWatch {
    /// `disks` pairs a short name for the message with a folder on that disk.
    pub(crate) fn new(disks: Vec<(&'static str, PathBuf)>) -> Self {
        Self {
            disks,
            min_free: MIN_FREE,
            last: None,
            probe: available,
        }
    }

    /// Why the run should stop now, at most one check per second.
    pub(crate) fn check(&mut self) -> Option<String> {
        let now = Instant::now();
        if self.last.is_some_and(|t| now.duration_since(t) < RECHECK) {
            return None;
        }
        self.last = Some(now);
        self.disks.iter().find_map(|(name, path)| {
            let free = (self.probe)(path)?;
            (free < self.min_free).then(|| {
                format!(
                    "stopped before the disk filled up: only {} free on the {name} disk. \
                     Finished work is saved; free up space (or pass --work-dir on a bigger disk) \
                     and run the same command again to continue",
                    human(free)
                )
            })
        })
    }
}

/// Human size such as `1.4 GB`.
pub(crate) fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_reported_for_existing_and_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let here = available(dir.path()).expect("free space");
        assert!(here > 0);
        let deeper = available(&dir.path().join("not/yet/created")).unwrap();
        // Same file system, so roughly the same figure.
        assert!(deeper.abs_diff(here) < 512 * 1024 * 1024);
    }

    #[test]
    fn estimate_weighs_documents_over_video() {
        let mb = 1_000_000;
        let base = estimate(&[]);
        let video = estimate(&[(Path::new("a.MP4"), 1000 * mb)]) - base;
        let pdf = estimate(&[(Path::new("a.pdf"), 1000 * mb)]) - base;
        let text = estimate(&[(Path::new("notes"), 1000 * mb)]) - base;
        assert_eq!(video, 100 * mb);
        assert_eq!(pdf, 6000 * mb);
        assert_eq!(text, 2000 * mb);
    }

    #[test]
    fn watch_stops_only_below_the_floor_and_rechecks_at_most_every_second() {
        let mut watch = SpaceWatch::new(vec![("output", PathBuf::from("/out"))]);
        watch.probe = |_| Some(MIN_FREE);
        assert_eq!(watch.check(), None);
        watch.probe = |_| Some(MIN_FREE - 1);
        assert_eq!(watch.check(), None, "throttled");
        watch.last = None;
        let reason = watch.check().unwrap();
        assert!(
            reason.contains("only 268.4 MB free on the output disk"),
            "{reason}"
        );
        assert!(reason.contains("run the same command again"));
        watch.last = None;
        watch.probe = |_| None;
        assert_eq!(watch.check(), None, "unknown free space never stops a run");
    }

    #[test]
    fn human_sizes_use_decimal_units() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(1_400_000_000), "1.4 GB");
        assert_eq!(human(2_500_000), "2.5 MB");
    }
}
